//! Who held The Box and for how long, and each team's cash and time. Every
//! change to a score is a row here, written inside the caller's transaction.
use flow::server::ledger::{record, Entry};
use leptos::prelude::ServerFnError;

use crate::{
    duration::format_duration,
    models::{GameSession, GameStatus, HoldEndReason, HoldStartReason, LedgerAdjustment, LedgerCurrency, LedgerSourceType},
};

/// Close any currently open `box_holds` span for `game_id` at `now` with `end_reason`.
pub(crate) async fn close_open_hold_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    game_id: i64,
    now: i64,
    end_reason: HoldEndReason,
) -> Result<(), ServerFnError> {
    sqlx::query(
        "UPDATE box_holds
         SET ended_at = MAX(started_at, ?), end_reason = ?
         WHERE game_id = ? AND ended_at IS NULL",
    )
    .bind(now)
    .bind(end_reason)
    .bind(game_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Close any previous open span (with `prev_end_reason`), open a new hold span for
/// `team_id` at `now` (with `start_reason`), and update `game_sessions.hunted_team_id`.
pub(crate) async fn open_hold_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    game_id: i64,
    team_id: i64,
    now: i64,
    start_reason: HoldStartReason,
    prev_end_reason: HoldEndReason,
) -> Result<(), ServerFnError> {
    close_open_hold_tx(tx, game_id, now, prev_end_reason).await?;

    sqlx::query(
        "INSERT INTO box_holds (game_id, team_id, started_at, ended_at, start_reason, end_reason)
         VALUES (?, ?, ?, NULL, ?, NULL)",
    )
    .bind(game_id)
    .bind(team_id)
    .bind(now)
    .bind(start_reason)
    .execute(&mut **tx)
    .await?;

    sqlx::query("UPDATE game_sessions SET hunted_team_id = ? WHERE id = ?")
        .bind(team_id)
        .bind(game_id)
        .execute(&mut **tx)
        .await?;

    Ok(())
}

/// Check the final roster after a whole GM operation, including bulk shuffles.
/// Returning an error rolls back the team changes along with any deleted sessions.
pub(crate) async fn ensure_holder_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    game_id: i64,
) -> Result<(), ServerFnError> {
    let stranded: bool = sqlx::query_scalar(
        "SELECT EXISTS(
             SELECT 1 FROM game_sessions g
             WHERE g.id = ? AND g.status IN ('running', 'paused')
               AND NOT EXISTS (
                   SELECT 1 FROM players p JOIN teams t ON t.id = p.team_id AND t.game_id = p.game_id
                   WHERE p.game_id = g.id AND t.id = g.hunted_team_id AND p.number_confirmed = 1
               )
         )",
    )
    .bind(game_id)
    .fetch_one(&mut **tx)
    .await?;
    if stranded {
        return Err(ServerFnError::new(
            "The team holding the box needs a verified player. Assign one or give the box to another team first.",
        ));
    }
    Ok(())
}

/// Append a single `team_ledger` entry inside an existing transaction.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn record_ledger_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    game_id: i64,
    team_id: i64,
    currency: LedgerCurrency,
    delta: i64,
    reason: &str,
    source_type: LedgerSourceType,
    source_id: Option<i64>,
    now: i64,
) -> Result<i64, ServerFnError> {
    let source = source_type.as_str();
    record(tx, Entry { game: game_id, team: team_id, currency, delta, reason, source, source_id, now }).await
}

