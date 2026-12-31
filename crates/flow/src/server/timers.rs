//! Timers: anything on a team, or on everyone, that runs out. A timer counts
//! down only while its game runs. `started_at` is when it last began to, and
//! `remaining_secs` what it had left then, so a pause banks what's left and a
//! resume starts from it.
use std::{sync::Arc, time::Duration};

use leptos::prelude::ServerFnError;
use sqlx::{SqliteConnection, SqlitePool};
use tokio::sync::Notify;

use super::{games::game_on, rules::Tx, unix_now, Flow, Result};
use crate::{events::FlowEvent, model::{GameStatus, TimerStatus}};

/// Wakes the scheduler. It sleeps until the next timer runs out, so it has to
/// hear about any change to a timer.
#[derive(Clone, Debug, Default)]
pub struct Timers(Arc<Notify>);

impl Timers {
    pub fn notify(&self) {
        self.0.notify_one();
    }
}

/// The `effect_type` of a timer the Gamemaster started by hand. Its label may be
/// the name of something with rules of its own, which it doesn't have.
pub const BY_HAND: &str = "manual_timer";

/// A timer to start.
#[derive(Clone, Copy, Debug)]
pub struct NewTimer<'a> {
    /// What sort of timer it is, and which of that sort: the game's own words.
    pub kind: &'a str,
    pub effect_type: &'a str,
    /// What everyone calls it.
    pub label: &'a str,
    pub instructions: Option<&'a str>,
    pub consequence: Option<&'a str>,
    /// The team it's on, or everyone.
    pub target: Option<i64>,
    /// The team it came from.
    pub source: Option<i64>,
    pub secs: i64,
}

/// A timer that ran out.
#[derive(Clone, Debug, PartialEq, Eq, sqlx::FromRow)]
pub struct Timer {
    pub id: i64,
    pub kind: String,
    pub effect_type: String,
    pub label: String,
    pub target_team_id: Option<i64>,
    pub source_team_id: Option<i64>,
    pub ended_at: i64,
}

/// Start `timer` in `game` at `now`, or once the game resumes, and say which
/// it is. After saving, tell everyone with [`Flow::timers_changed`].
pub async fn add(tx: &mut Tx, game: i64, timer: NewTimer<'_>, now: i64) -> Result<i64> {
    let status = game_on(&mut **tx, game)
        .await?
        .ok_or_else(|| ServerFnError::new("Game not found"))?
        .status;
    if !status.under_way() {
        return Err(ServerFnError::new("Effects can only be started while a game is running or paused"));
    }
    for team in [timer.target, timer.source].into_iter().flatten() {
        let valid: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM teams WHERE id = ? AND game_id = ?)")
            .bind(team)
            .bind(game)
            .fetch_one(&mut **tx)
            .await?;
        if !valid {
            return Err(ServerFnError::new("Selected team does not belong to this game"));
        }
    }
    Ok(sqlx::query_scalar(
        "INSERT INTO timed_effects
             (game_id, kind, effect_type, label, instructions, consequence, target_team_id, source_team_id,
              duration_secs, remaining_secs, started_at, status, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'active', ?)
         RETURNING id",
    )
    .bind(game)
    .bind(timer.kind)
    .bind(timer.effect_type)
    .bind(timer.label)
    .bind(timer.instructions)
    .bind(timer.consequence)
    .bind(timer.target)
    .bind(timer.source)
    .bind(timer.secs)
    .bind(timer.secs)
    .bind((status == GameStatus::Running).then_some(now))
    .bind(now)
    .fetch_one(&mut **tx)
    .await?)
}

/// End every timer in `game` that ran out by `now`, and list them in the order
/// they did.
pub async fn expire_due(conn: &mut SqliteConnection, game: i64, now: i64) -> Result<Vec<Timer>> {
    // Each ends at its own deadline, not whenever this ran.
    let mut ended: Vec<Timer> = sqlx::query_as(
        "UPDATE timed_effects
         SET status = 'expired', ended_at = started_at + remaining_secs, remaining_secs = 0, started_at = NULL
         WHERE game_id = ? AND status = 'active' AND started_at + remaining_secs <= ?
         RETURNING id, kind, effect_type, label, target_team_id, source_team_id, ended_at",
    )
    .bind(game)
    .bind(now)
    .fetch_all(conn)
    .await?;
    ended.sort_by_key(|timer| (timer.ended_at, timer.id));
    Ok(ended)
}

