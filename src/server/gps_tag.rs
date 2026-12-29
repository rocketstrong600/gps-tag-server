//! What GPS Tag tells the card engine (`cards.rs`): who's on which of the
//! sides `card-game.toml` names, and what holding The Box means for a card.
use card_studio::schema::Role;
use leptos::prelude::ServerFnError;
use sqlx::SqliteConnection;

pub(crate) use super::ledger::immunity_secs;
use crate::models::GameSession;

type Result<T> = std::result::Result<T, ServerFnError>;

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