/// A team's live score in seconds: holding time (an open hold counts up to `now`)
/// plus its time ledger, floored at 0 like the scoreboard.
pub(crate) async fn team_score_secs_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    game_id: i64,
    team_id: i64,
    now: i64,
) -> Result<i64, ServerFnError> {
    let score: i64 = sqlx::query_scalar(
        "SELECT
             COALESCE((SELECT SUM(MAX(0, COALESCE(ended_at, ?) - started_at))
                       FROM box_holds WHERE game_id = ? AND team_id = ?), 0)
           + COALESCE((SELECT SUM(delta)
                       FROM team_ledger
                       WHERE game_id = ? AND team_id = ? AND currency = 'time_secs'), 0)",
    )
    .bind(now)
    .bind(game_id)
    .bind(team_id)
    .bind(game_id)
    .bind(team_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(score.max(0))
}

/// No time debt: a time penalty takes at most the team's current score, so a team
/// on 0 loses nothing and later holding time counts in full. Rewards pass through.
fn cap_time_penalty(score_secs: i64, delta: i64) -> i64 {
    if delta >= 0 {
        delta
    } else {
        delta.max(-score_secs.max(0))
    }
}

/// Record a time reward or penalty, capping penalties at the team's live score.
/// The ledger stores what was actually taken, and the reason notes the requested
/// amount when it was capped. Every penalty should go through here.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn record_time_delta_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    game_id: i64,
    team_id: i64,
    delta: i64,
    reason: &str,
    source_type: LedgerSourceType,
    source_id: Option<i64>,
    now: i64,
) -> Result<LedgerAdjustment, ServerFnError> {
    let applied = if delta < 0 {
        cap_time_penalty(team_score_secs_tx(tx, game_id, team_id, now).await?, delta)
    } else {
        delta
    };
    let reason = if applied == delta {
        reason.to_string()
    } else if applied == 0 {
        format!(
            "{reason} (-{} waived: the team had no time to lose)",
            format_duration(delta.abs())
        )
    } else {
        format!(
            "{reason} (-{} capped to -{}: the team's whole score)",
            format_duration(delta.abs()),
            format_duration(applied.abs())
        )
    };
    record_ledger_tx(
        tx,
        game_id,
        team_id,
        LedgerCurrency::Score,
        applied,
        &reason,
        source_type,
        source_id,
        now,
    )
    .await?;
    Ok(LedgerAdjustment {
        currency: LedgerCurrency::Score,
        requested: delta,
        applied,
    })
}

/// The Hunted's tag immunity left at `now`, running or paused.
pub(crate) async fn immunity_secs(conn: &mut sqlx::SqliteConnection, game: &GameSession, now: i64) -> Result<i64, ServerFnError> {
    match game.status {
        GameStatus::Running => {}
        GameStatus::Paused => {
            let last: Option<i64> = sqlx::query_scalar("SELECT team_id FROM box_holds WHERE game_id = ? ORDER BY started_at DESC, id DESC LIMIT 1")
                .bind(game.id)
                .fetch_optional(&mut *conn)
                .await?;
            // A handoff during a pause only opens its new hold on resume.
            if last != game.hunted_team_id {
                return Ok(game.tag_immunity_secs);
            }
        }
        _ => return Ok(0),
    }
    remaining_immunity_secs(conn, game.id, game.tag_immunity_secs, now).await
}

