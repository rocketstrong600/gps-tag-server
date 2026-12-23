//! Playing curses and power-ups, and using them while they're in play. Each
//! action returns the table it produced and what it did in words, so the
//! player sees the result without waiting for the SSE refetch.
use card_studio::{
    card_table::{ChannelState, InstanceId, TableState},
    gps::Position,
};
use leptos::prelude::*;
use serde::{Deserialize, Serialize};

use crate::models::{BearingReading, GooglePlace, IntelReport};
use card_studio::card_table::PlayRequest;

#[cfg(feature = "ssr")]
use crate::{
    api::{
        app_state, db,
        hand::{read_table, seat, Seat},
    },
    models::{Finding, GameStatus},
    server::{
        ai::latest_box_fix,
        cards::{self, Action, BoxFix, Field},
        games::game_on,
        places, unix_now,
    },
};

/// What a play or press did.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlayOutcome {
    pub table: TableState,
    /// What happened, in words for the player.
    pub message: Option<String>,
    /// What the team learned from it, to draw on the card.
    #[serde(default)]
    pub learned: Option<IntelReport>,
}

/// Where The Box is, as the server last heard, and when it took that fix.
#[cfg(feature = "ssr")]
fn box_fix() -> Result<Option<BoxFix>, ServerFnError> {
    Ok(latest_box_fix(&app_state()?).map(|(position, fixed_at)| BoxFix { position, fixed_at }))
}

#[cfg(feature = "ssr")]
async fn act(seat: &Seat, action: Action) -> Result<PlayOutcome, ServerFnError> {
    let changes = cards::execute(&app_state()?, &seat.token, seat.game, seat.team, action).await?;
    let table = read_table(seat.game, seat.team)
        .await?
        .ok_or_else(|| ServerFnError::new("Game not found"))?;
    let learned = match changes.learned {
        Some(id) => {
            let mut conn = db()?.acquire().await?;
            cards::reports(&mut conn, seat.game, seat.team, Some(id)).await?.pop()
        }
        None => None,
    };
    Ok(PlayOutcome {
        table,
        message: changes.played,
        learned,
    })
}

/// *Take-Out* may have to ask an outside service for the nearest place to the
/// signature, so look it up before the play's write transaction. The play
/// checks everything again.
#[cfg(feature = "ssr")]
async fn place_for(seat: &Seat, instance: InstanceId, box_fix: Option<BoxFix>) -> Result<Option<cards::Place>, ServerFnError> {
    use card_studio::schema::{CardDef, CardEffectSpec};
    let mut tx = db()?.begin().await?;
    let json: Option<String> = sqlx::query_scalar(
        "SELECT d.definition_json FROM game_card_instances i
         JOIN game_card_copies c ON c.id = i.copy_id JOIN game_cards d ON d.id = c.game_card_id
         WHERE i.game_id = ? AND i.team_id = ? AND i.id = ? AND i.closed_at IS NULL",
    )
    .bind(seat.game)
    .bind(seat.team)
    .bind(instance)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(json) = json else { return Ok(None) };
    let card: CardDef = serde_json::from_str(&json)?;
    let Some(kind) = card.effects.iter().find_map(|e| match e {
        CardEffectSpec::NearestPlace { place_type } => Some(place_type.clone()),
        _ => None,
    }) else {
        return Ok(None);
    };
    let game = game_on(&mut *tx, seat.game)
        .await?
        .ok_or_else(|| ServerFnError::new("Game not found"))?;
    if game.status != GameStatus::Running {
        return Err(ServerFnError::new("Cards can only change while the active game is running"));
    }
    let signature = cards::signature(&mut tx, &game, box_fix, unix_now()).await?;
    drop(tx);
    let state = app_state()?;
    let near = signature.position;
    let found = places::nearest(&state.pool, &state.server_config, near, &kind)
        .await
        .map_err(ServerFnError::new)?;
    Ok(Some(cards::Place { found, near }))
}