/// Games with a timer that ran out by `now`.
pub async fn games_due(pool: &SqlitePool, now: i64) -> Result<Vec<i64>> {
    Ok(sqlx::query_scalar(
        "SELECT DISTINCT game_id FROM timed_effects WHERE status = 'active' AND started_at + remaining_secs <= ?",
    )
    .bind(now)
    .fetch_all(pool)
    .await?)
}

/// When the next timer runs out, if any is counting down.
pub async fn next_due(pool: &SqlitePool) -> Result<Option<i64>> {
    Ok(sqlx::query_scalar("SELECT min(started_at + remaining_secs) FROM timed_effects WHERE status = 'active'")
        .fetch_one(pool)
        .await?)
}

/// Stop every timer in `game` with the time it has left, and say if there were
/// any. End those already due first, or they'd freeze with no time left.
pub async fn freeze(conn: &mut SqliteConnection, game: i64, now: i64) -> Result<bool> {
    let stopped = sqlx::query(
        "UPDATE timed_effects
         SET remaining_secs = max(0, remaining_secs - max(0, ? - started_at)), started_at = NULL
         WHERE game_id = ? AND status = 'active' AND started_at IS NOT NULL",
    )
    .bind(now)
    .bind(game)
    .execute(conn)
    .await?;
    Ok(stopped.rows_affected() > 0)
}

/// Let `game`'s timers count down again, and say if there were any. One with
/// no clock, or whose team hasn't been told of it yet, stays as it is.
pub async fn restart(conn: &mut SqliteConnection, game: i64, now: i64) -> Result<bool> {
    let started = sqlx::query(
        "UPDATE timed_effects SET started_at = ?
         WHERE game_id = ? AND status = 'active' AND started_at IS NULL AND duration_secs > 0
           AND NOT awaiting_notice",
    )
    .bind(now)
    .bind(game)
    .execute(conn)
    .await?;
    Ok(started.rows_affected() > 0)
}

/// End `timer` in `game` at `now` as `status`, and say if it was going. End
/// those already due first.
pub async fn end(conn: &mut SqliteConnection, game: i64, timer: i64, status: TimerStatus, now: i64) -> Result<bool> {
    let ended = sqlx::query(
        "UPDATE timed_effects
         SET remaining_secs = CASE WHEN ?1 = 'expired' THEN 0 WHEN started_at IS NOT NULL
                 THEN max(0, remaining_secs - max(0, ?2 - started_at)) ELSE remaining_secs END,
             started_at = NULL, awaiting_notice = 0, status = ?1, ended_at = ?2
         WHERE id = ?3 AND game_id = ?4 AND status = 'active'",
    )
    .bind(status)
    .bind(now)
    .bind(timer)
    .bind(game)
    .execute(conn)
    .await?;
    Ok(ended.rows_affected() > 0)
}

/// Call off whatever is left in `game`, and say if there was anything. End
/// those already due first.
pub async fn cancel(conn: &mut SqliteConnection, game: i64, now: i64) -> Result<bool> {
    let cancelled = sqlx::query(
        "UPDATE timed_effects
         SET remaining_secs = CASE WHEN started_at IS NOT NULL
                 THEN max(0, remaining_secs - max(0, ?1 - started_at)) ELSE remaining_secs END,
             started_at = NULL, awaiting_notice = 0, status = 'cancelled', ended_at = ?1
         WHERE game_id = ?2 AND status = 'active'",
    )
    .bind(now)
    .bind(game)
    .execute(conn)
    .await?;
    Ok(cancelled.rows_affected() > 0)
}

impl Flow {
    /// A timer in `game` was added, moved or ended: have the scheduler look
    /// again, and pages too.
    pub fn timers_changed(&self, game: i64) {
        self.timers.notify();
        self.events.emit_game(game, FlowEvent::EffectsChanged { game_id: game });
    }

    /// Run timers out as they fall due, for as long as the server runs. It
    /// sleeps until the next deadline in the database, so it catches up after a
    /// restart and costs nothing when no timer is running.
    pub(super) async fn run_timers(self) {
        loop {
            if let Err(e) = self.expire(unix_now()).await {
                eprintln!("Couldn't check for timers that ran out: {e}");
            }
            let secs = match self.rules.next_due(&self.pool).await {
                Ok(Some(at)) => (at - unix_now()).max(1) as u64,
                Ok(None) => {
                    self.timers.0.notified().await;
                    continue;
                }
                Err(e) => {
                    eprintln!("Couldn't find the next timer to run out: {e} (retrying in 2s)");
                    2
                }
            };
            let _ = tokio::time::timeout(Duration::from_secs(secs), self.timers.0.notified()).await;
        }
    }

