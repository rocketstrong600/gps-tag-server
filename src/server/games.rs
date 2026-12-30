//! Reading games of GPS Tag, and the claim code each needs.
use flow::server::games::generate_code;
use leptos::prelude::ServerFnError;

use crate::models::GameSession;

pub(crate) mod settings;

/// Every column a [`GameSession`] is read from.
macro_rules! game_columns {
    () => {
        concat!(flow::game_columns!(), ", hunted_team_id, tag_immunity_secs")
    };
}

pub(crate) async fn game_on<'e>(
    conn: impl sqlx::Executor<'e, Database = sqlx::Sqlite>,
    id: i64,
) -> Result<Option<GameSession>, ServerFnError> {
    let select = concat!("SELECT ", game_columns!(), " FROM game_sessions WHERE id = ?");
    Ok(sqlx::query_as(select).bind(id).fetch_optional(conn).await?)
}

pub(crate) async fn active_game_on<'e>(
    conn: impl sqlx::Executor<'e, Database = sqlx::Sqlite>,
) -> Result<Option<GameSession>, ServerFnError> {
    let select = concat!("SELECT ", game_columns!(), " FROM game_sessions WHERE is_active = 1");
    Ok(sqlx::query_as(select).fetch_optional(conn).await?)
}

/// The code on The Box's tag, which a team scans to claim it.
pub(crate) fn generate_claim_code() -> String {
    generate_code(10)
}
