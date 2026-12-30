//! Reading games of GPS Tag, and the codes they need.
use leptos::prelude::ServerFnError;
pub(crate) use flow::server::{
    games::{generate_code, generate_spectator_code},
    teams::pick_random_team_tx,
};

use crate::models::GameSession;

pub(crate) mod settings;

/// Every column a [`GameSession`] is read from, for a query to list.
macro_rules! game_columns {
    () => {
        concat!(flow::game_columns!(), ", hunted_team_id, tag_immunity_secs")
    };
}
pub(crate) use game_columns;

pub(crate) async fn game_on<'e>(
    conn: impl sqlx::Executor<'e, Database = sqlx::Sqlite>,
    id: i64,
) -> Result<Option<GameSession>, ServerFnError> {
    let game = sqlx::query_as::<_, GameSession>(concat!(
        "SELECT ",
        game_columns!(),
        " FROM game_sessions WHERE id = ? LIMIT 1",
    ))
    .bind(id)
    .fetch_optional(conn)
    .await?;

    Ok(game)
}

pub(crate) async fn active_game_on<'e>(
    conn: impl sqlx::Executor<'e, Database = sqlx::Sqlite>,
) -> Result<Option<GameSession>, ServerFnError> {
    let active_game = sqlx::query_as::<_, GameSession>(concat!(
        "SELECT ",
        game_columns!(),
        " FROM game_sessions WHERE is_active = 1 LIMIT 1",
    ))
    .fetch_optional(conn)
    .await?;

    Ok(active_game)
}

pub(crate) fn generate_claim_code() -> String {
    generate_code(10)
}
