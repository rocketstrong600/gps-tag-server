//! Making and reading games, and the codes they need.
use leptos::prelude::ServerFnError;
use rand::Rng;
use sqlx::{Executor, QueryBuilder, Sqlite, SqliteConnection};

use super::{invites::generate_invite_code, Flow, Result};
use crate::model::{Game, TeamAllocRule};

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

/// A game to make. It gets an invite and a spectator code of its own.
#[derive(Clone, Copy, Debug)]
pub struct NewGame<'a> {
    pub name: &'a str,
    pub team_alloc_rule: TeamAllocRule,
    pub max_teams: Option<i64>,
    pub starting_cash: i64,
    pub time_zone: &'a str,
}

/// A value for a column the rules added to `game_sessions`.
#[derive(Clone, Copy, Debug)]
pub enum Own<'a> {
    Text(&'a str),
    Int(i64),
}

/// Make `game`, with the rules' `own` columns beside it, and say which it is.
pub async fn create(conn: &mut SqliteConnection, game: NewGame<'_>, own: &[(&'static str, Own<'_>)]) -> Result<i64> {
    let mut insert = QueryBuilder::new(
        "INSERT INTO game_sessions (game_name, team_alloc_rule, max_teams_rule, invite_code, spectator_code, starting_cash, time_zone",
    );
    for (column, _) in own {
        insert.push(", ").push(*column);
    }
    insert.push(") VALUES (");
    let mut values = insert.separated(", ");
    values
        .push_bind(game.name)
        .push_bind(game.team_alloc_rule)
        .push_bind(game.max_teams)
        .push_bind(generate_invite_code())
        .push_bind(generate_spectator_code())
        .push_bind(game.starting_cash.max(0))
        .push_bind(game.time_zone);
    for (_, value) in own {
        match *value {
            Own::Text(text) => values.push_bind(text),
            Own::Int(number) => values.push_bind(number),
        };
    }
    insert.push(") RETURNING id");
    Ok(insert.build_query_scalar().fetch_one(conn).await?)
}

/// Check that `name` is an IANA time zone in the built-in tz database.
pub fn check_time_zone(name: &str) -> std::result::Result<(), String> {
    jiff::tz::db()
        .get(name)
        .map(|_| ())
        .map_err(|_| format!("Unknown time zone '{name}' (use an IANA name such as Australia/Brisbane)"))
}

/// Set the time zone of a game still in setup, and say if it's the active one.
/// The write itself checks the status, so a game starting at the same moment
/// keeps the settings it started with.
pub async fn set_time_zone(conn: &mut SqliteConnection, game: i64, time_zone: &str) -> Result<bool> {
    sqlx::query_scalar("UPDATE game_sessions SET time_zone = ? WHERE id = ? AND status = 'setup' RETURNING is_active")
        .bind(time_zone)
        .bind(game)
        .fetch_optional(conn)
        .await?
        .ok_or_else(|| ServerFnError::new("Game settings can only change during setup"))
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
