//! Playing curses and power-ups, and using them while they're in play. Each
//! action returns the table it produced and what it did in words, so the
//! player sees the result without waiting for the SSE refetch.
use card_studio::card_table::{InstanceId, TableState};
use flow::gps::Position;
use leptos::prelude::*;
use serde::{Deserialize, Serialize};

use crate::models::{BearingReading, GooglePlace, IntelReport};
use card_studio::card_table::PlayRequest;

#[cfg(feature = "ssr")]
use card_studio::events::CardEvent;
#[cfg(feature = "ssr")]
use crate::{
    api::{
        app_state,
        auth::{seat, Seat},
        db, events,
        hand::read_table,
    },
    server::{
        cards::{self, Action, Found},
        games::game_on,
        gps_tag,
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

#[cfg(feature = "ssr")]
async fn act(seat: &Seat, action: Action) -> Result<PlayOutcome, ServerFnError> {
    let cards = app_state()?.cards;
    let found = action.found().cloned();
    let changes = cards.execute(&seat.token, seat.game, seat.team, action).await?;
    let table = read_table(seat.game, seat.team)
        .await?
        .ok_or_else(|| ServerFnError::new("Game not found"))?;
    let learned = match changes.learned {
        Some(id) => {
            let mut conn = db()?.acquire().await?;
            let (only, found) = (Some(id), found.as_ref());
            cards::reports(&*cards.rules, &mut conn, seat.game, seat.team, only, found).await?.pop()
        }
        None => None,
    };
    Ok(PlayOutcome {
        table,
        message: changes.played,
        learned: learned.map(IntelReport::from),
    })
}

/// Play a curse or power-up from the calling player's hand.
#[server(input = leptos::server_fn::codec::Json)]
pub async fn play_card(req: PlayRequest) -> Result<PlayOutcome, ServerFnError> {
    let seat = seat().await?;
    let card = cards::in_hand(&mut *db()?.acquire().await?, seat.game, seat.team, req.instance_id).await?;
    let found = match card {
        Some(card) => app_state()?.cards.look_up(seat.game, seat.team, Some(&card)).await?,
        None => Found::default(),
    };
    act(&seat, Action::Play(req, found)).await
}

/// Use one charge of a power-up in play (*Thermometer*).
#[server(input = leptos::server_fn::codec::Json)]
pub async fn press_power_up(instance_id: InstanceId, fix: Position) -> Result<PlayOutcome, ServerFnError> {
    let seat = seat().await?;
    let found = app_state()?.cards.look_up(seat.game, seat.team, None).await?;
    act(&seat, Action::Press { instance_id, fix, found }).await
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
    let box_fix = gps_tag::box_fix(&app_state()?.boxes);
    let mut tx = db()?.begin_with("BEGIN IMMEDIATE").await?;
    let game = game_on(&mut *tx, seat.game)
        .await?
        .ok_or_else(|| ServerFnError::new("Game not found"))?;
    let reading = gps_tag::dowse(&mut tx, &game, seat.team, instance_id, fix, box_fix, unix_now()).await?;
    tx.commit().await?;
    events()?.emit_team_and_admins(
        seat.game,
        seat.team,
        CardEvent::IntelChanged {
            game_id: seat.game,
            team_id: seat.team,
        },
    );
    Ok(reading)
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
    cards::notice(&app_state()?.cards, seat.game, notice).await
}

/// What the calling player's team has learned from its cards, newest first.
#[server]
pub async fn get_team_intel() -> Result<Vec<IntelReport>, ServerFnError> {
    let seat = seat().await?;
    let mut conn = db()?.acquire().await?;
    let rules = app_state()?.cards.rules;
    let reports = cards::reports(&*rules, &mut conn, seat.game, seat.team, None, None).await?;
    Ok(reports.into_iter().map(IntelReport::from).collect())
}

/// The place one of the calling team's reports found on Google Maps, asked for
/// again since the game can't keep its name.
#[server]
pub async fn get_google_place(report: i64) -> Result<GooglePlace, ServerFnError> {
    let seat = seat().await?;
    let mut conn = db()?.acquire().await?;
    let id = gps_tag::google_place_id(&mut conn, seat.game, seat.team, report)
        .await?
        .ok_or_else(|| ServerFnError::new("Report not found"))?;
    drop(conn);
    places::google::place(&app_state()?.server_config, &id).await.map_err(|e| {
        eprintln!("Couldn't get a place's name from Google Maps: {e}");
        ServerFnError::new("Google Maps isn't answering.")
    })
}
