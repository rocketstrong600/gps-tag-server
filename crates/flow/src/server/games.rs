//! Reading games, and the codes they need.
use rand::Rng;
use sqlx::{Executor, Sqlite, SqliteConnection};

use super::{Flow, Result};
use crate::model::Game;

/// Every column a [`Game`](crate::model::Game) is read from, for a query to list.
#[macro_export]
macro_rules! game_columns {
    () => {
        "id, game_name, is_active, status, team_alloc_rule, max_teams_rule, starting_cash, time_zone"
    };
}

pub async fn game_on<'e>(conn: impl Executor<'e, Database = Sqlite>, id: i64) -> Result<Option<Game>> {
    let select = concat!("SELECT ", game_columns!(), " FROM game_sessions WHERE id = ?");
    Ok(sqlx::query_as(select).bind(id).fetch_optional(conn).await?)
}

pub async fn active_game_on<'e>(conn: impl Executor<'e, Database = Sqlite>) -> Result<Option<Game>> {
    let select = concat!("SELECT ", game_columns!(), " FROM game_sessions WHERE is_active = 1");
    Ok(sqlx::query_as(select).fetch_optional(conn).await?)
}

impl Flow {
    /// `game` with what the rules add to it, ready to send to a page.
    pub async fn show(&self, conn: &mut SqliteConnection, mut game: Game) -> Result<Game> {
        game.extra = self.rules.extra(conn, &game).await?;
        Ok(game)
    }
}

/// `len` letters and digits that can't be mistaken for each other.
pub fn generate_code(len: usize) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut rng = rand::rng();
    (0..len)
        .map(|_| char::from(ALPHABET[rng.random_range(..ALPHABET.len())]))
        .collect()
}

pub fn generate_spectator_code() -> String {
    generate_code(8)
}
