//! Reading games, and the codes and picks a new one needs.
use leptos::prelude::ServerFnError;
use rand::{seq::IndexedRandom, Rng};

use crate::models::GameSession;

pub(crate) mod settings;

/// Every column a [`GameSession`] is read from, for a query to list.
macro_rules! game_columns {
    () => {
        "id, game_name, is_active, status, team_alloc_rule, max_teams_rule, hunted_team_id, \
         tag_immunity_secs, starting_cash, challenge_hand_limit, curse_hand_limit, \
         powerup_hand_limit, time_zone"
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

pub(crate) fn generate_code(len: usize) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut rng = rand::rng();
    (0..len)
        .map(|_| char::from(ALPHABET[rng.random_range(..ALPHABET.len())]))
        .collect()
}

pub(crate) fn generate_spectator_code() -> String {
    generate_code(8)
}

pub(crate) fn generate_claim_code() -> String {
    generate_code(10)
}

/// Pick a random team in `game_id` that has at least one confirmed player.
pub(crate) async fn pick_random_team_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    game_id: i64,
) -> Result<i64, ServerFnError> {
    let team_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT t.id
         FROM teams t
         JOIN players p ON p.team_id = t.id
         WHERE t.game_id = ? AND p.number_confirmed = 1
         ORDER BY t.id ASC",
    )
    .bind(game_id)
    .fetch_all(&mut **tx)
    .await?;

    team_ids
        .choose(&mut rand::rng())
        .copied()
        .ok_or_else(|| ServerFnError::new("Need at least one team with a verified player to start"))
}
