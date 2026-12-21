//! Playing curses and power-ups, and using them while they're in play. Each
//! action returns the table it produced and what it did in words, so the
//! player sees the result without waiting for the SSE refetch.
use card_studio::{
    card_table::{ChannelStatus, InstanceId, TableState},
    gps::Position,
};
use leptos::prelude::*;
use serde::{Deserialize, Serialize};

use crate::models::IntelReport;
use card_studio::card_table::PlayRequest;

#[cfg(feature = "ssr")]
use crate::{
    api::{
        app_state, db,
        games::game_on,
        hand::{read_table, seat, Seat},
    },
    models::GameStatus,
    server::{
        ai::latest_box_fix,
        cards::{self, Action, BoxFix, Field},
        places,
    },
};

/// What a play or press did.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlayOutcome {
    pub table: TableState,
    /// What happened, in words for the player.
    pub message: Option<String>,
}

#[cfg(feature = "ssr")]
fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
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
    Ok(PlayOutcome {
        table,
        message: changes.played,
    })
}

/// *Take-Out* asks an outside service for the nearest place to the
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
    let config = &app_state()?.server_config;
    let near = signature.position;
    let name = places::find_nearest_place(&config.places_api_url, config.places_timeout_secs, near, &kind)
        .await
        .map_err(ServerFnError::new)?;
    Ok(Some(cards::Place { name, near }))
}

/// Play a curse or power-up from the calling player's hand.
#[server(input = leptos::server_fn::codec::Json)]
pub async fn play_card(req: PlayRequest) -> Result<PlayOutcome, ServerFnError> {
    let seat = seat().await?;
    let box_fix = box_fix()?;
    let place = place_for(&seat, req.instance_id, box_fix).await?;
    act(&seat, Action::Play(req, Field { box_fix, place })).await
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

/// *Dowsing*: the bearing from `fix` to the signature, while it lasts.
#[server(input = leptos::server_fn::codec::Json)]
pub async fn read_bearing(instance_id: InstanceId, fix: Position) -> Result<String, ServerFnError> {
    let seat = seat().await?;
    let box_fix = box_fix()?;
    let mut tx = db()?.begin().await?;
    let game = game_on(&mut *tx, seat.game)
        .await?
        .ok_or_else(|| ServerFnError::new("Game not found"))?;
    let (_, text) = cards::dowse(&mut tx, &game, seat.team, instance_id, fix, box_fix, unix_now()).await?;
    Ok(text)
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
    #[derive(sqlx::FromRow)]
    struct Row {
        #[sqlx(flatten)]
        report: IntelReport,
        /// *Echo*'s answer and the sectors it looked at, kept with the
        /// report in case the sectors change.
        sectors: Option<String>,
        drawn: Option<String>,
        lat: Option<f64>,
        lon: Option<f64>,
        accuracy_m: Option<f64>,
        /// The proof's team held The Box when it was sent, so its phone was
        /// where The Box was.
        held_box: bool,
    }
    let seat = seat().await?;
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT r.id, r.card_instance_id, r.submission_id, r.kind, r.title, r.summary, r.created_at,
                coalesce(s.media_path IS NOT NULL, 0) AS has_media,
                CASE WHEN r.kind = 'sector' THEN json_extract(r.payload_json, '$.sectors') END AS sectors,
                CASE WHEN r.kind = 'sector' THEN json_extract(r.payload_json, '$.drawn') END AS drawn,
                p.text_answer AS answer, p.lat, p.lon, p.accuracy_m,
                EXISTS(SELECT 1 FROM box_holds h WHERE h.game_id = p.game_id AND h.team_id = p.team_id
                    AND h.started_at <= coalesce(p.located_at, p.created_at)
                    AND coalesce(h.ended_at, 9e18) > coalesce(p.located_at, p.created_at)) AS held_box
         FROM team_intel_reports r LEFT JOIN submissions s ON s.id = r.submission_id
         -- Approved proof shown to this team, as media_for allows its recording.
         LEFT JOIN submissions p ON p.id = r.submission_id AND r.kind = 'shared_evidence' AND p.status = 'approved'
         WHERE r.game_id = ? AND r.team_id = ? ORDER BY r.id DESC",
    )
    .bind(seat.game)
    .bind(seat.team)
    .fetch_all(&db()?)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| IntelReport {
            sectors: row.sectors.and_then(|json| serde_json::from_str(&json).ok()).unwrap_or_default(),
            drawn: row.drawn.and_then(|json| serde_json::from_str(&json).ok()).unwrap_or_default(),
            fix: match (row.lat, row.lon) {
                (Some(lat), Some(lon)) if !row.held_box => Some(Position {
                    lat,
                    lon,
                    accuracy_m: row.accuracy_m.unwrap_or_default(),
                }),
                _ => None,
            },
            ..row.report
        })
        .collect())
}

/// Which curse channels are free on `team_id`, for choosing whom to curse.
/// Every team can see that a channel is busy, but not with what.
#[server]
pub async fn get_channel_statuses(team_id: i64) -> Result<Vec<ChannelStatus>, ServerFnError> {
    let seat = seat().await?;
    let mut tx = db()?.begin().await?;
    let game = game_on(&mut *tx, seat.game)
        .await?
        .ok_or_else(|| ServerFnError::new("Game not found"))?;
    let in_game: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM teams WHERE id = ? AND game_id = ?)")
        .bind(team_id)
        .bind(game.id)
        .fetch_one(&mut *tx)
        .await?;
    if !in_game {
        return Err(ServerFnError::new("Team not found"));
    }
    cards::channels::statuses(&mut tx, game.id, team_id, game.hunted_team_id).await
}