    /// End every timer that ran out by `now`, one game at a time. A game that
    /// fails is tried again next time, without holding up the rest.
    async fn expire(&self, now: i64) -> Result<()> {
        for game in self.rules.games_due(&self.pool, now).await? {
            if let Err(e) = self.expire_in(game, now).await {
                eprintln!("Couldn't run timers out in game {game}: {e}");
            }
        }
        Ok(())
    }

    async fn expire_in(&self, game: i64, now: i64) -> Result<()> {
        let mut tx: Tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let after = self.rules.expire(&mut tx, game, now).await?;
        tx.commit().await?;
        after(self);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::tests::{test_flow, Plain};

    /// A running game with one timer of `secs` on its team, started at `now`.
    async fn game_with_timer(secs: i64, now: i64) -> Flow {
        let flow = test_flow(Plain).await;
        sqlx::raw_sql(
            "INSERT INTO game_sessions (id, game_name, is_active, status, spectator_code) VALUES (1, 'G', 1, 'running', 'S');
             INSERT INTO teams (id, game_id, team_name) VALUES (1, 1, 'Red');",
        )
        .execute(&flow.pool)
        .await
        .unwrap();
        let timer = NewTimer {
            kind: "other",
            effect_type: "wait",
            label: "Wait",
            instructions: None,
            consequence: None,
            target: Some(1),
            source: None,
            secs,
        };
        let mut tx = flow.pool.begin().await.unwrap();
        add(&mut tx, 1, timer, now).await.unwrap();
        tx.commit().await.unwrap();
        flow
    }

    /// The timer's status, time left and end.
    async fn timer(flow: &Flow) -> (String, i64, Option<i64>) {
        sqlx::query_as("SELECT status, remaining_secs, ended_at FROM timed_effects WHERE id = 1")
            .fetch_one(&flow.pool)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn a_paused_timer_keeps_the_time_it_has_left() {
        let flow = game_with_timer(100, 1000).await;
        let mut conn = flow.pool.acquire().await.unwrap();
        assert!(freeze(&mut conn, 1, 1040).await.unwrap());
        drop(conn);
        // The clock on the wall runs on; the timer doesn't.
        assert!(games_due(&flow.pool, 2000).await.unwrap().is_empty());
        assert_eq!(next_due(&flow.pool).await.unwrap(), None);

        let mut conn = flow.pool.acquire().await.unwrap();
        assert!(restart(&mut conn, 1, 2000).await.unwrap());
        drop(conn);
        assert_eq!(next_due(&flow.pool).await.unwrap(), Some(2060));
        assert!(games_due(&flow.pool, 2059).await.unwrap().is_empty());
        assert_eq!(games_due(&flow.pool, 2060).await.unwrap(), [1]);
        // The scheduler runs late: the timer still ends when it was due.
        flow.expire(2075).await.unwrap();
        assert_eq!(timer(&flow).await, ("expired".into(), 0, Some(2060)));
    }

    #[tokio::test]
    async fn a_timer_due_as_the_game_pauses_ends_instead_of_freezing() {
        let flow = game_with_timer(30, 100).await;
        let mut tx = flow.pool.begin().await.unwrap();
        assert_eq!(expire_due(&mut tx, 1, 130).await.unwrap().len(), 1);
        assert!(!freeze(&mut tx, 1, 130).await.unwrap());
        tx.commit().await.unwrap();
        assert_eq!(timer(&flow).await, ("expired".into(), 0, Some(130)));
    }

    #[tokio::test]
    async fn a_game_that_ends_calls_off_its_timers() {
        let flow = game_with_timer(100, 1000).await;
        let mut conn = flow.pool.acquire().await.unwrap();
        assert!(cancel(&mut conn, 1, 1030).await.unwrap());
        assert!(!cancel(&mut conn, 1, 1031).await.unwrap());
        drop(conn);
        assert_eq!(timer(&flow).await, ("cancelled".into(), 70, Some(1030)));
    }
}
