//! Each team's cash and score. Every change to either is a row here, written
//! inside the caller's transaction.
use sqlx::SqliteConnection;

use super::Result;
use crate::model::{Game, LedgerCurrency};

/// A change to a team's cash or score.
#[derive(Clone, Copy, Debug)]
pub struct Entry<'a> {
    pub game: i64,
    pub team: i64,
    pub currency: LedgerCurrency,
    pub delta: i64,
    pub reason: &'a str,
    /// What did it: a word of this module's, or one of the rules' own.
    pub source: &'a str,
    /// Which one of those, if there are many.
    pub source_id: Option<i64>,
    pub now: i64,
}

pub const STARTING_CASH: &str = "starting_cash";
pub const ADMIN: &str = "admin";

/// Write `entry` down, and say which row it is.
pub async fn record(conn: &mut SqliteConnection, entry: Entry<'_>) -> Result<i64> {
    let id = sqlx::query_scalar(
        "INSERT INTO team_ledger
             (game_id, team_id, currency, delta, reason, source_type, source_id, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)
         RETURNING id",
    )
    .bind(entry.game)
    .bind(entry.team)
    .bind(entry.currency)
    .bind(entry.delta)
    .bind(entry.reason)
    .bind(entry.source)
    .bind(entry.source_id)
    .bind(entry.now)
    .fetch_one(conn)
    .await?;
    Ok(id)
}

/// Give `team` what each team starts `game` with.
pub(crate) async fn starting_cash(conn: &mut SqliteConnection, game: &Game, team: i64, now: i64) -> Result<()> {
    if game.starting_cash > 0 {
        let entry = Entry {
            game: game.id,
            team,
            currency: LedgerCurrency::Cash,
            delta: game.starting_cash,
            reason: "Starting cash",
            source: STARTING_CASH,
            source_id: None,
            now,
        };
        record(conn, entry).await?;
    }
    Ok(())
}