/// Play a curse or power-up from the calling player's hand.
#[server(input = leptos::server_fn::codec::Json)]
pub async fn play_card(req: PlayRequest) -> Result<PlayOutcome, ServerFnError> {
    let seat = seat().await?;
    let box_fix = box_fix()?;
    let place = place_for(&seat, req.instance_id, box_fix).await?;
    let from_google = place.as_ref().and_then(|p| match &p.found {
        places::Found::Google { place, .. } => Some(place.clone()),
        places::Found::Osm(_) => None,
    });
    let mut outcome = act(&seat, Action::Play(req, Field { box_fix, place })).await?;
    // The report doesn't keep Google's name for the place, so hand it over now.
    if let Some(IntelReport { finding: Finding::GooglePlace { place }, .. }) = &mut outcome.learned {
        *place = from_google;
    }
    Ok(outcome)
}

/// Use one charge of a power-up in play (*Thermometer*).
#[server(input = leptos::server_fn::codec::Json)]
pub async fn press_power_up(instance_id: InstanceId, fix: Position) -> Result<PlayOutcome, ServerFnError> {
    let seat = seat().await?;
    let field = Field {
        box_fix: box_fix()?,
        place: None,
    };
    act(&seat, Action::Press { instance_id, fix, field }).await
}

/// Pay off a curse that's blocking a slot in the hand.
#[server]
pub async fn clear_blocker(instance_id: InstanceId) -> Result<PlayOutcome, ServerFnError> {
    let seat = seat().await?;
    act(&seat, Action::ClearBlocker { instance_id }).await
}

/// *Dowsing*: which way the signature is from `fix`, while it lasts.
#[server(input = leptos::server_fn::codec::Json)]
pub async fn read_bearing(instance_id: InstanceId, fix: Position) -> Result<BearingReading, ServerFnError> {
    let seat = seat().await?;
    let box_fix = box_fix()?;
    let mut tx = db()?.begin().await?;
    let game = game_on(&mut *tx, seat.game)
        .await?
        .ok_or_else(|| ServerFnError::new("Game not found"))?;
    cards::dowse(&mut tx, &game, seat.team, instance_id, fix, box_fix, unix_now()).await
}

/// A player has card `instance_id` on screen, so the team has seen what it
/// asks: start any deadline on it that was waiting to be seen. The page calls
/// this only while it's visible.
#[server]
pub async fn acknowledge_card(instance_id: InstanceId) -> Result<(), ServerFnError> {
    let seat = seat().await?;
    let notice = cards::Notice::OnScreen {
        team: seat.team,
        instance: instance_id,
    };
    cards::notice(&app_state()?, seat.game, notice).await
}

/// What the calling player's team has learned from its cards, newest first.
#[server]
pub async fn get_team_intel() -> Result<Vec<IntelReport>, ServerFnError> {
    let seat = seat().await?;
    let mut conn = db()?.acquire().await?;
    cards::reports(&mut conn, seat.game, seat.team, None).await
}

/// The place one of the calling team's reports found on Google Maps, asked for
/// again since the game can't keep its name.
#[server]
pub async fn get_google_place(report: i64) -> Result<GooglePlace, ServerFnError> {
    let seat = seat().await?;
    let mut conn = db()?.acquire().await?;
    let id = cards::google_place_id(&mut conn, seat.game, seat.team, report)
        .await?
        .ok_or_else(|| ServerFnError::new("Report not found"))?;
    drop(conn);
    places::google::place(&app_state()?.server_config, &id).await.map_err(|e| {
        eprintln!("Couldn't get a place's name from Google Maps: {e}");
        ServerFnError::new("Google Maps isn't answering.")
    })
}

/// How one curse channel stands on every other team, for choosing whom to
/// curse. Every team can see that a channel is busy, but not with what.
#[server]
pub async fn get_rival_channel(channel: String) -> Result<Vec<(i64, ChannelState)>, ServerFnError> {
    let seat = seat().await?;
    let mut tx = db()?.begin().await?;
    let game = game_on(&mut *tx, seat.game)
        .await?
        .ok_or_else(|| ServerFnError::new("Game not found"))?;
    let rivals: Vec<i64> = sqlx::query_scalar("SELECT id FROM teams WHERE game_id = ? AND id <> ? ORDER BY id")
        .bind(game.id)
        .bind(seat.team)
        .fetch_all(&mut *tx)
        .await?;
    let mut states = Vec::with_capacity(rivals.len());
    for rival in rivals {
        let statuses = cards::channels::statuses(&mut tx, game.id, rival, game.hunted_team_id).await?;
        states.extend(statuses.into_iter().find(|s| s.key == channel).map(|s| (rival, s.state)));
    }
    Ok(states)
}
