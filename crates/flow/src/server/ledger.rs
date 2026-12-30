//! Each team's cash and score. Every change to either is a row here, written
//! inside the caller's transaction.
use std::collections::BTreeMap;

use sqlx::SqliteConnection;

use super::{Flow, Result, Rules};
use crate::model::{Game, LedgerAdjustment, LedgerCurrency};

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

/// No debt: a penalty takes at most the team's `score`, so a team on 0 loses
/// nothing and what it earns later counts in full. Rewards pass through.
fn cap(score: i64, delta: i64) -> i64 {
    delta.max(-score.max(0))
}

/// Write down a reward or penalty for a team whose live score is `score`. The
/// ledger keeps what was actually taken. If that's less than asked, the reason
/// says so in `capped`'s words, given what was asked and what was taken.
pub async fn record_score(
    conn: &mut SqliteConnection,
    entry: Entry<'_>,
    score: i64,
    capped: impl FnOnce(i64, i64) -> String,
) -> Result<LedgerAdjustment> {
    let requested = entry.delta;
    let applied = cap(score, requested);
    let mut reason = entry.reason.to_string();
    if applied != requested {
        reason = format!("{reason} ({})", capped(requested, applied));
    }
    record(conn, Entry { currency: LedgerCurrency::Score, delta: applied, reason: &reason, ..entry }).await?;
    Ok(LedgerAdjustment { currency: LedgerCurrency::Score, requested, applied })
}

/// [`record_score`] against the team's live score, in the game's words. Every
/// penalty should go through here.
pub async fn change_score(rules: &dyn Rules, conn: &mut SqliteConnection, entry: Entry<'_>) -> Result<LedgerAdjustment> {
    let score = score(rules, conn, entry.game, entry.team, entry.now).await?;
    record_score(conn, entry, score, |asked, applied| rules.capped(asked, applied)).await
}

/// `team`'s live score at `now`: what play earned it and what the ledger added
/// or took. Never below zero.
pub async fn score(rules: &dyn Rules, conn: &mut SqliteConnection, game: i64, team: i64, now: i64) -> Result<i64> {
    let earned = rules.earned(&mut *conn, game, team, now).await?;
    Ok((earned + balance(conn, game, team, LedgerCurrency::Score).await?).max(0))
}

/// What a team's ledger entries add up to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Standing {
    pub cash: i64,
    pub score: i64,
}

/// Every team's in `game`. A team with no entries isn't listed.
pub async fn standings(conn: &mut SqliteConnection, game: i64) -> Result<BTreeMap<i64, Standing>> {
    let totals: Vec<(i64, LedgerCurrency, i64)> =
        sqlx::query_as("SELECT team_id, currency, sum(delta) FROM team_ledger WHERE game_id = ? GROUP BY team_id, currency")
            .bind(game)
            .fetch_all(conn)
            .await?;
    let mut standings: BTreeMap<i64, Standing> = BTreeMap::new();
    for (team, currency, total) in totals {
        let standing = standings.entry(team).or_default();
        match currency {
            LedgerCurrency::Cash => standing.cash = total,
            LedgerCurrency::Score => standing.score = total,
        }
    }
    Ok(standings)
}

/// What `team`'s entries in one currency add up to.
pub async fn balance(conn: &mut SqliteConnection, game: i64, team: i64, currency: LedgerCurrency) -> Result<i64> {
    Ok(sqlx::query_scalar(
        "SELECT coalesce(sum(delta), 0) FROM team_ledger WHERE game_id = ? AND team_id = ? AND currency = ?",
    )
    .bind(game)
    .bind(team)
    .bind(currency)
    .fetch_one(conn)
    .await?)
}

impl Flow {
    /// `team`'s live score at `now`: what play earned it and what the ledger
    /// added or took. Never below zero.
    pub async fn score(&self, conn: &mut SqliteConnection, game: i64, team: i64, now: i64) -> Result<i64> {
        score(&*self.rules, conn, game, team, now).await
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn penalties_never_take_more_than_the_score() {
        assert_eq!(cap(300, -120), -120);
        assert_eq!(cap(45, -120), -45);
        assert_eq!(cap(0, -120), 0);
        assert_eq!(cap(-30, -120), 0, "a negative score is treated as 0");
        assert_eq!(cap(0, 90), 90, "rewards pass through");
    }
}
