//! What GPS Tag tells the card engine (`cards.rs`): who's on which of the
//! sides `card-game.toml` names, what holding The Box means for a card, and
//! the code for the effects that are this game's own.
pub(crate) mod box_curses;
mod effects;
mod readings;
mod rules;
mod signature;

use card_studio::schema::Role;
use flow::gps::Position;
use leptos::prelude::ServerFnError;
use sqlx::SqliteConnection;

pub(crate) use super::ledger::immunity_secs;
pub(crate) use box_curses::{BoxOp, BoxReport};
pub(crate) use effects::{in_play, lasts, seal, start};
pub use rules::GpsTag;
#[cfg(test)]
pub(crate) use rules::{resume_tx, stop_tx};
pub(crate) use readings::{dowse, place_type, press, BearingState, Place, BEARING};
pub(crate) use signature::{signature, BoxFix, Spoof, SPOOFS};
use super::{cards::Changes, mqtt::BoxManager, state::AppState};
use crate::models::GameSession;

type Result<T> = std::result::Result<T, ServerFnError>;

/// What the server knows beyond the database when a card is played, looked up
/// before its transaction: The Box's position and, for *Take-Out*, the
/// nearest place to the signature.
#[derive(Clone, Debug, Default)]
pub struct Field {
    pub box_fix: Option<BoxFix>,
    pub place: Option<Place>,
}

/// Tell The Box what a committed card change means for it.
pub(crate) fn publish(state: &AppState, changes: &Changes) {
    if !changes.boxes.is_empty() {
        state.boxes.report(BoxReport::Curses(changes.boxes.clone()));
    }
}

/// The freshest fix any box has reported, with its time.
pub(crate) fn latest_box_fix(boxes: &BoxManager) -> Option<(Position, i64)> {
    boxes
        .list_boxes()
        .into_iter()
        .filter_map(|b| {
            let telemetry = b.telemetry?;
            let fix = telemetry.fix?;
            // A fix without its accuracy can't be judged, and one without the
            // receiver's time may be old (a packet can repeat it), so either
            // sends the attempt to review.
            let position = Position {
                lat: fix.latitude,
                lon: fix.longitude,
                accuracy_m: f64::from(fix.accuracy_m?),
            };
            let at = (fix.utc_ms? / 1000) as i64;
            Some((position, at))
        })
        .max_by_key(|(_, at)| *at)
}

/// The team holding The Box, which makes it the Hunted.
pub(crate) fn holder(game: &GameSession) -> Option<i64> {
    game.hunted_team_id
}

/// The side `team` is on.
pub(crate) fn role_of(game: &GameSession, team: i64) -> Role {
    Role::of_team(holder(game) == Some(team))
}

/// Who took The Box last, and when, ignoring the restarts a pause makes.
pub(crate) async fn last_taken(conn: &mut SqliteConnection, game: i64) -> Result<Option<(i64, i64)>> {
    Ok(sqlx::query_as(
        "SELECT team_id, started_at FROM box_holds
         WHERE game_id = ? AND start_reason != 'resume' ORDER BY id DESC LIMIT 1",
    )
    .bind(game)
    .fetch_optional(conn)
    .await?)
}

/// Game time from `since` to `now`: holds stop while the game is paused.
pub(crate) async fn secs_played(conn: &mut SqliteConnection, game: i64, since: i64, now: i64) -> Result<i64> {
    Ok(sqlx::query_scalar(
        "SELECT coalesce(sum(max(0, min(coalesce(ended_at, ?), ?) - max(started_at, ?))), 0)
         FROM box_holds WHERE game_id = ?",
    )
    .bind(now)
    .bind(now)
    .bind(since)
    .bind(game)
    .fetch_one(conn)
    .await?)
}