/// Returns remaining immunity seconds based on *running* hold time since the latest
/// non-resume capture (pausing freezes immunity rather than consuming it).
pub(crate) async fn remaining_immunity_secs<'e, E>(
    executor: E,
    game_id: i64,
    tag_immunity_secs: i64,
    now: i64,
) -> Result<i64, ServerFnError>
where
    E: sqlx::Executor<'e, Database = sqlx::Sqlite>,
{
    if tag_immunity_secs <= 0 {
        return Ok(0);
    }
    let running_elapsed: Option<i64> = sqlx::query_scalar(
        "SELECT SUM(MAX(0, COALESCE(ended_at, ?) - started_at))
         FROM box_holds
         WHERE game_id = ?
           AND id >= (
               SELECT id FROM box_holds
               WHERE game_id = ? AND start_reason != 'resume'
               ORDER BY id DESC
               LIMIT 1
           )",
    )
    .bind(now)
    .bind(game_id)
    .bind(game_id)
    .fetch_one(executor)
    .await?;

    let Some(elapsed) = running_elapsed else {
        return Ok(0);
    };
    Ok((tag_immunity_secs - elapsed).max(0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::teams::assign_player_tx;

    #[test]
    fn time_penalties_never_take_more_than_the_score() {
        assert_eq!(cap_time_penalty(300, -120), -120);
        assert_eq!(cap_time_penalty(45, -120), -45);
        assert_eq!(cap_time_penalty(0, -120), 0);
        assert_eq!(cap_time_penalty(-30, -120), 0, "a negative score is treated as 0");
        assert_eq!(cap_time_penalty(0, 90), 90, "rewards pass through");
    }

    #[tokio::test]
    async fn time_penalties_are_capped_at_the_live_score() {
        let pool = crate::server::test_pool().await;
        sqlx::raw_sql(
            "INSERT INTO game_sessions (id, game_name, status, is_active, spectator_code, claim_code)
             VALUES (1, 'Test', 'running', 1, 'SPECTATE', 'CLAIM');
             INSERT INTO teams (id, game_id, team_name) VALUES (1, 1, 'Red'), (2, 1, 'Blue');
             -- Red: a closed 100s hold, an open hold since t=1000, and a 30s penalty.
             INSERT INTO box_holds (game_id, team_id, start_reason, started_at, ended_at, end_reason)
             VALUES (1, 1, 'game_start', 0, 100, 'claimed');
             INSERT INTO box_holds (game_id, team_id, start_reason, started_at)
             VALUES (1, 1, 'claim', 1000);
             INSERT INTO team_ledger (game_id, team_id, currency, delta, reason, source_type)
             VALUES (1, 1, 'time_secs', -30, 'Earlier penalty', 'admin');",
        )
        .execute(&pool)
        .await
        .unwrap();

        let mut tx = pool.begin().await.unwrap();
        // Live score at t=1020: 100 + 20 - 30 = 90.
        assert_eq!(team_score_secs_tx(&mut tx, 1, 1, 1020).await.unwrap(), 90);

        let full = record_time_delta_tx(&mut tx, 1, 1, -60, "Small", LedgerSourceType::Admin, None, 1020)
            .await
            .unwrap();
        assert_eq!((full.requested, full.applied), (-60, -60));

        let capped = record_time_delta_tx(&mut tx, 1, 1, -120, "Big", LedgerSourceType::Admin, None, 1020)
            .await
            .unwrap();
        assert_eq!((capped.requested, capped.applied), (-120, -30));

        // Blue has no time at all, so the penalty is waived but still logged.
        let waived = record_time_delta_tx(&mut tx, 1, 2, -60, "Broke", LedgerSourceType::Admin, None, 1020)
            .await
            .unwrap();
        assert_eq!((waived.requested, waived.applied), (-60, 0));

        let reward = record_time_delta_tx(&mut tx, 1, 1, 45, "Reward", LedgerSourceType::Admin, None, 1020)
            .await
            .unwrap();
        assert_eq!(reward.applied, 45);
        tx.commit().await.unwrap();

        let reasons: Vec<(String, i64)> = sqlx::query_as(
            "SELECT reason, delta FROM team_ledger WHERE team_id = 1 ORDER BY id",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(reasons[2], ("Big (-02:00 capped to -00:30: the team's whole score)".to_string(), -30));
        let blue: (String, i64) =
            sqlx::query_as("SELECT reason, delta FROM team_ledger WHERE team_id = 2")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(blue, ("Broke (-01:00 waived: the team had no time to lose)".to_string(), 0));

        // Holding time after the cap counts in full: no debt to pay off first.
        // At t=1080: holds 100 + 80, ledger -30 - 60 - 30 + 45.
        let mut tx = pool.begin().await.unwrap();
        assert_eq!(team_score_secs_tx(&mut tx, 1, 1, 1080).await.unwrap(), 180 - 75);
    }

    #[tokio::test]
    async fn running_and_paused_holders_need_a_verified_member() {
        let pool = crate::server::test_pool().await;
        sqlx::raw_sql(
            "INSERT INTO game_sessions (id, game_name, status, spectator_code, claim_code)
             VALUES (1, 'Test', 'running', 'SPEC', 'CLAIM');
             INSERT INTO teams (id, game_id, team_name) VALUES (1,1,'Red'), (2,1,'Blue');
             INSERT INTO players (id, game_id, team_id, player_name, phone_number, pin, number_confirmed, confirmation_code)
             VALUES (1,1,1,'Alex','1','hash',1,''), (2,1,1,'Sam','2','hash',0,'');
             UPDATE game_sessions SET hunted_team_id = 1;",
        ).execute(&pool).await.unwrap();
        for status in ["running", "paused"] {
            sqlx::query("UPDATE game_sessions SET status = ?")
                .bind(status)
                .execute(&pool)
                .await
                .unwrap();
            let mut tx = pool.begin().await.unwrap();
            ensure_holder_tx(&mut tx, 1).await.unwrap();
            assign_player_tx(&mut tx, 1, 1, Some(2)).await.unwrap();
            assert!(ensure_holder_tx(&mut tx, 1).await.is_err());
            tx.rollback().await.unwrap();
            let mut tx = pool.begin().await.unwrap();
            sqlx::query("UPDATE game_sessions SET hunted_team_id = 2")
                .execute(&mut *tx)
                .await
                .unwrap();
            assert!(ensure_holder_tx(&mut tx, 1).await.is_err());
            assign_player_tx(&mut tx, 1, 1, Some(2)).await.unwrap();
            ensure_holder_tx(&mut tx, 1).await.unwrap();
            tx.rollback().await.unwrap();
        }
    }
}
