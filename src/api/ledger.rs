use leptos::prelude::*;

use crate::models::{ClaimPageState, LedgerAdjustment, LedgerCurrency, Scoreboard, ViewerMode};

#[cfg(feature = "ssr")]
use rand::{rngs::StdRng, SeedableRng};
#[cfg(feature = "ssr")]
use std::collections::HashMap;

#[cfg(feature = "ssr")]
use crate::{
    api::{
        auth::{active_player_on, require_admin},
        boxes, db,
        effects::game_view,
        events,
        games::{active_game_on, generate_claim_code},
    },
    models::{
        BoxHold, GameStatus, HoldEndReason, HoldStartReason, LedgerSourceType, ServerEvent, Team,
        TeamScore,
    },
};

#[cfg(feature = "ssr")]
pub(crate) fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// Close any currently open `box_holds` span for `game_id` at `now` with `end_reason`.
#[cfg(feature = "ssr")]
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
#[cfg(feature = "ssr")]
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

/// Pick a random team in `game_id` that has at least one confirmed player.
#[cfg(feature = "ssr")]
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

    if team_ids.is_empty() {
        return Err(ServerFnError::new(
            "Need at least one team with a verified player to start",
        ));
    }

    let bytes = uuid::Uuid::new_v4();
    let idx =
        (u64::from_le_bytes(bytes.as_bytes()[0..8].try_into().unwrap()) as usize) % team_ids.len();
    Ok(team_ids[idx])
}

/// Get per-team hold totals, economy balances, active curse counts, and hold history.
/// Accessible to Gamemasters, verified players in the game, authorized spectators, or anyone once Completed.
#[server]
pub async fn get_scoreboard(
    game_id: i64,
    viewer_mode: ViewerMode,
    spectator_code: Option<String>,
) -> Result<Scoreboard, ServerFnError> {
    use crate::server::effects::EffectViewer;
    let mut tx = db()?.begin().await?;
    let (game, viewer) =
        game_view(&mut tx, game_id, viewer_mode, spectator_code.as_deref()).await?;
    let (can_see_all_cash, viewer_team_id) = match viewer {
        EffectViewer::Player { team_id } => (false, team_id),
        _ => (true, None),
    };
    let now = unix_now();

    let teams: Vec<Team> = sqlx::query_as(
        "SELECT id, game_id, team_name
         FROM teams
         WHERE game_id = ?
         ORDER BY id ASC",
    )
    .bind(game_id)
    .fetch_all(&mut *tx)
    .await?;

    let history: Vec<BoxHold> = sqlx::query_as(
        "SELECT id, game_id, team_id, started_at, ended_at, start_reason, end_reason
         FROM box_holds
         WHERE game_id = ?
         ORDER BY started_at DESC, id DESC",
    )
    .bind(game_id)
    .fetch_all(&mut *tx)
    .await?;

    let ledger_totals: Vec<(i64, LedgerCurrency, i64)> = sqlx::query_as(
        "SELECT team_id, currency, COALESCE(SUM(delta), 0)
         FROM team_ledger
         WHERE game_id = ?
         GROUP BY team_id, currency",
    )
    .bind(game_id)
    .fetch_all(&mut *tx)
    .await?;

    let mut cash_by_team: HashMap<i64, i64> = HashMap::new();
    let mut bonus_secs_by_team: HashMap<i64, i64> = HashMap::new();
    for (tid, currency, sum) in ledger_totals {
        match currency {
            LedgerCurrency::Cash => {
                cash_by_team.insert(tid, sum);
            }
            LedgerCurrency::TimeSecs => {
                bonus_secs_by_team.insert(tid, sum);
            }
        }
    }

    let active_curses: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT target_team_id, COUNT(*)
         FROM timed_effects
         WHERE game_id = ? AND kind = 'curse' AND status = 'active' AND target_team_id IS NOT NULL
         GROUP BY target_team_id",
    )
    .bind(game_id)
    .fetch_all(&mut *tx)
    .await?;
    let immunity_remaining_secs = match game.status {
        GameStatus::Paused if history.first().map(|h| h.team_id) != game.hunted_team_id => {
            // A handoff during pause only opens its new capture span on resume.
            game.tag_immunity_secs
        }
        GameStatus::Running | GameStatus::Paused => {
            remaining_immunity_secs(&mut *tx, game.id, game.tag_immunity_secs, now).await?
        }
        _ => 0,
    };
    tx.commit().await?;
    let curse_count_by_team: HashMap<i64, i64> = active_curses.into_iter().collect();

    let mut team_scores: Vec<TeamScore> = teams
        .into_iter()
        .map(|team| {
            let mut banked_secs = 0i64;
            let mut holding_since = None;
            let mut hold_count = 0i64;

            for hold in history.iter().filter(|h| h.team_id == team.id) {
                if hold.start_reason != HoldStartReason::Resume {
                    hold_count += 1;
                }
                match hold.ended_at {
                    Some(end) => banked_secs += (end - hold.started_at).max(0),
                    None => holding_since = Some(hold.started_at),
                }
            }

            let bonus_secs = *bonus_secs_by_team.get(&team.id).unwrap_or(&0);
            let cash = if can_see_all_cash || viewer_team_id == Some(team.id) {
                Some(*cash_by_team.get(&team.id).unwrap_or(&0))
            } else {
                None
            };
            let active_curse_count = *curse_count_by_team.get(&team.id).unwrap_or(&0);

            TeamScore {
                team_id: team.id,
                team_name: team.team_name,
                banked_secs,
                holding_since,
                bonus_secs,
                cash,
                active_curse_count,
                is_hunted: game.hunted_team_id == Some(team.id),
                hold_count,
            }
        })
        .collect();

    team_scores.sort_by_key(|team| (std::cmp::Reverse(team.total_secs(now)), team.team_id));

    Ok(Scoreboard {
        immunity_remaining_secs,
        game_id: game.id,
        status: game.status,
        hunted_team_id: game.hunted_team_id,
        server_now: now,
        teams: team_scores,
        history,
    })
}

/// Append a single `team_ledger` entry inside an existing transaction.
#[cfg(feature = "ssr")]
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
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO team_ledger
             (game_id, team_id, currency, delta, reason, source_type, source_id, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)
         RETURNING id",
    )
    .bind(game_id)
    .bind(team_id)
    .bind(currency)
    .bind(delta)
    .bind(reason)
    .bind(source_type)
    .bind(source_id)
    .bind(now)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

/// A team's live score in seconds: holding time (an open hold counts up to `now`)
/// plus its time ledger, floored at 0 like the scoreboard.
#[cfg(feature = "ssr")]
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
pub fn cap_time_penalty(score_secs: i64, delta: i64) -> i64 {
    if delta >= 0 {
        delta
    } else {
        delta.max(-score_secs.max(0))
    }
}

#[cfg(feature = "ssr")]
fn format_mmss(secs: i64) -> String {
    let s = secs.abs();
    format!("{}:{:02}", s / 60, s % 60)
}

/// Record a time reward or penalty, capping penalties at the team's live score.
/// The ledger stores what was actually taken, and the reason notes the requested
/// amount when it was capped. Every penalty should go through here.
#[cfg(feature = "ssr")]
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
            format_mmss(delta)
        )
    } else {
        format!(
            "{reason} (-{} capped to -{}: the team's whole score)",
            format_mmss(delta),
            format_mmss(applied)
        )
    };
    record_ledger_tx(
        tx,
        game_id,
        team_id,
        LedgerCurrency::TimeSecs,
        applied,
        &reason,
        source_type,
        source_id,
        now,
    )
    .await?;
    Ok(LedgerAdjustment {
        currency: LedgerCurrency::TimeSecs,
        requested: delta,
        applied,
    })
}

/// Gamemaster manual cash or points adjustment for a team.
#[server]
pub async fn admin_adjust_team_ledger(
    game_id: i64,
    team_id: i64,
    currency: LedgerCurrency,
    delta: i64,
    reason: String,
) -> Result<LedgerAdjustment, ServerFnError> {
    require_admin().await?;
    if delta == 0 {
        return Err(ServerFnError::new("Adjustment amount must be non-zero"));
    }
    let clean_reason = reason.trim();
    if clean_reason.is_empty() {
        return Err(ServerFnError::new(
            "Enter a short reason for the adjustment",
        ));
    }

    let pool = db()?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;

    let valid_team: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM teams WHERE id = ? AND game_id = ?)")
            .bind(team_id)
            .bind(game_id)
            .fetch_one(&mut *tx)
            .await?;
    if !valid_team {
        return Err(ServerFnError::new("Team does not belong to this game"));
    }

    let now = unix_now();
    let adjustment = match currency {
        LedgerCurrency::TimeSecs => {
            record_time_delta_tx(
                &mut tx,
                game_id,
                team_id,
                delta,
                clean_reason,
                LedgerSourceType::Admin,
                None,
                now,
            )
            .await?
        }
        LedgerCurrency::Cash => {
            record_ledger_tx(
                &mut tx,
                game_id,
                team_id,
                currency,
                delta,
                clean_reason,
                LedgerSourceType::Admin,
                None,
                now,
            )
            .await?;
            LedgerAdjustment {
                currency,
                requested: delta,
                applied: delta,
            }
        }
    };

    tx.commit().await?;

    let bus = events()?;
    bus.emit_game(game_id, ServerEvent::ScoresChanged { game_id });
    Ok(adjustment)
}

/// Returns remaining immunity seconds based on *running* hold time since the latest
/// non-resume capture (pausing freezes immunity rather than consuming it).
#[cfg(feature = "ssr")]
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

/// Inspect whether the current browser/player can claim The Box using a rolling NFC `code`.
#[server]
pub async fn get_claim_page_state(code: String) -> Result<ClaimPageState, ServerFnError> {
    let normalized = code.trim().to_ascii_uppercase();
    let mut tx = db()?.begin().await?;
    let Some(game) = active_game_on(&mut *tx).await? else {
        return Ok(ClaimPageState::InvalidOrExpired);
    };

    let active_code: String =
        sqlx::query_scalar("SELECT claim_code FROM game_sessions WHERE id = ? LIMIT 1")
            .bind(game.id)
            .fetch_one(&mut *tx)
            .await?;

    if normalized.is_empty() || active_code != normalized {
        return Ok(ClaimPageState::InvalidOrExpired);
    }

    if game.status != GameStatus::Running {
        return Ok(ClaimPageState::GameNotRunning {
            game_name: game.game_name,
            status: game.status,
        });
    }

    let Some(player) = active_player_on(&mut *tx).await? else {
        return Ok(ClaimPageState::NeedLogin {
            game_name: game.game_name,
        });
    };

    if !player.number_confirmed {
        return Ok(ClaimPageState::NeedPhoneConfirm);
    }

    let Some(team_id) = player.team_id else {
        return Ok(ClaimPageState::NotOnTeam);
    };

    let team_name: String = sqlx::query_scalar("SELECT team_name FROM teams WHERE id = ? LIMIT 1")
        .bind(team_id)
        .fetch_one(&mut *tx)
        .await?;

    if game.hunted_team_id == Some(team_id) {
        return Ok(ClaimPageState::AlreadyHunted { team_name });
    }
    if let Some(lock) = crate::server::cards::open_lock(&mut tx, game.id, team_id).await? {
        return Ok(ClaimPageState::ChallengeLocked {
            card: match lock {
                crate::server::cards::Lock::Pending => None,
                crate::server::cards::Lock::Picked(id) => Some(id),
            },
        });
    }

    let server_now = unix_now();
    let remaining =
        remaining_immunity_secs(&mut *tx, game.id, game.tag_immunity_secs, server_now).await?;
    if remaining > 0 {
        return Ok(ClaimPageState::ImmunityActive {
            server_now,
            remaining_secs: remaining,
        });
    }

    Ok(ClaimPageState::ReadyToClaim {
        game_name: game.game_name,
        team_name,
        code: normalized,
    })
}

/// Claim The Box for the calling player's team using the active game's rolling NFC `code`.
/// All eligibility checks and compare-and-roll execute inside a single write transaction.
#[server]
pub async fn claim_box_with_code(code: String) -> Result<String, ServerFnError> {
    let normalized = code.trim().to_ascii_uppercase();
    if normalized.is_empty() {
        return Err(ServerFnError::new(
            "Tap the NFC tag on The Box to open the claim link",
        ));
    }

    use crate::server::cookies;
    let token = cookies::get_cookie(cookies::PLAYER_COOKIE)
        .await?
        .ok_or_else(|| ServerFnError::new("Unauthorized"))?;
    let state = crate::api::app_state()?;
    let (game_id, team_name, new_code, changes) =
        claim_for_session(&state.pool, &token, &normalized).await?;
    state.boxes.sync_claim_nfc_all(&new_code);
    state.boxes.play_sound_all("success");

    state.events.emit_game(game_id, ServerEvent::Handoff { game_id });
    crate::server::cards::publish_game(&state, game_id, &changes);
    Ok(team_name)
}

#[cfg(feature = "ssr")]
async fn claim_for_session(
    pool: &sqlx::SqlitePool,
    token: &str,
    normalized: &str,
) -> Result<(i64, String, String, crate::server::cards::Changes), ServerFnError> {
    // Acquire write intent before reading. A simultaneous tap then sees the rolled code
    // instead of failing while upgrading an obsolete SQLite WAL snapshot.
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let now = unix_now();
    let new_code = generate_claim_code();

    // Re-read authoritative active game + player membership inside the transaction.
    let active_row: Option<(i64, GameStatus, Option<i64>, i64)> = sqlx::query_as(
        "SELECT id, status, hunted_team_id, tag_immunity_secs
         FROM game_sessions
         WHERE is_active = 1
         LIMIT 1",
    )
    .fetch_optional(&mut *tx)
    .await?;

    let Some((game_id, status, hunted_team_id, tag_immunity_secs)) = active_row else {
        return Err(ServerFnError::new("No active game"));
    };
    if status != GameStatus::Running {
        return Err(ServerFnError::new(
            "The box can only be claimed while the game is running",
        ));
    }

    let team_row: Option<(i64, String)> = sqlx::query_as(
        "SELECT t.id, t.team_name
         FROM auth_sessions s
         JOIN players p ON p.id = s.player_id
         JOIN teams t ON t.id = p.team_id AND t.game_id = p.game_id
         WHERE s.token = ? AND s.is_admin = 0 AND s.created_at > unixepoch() - ?
           AND p.game_id = ? AND p.number_confirmed = 1
         LIMIT 1",
    )
    .bind(token)
    .bind(crate::server::cookies::SESSION_MAX_AGE_SECS)
    .bind(game_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some((team_id, team_name)) = team_row else {
        return Err(ServerFnError::new(
            "You must be a verified member of a team in the active game",
        ));
    };

    if hunted_team_id == Some(team_id) {
        return Err(ServerFnError::new("Your team already holds the box"));
    }

    let remaining = remaining_immunity_secs(&mut *tx, game_id, tag_immunity_secs, now).await?;
    if remaining > 0 {
        return Err(ServerFnError::new(format!(
            "Tag immunity active ({remaining}s remaining)"
        )));
    }

    // Atomic compare-and-roll ensures two Hunters tapping at once cannot double-claim.
    let updated = sqlx::query(
        "UPDATE game_sessions
         SET claim_code = ?
         WHERE id = ? AND is_active = 1 AND status = 'running' AND claim_code = ?",
    )
    .bind(&new_code)
    .bind(game_id)
    .bind(normalized)
    .execute(&mut *tx)
    .await?
    .rows_affected();

    if updated == 0 {
        return Err(ServerFnError::new(
            "Claim code expired or already used — tap The Box again",
        ));
    }

    if crate::server::cards::open_lock(&mut tx, game_id, team_id)
        .await?
        .is_some()
    {
        return Err(ServerFnError::new(
            "Complete your mandatory challenge before claiming The Box",
        ));
    }
    open_hold_tx(
        &mut tx,
        game_id,
        team_id,
        now,
        HoldStartReason::Claim,
        HoldEndReason::Claimed,
    )
    .await?;

    let mut rng = StdRng::from_os_rng();
    let changes =
        crate::server::cards::handoff_tx(&mut tx, game_id, team_id, now, "claim", &mut rng).await?;
    tx.commit().await?;
    Ok((game_id, team_name, new_code, changes))
}

/// Gamemaster override to transfer box ownership to a specific team (Running or Paused).
#[server]
pub async fn admin_set_hunted(game_id: i64, team_id: i64) -> Result<(), ServerFnError> {
    require_admin().await?;

    let pool = db()?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;

    // Validate game status inside the write transaction so a concurrent pause/complete
    // can never be crossed (C2).
    let row: Option<(GameStatus, bool, Option<i64>)> = sqlx::query_as(
        "SELECT status, is_active, hunted_team_id FROM game_sessions WHERE id = ? LIMIT 1",
    )
    .bind(game_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((status, is_active, current_holder)) = row else {
        return Err(ServerFnError::new("Game not found"));
    };

    if !matches!(status, GameStatus::Running | GameStatus::Paused) {
        return Err(ServerFnError::new(
            "Box ownership can only be changed while a game is running or paused",
        ));
    }

    if current_holder == Some(team_id) {
        return Err(ServerFnError::new("That team already holds the box"));
    }

    let valid_team: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM teams WHERE id = ? AND game_id = ?)")
            .bind(team_id)
            .bind(game_id)
            .fetch_one(&mut *tx)
            .await?;
    if !valid_team {
        return Err(ServerFnError::new("Team does not belong to this game"));
    }

    let now = unix_now();
    let new_code = generate_claim_code();
    if status == GameStatus::Running {
        open_hold_tx(
            &mut tx,
            game_id,
            team_id,
            now,
            HoldStartReason::AdminOverride,
            HoldEndReason::AdminOverride,
        )
        .await?;
    } else {
        // While paused, record who will hold the box when resumed (no open span yet).
        close_open_hold_tx(&mut tx, game_id, now, HoldEndReason::AdminOverride).await?;
        sqlx::query("UPDATE game_sessions SET hunted_team_id = ? WHERE id = ?")
            .bind(team_id)
            .bind(game_id)
            .execute(&mut *tx)
            .await?;
    }

    crate::api::teams::ensure_holder_tx(&mut tx, game_id).await?;
    let mut rng = StdRng::from_os_rng();
    let changes =
        crate::server::cards::handoff_tx(&mut tx, game_id, team_id, now, "admin_override", &mut rng)
            .await?;
    sqlx::query("UPDATE game_sessions SET claim_code = ? WHERE id = ?")
        .bind(&new_code)
        .bind(game_id)
        .execute(&mut *tx)
        .await?;

    tx.commit().await?;

    if is_active {
        boxes()?.sync_claim_nfc_all(&new_code);
    }

    events()?.emit_game(game_id, ServerEvent::Handoff { game_id });
    crate::server::cards::publish_game(&crate::api::app_state()?, game_id, &changes);
    Ok(())
}

#[cfg(all(test, feature = "ssr"))]
mod tests {
    use super::*;
    use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};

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
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::migrate!().run(&pool).await.unwrap();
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
        assert_eq!(reasons[2], ("Big (-2:00 capped to -0:30: the team's whole score)".to_string(), -30));
        let blue: (String, i64) =
            sqlx::query_as("SELECT reason, delta FROM team_ledger WHERE team_id = 2")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(blue, ("Broke (-1:00 waived: the team had no time to lose)".to_string(), 0));

        // Holding time after the cap counts in full: no debt to pay off first.
        // At t=1080: holds 100 + 80, ledger -30 - 60 - 30 + 45.
        let mut tx = pool.begin().await.unwrap();
        assert_eq!(team_score_secs_tx(&mut tx, 1, 1, 1080).await.unwrap(), 180 - 75);
    }

    #[tokio::test]
    async fn simultaneous_claims_roll_the_code_once_and_preserve_reader_snapshot() {
        let path = std::env::temp_dir().join(format!("gps-claim-{}.db", uuid::Uuid::new_v4()));
        let pool = SqlitePoolOptions::new()
            .max_connections(3)
            .connect_with(
                SqliteConnectOptions::new()
                    .filename(&path)
                    .create_if_missing(true)
                    .journal_mode(SqliteJournalMode::Wal),
            )
            .await
            .unwrap();
        sqlx::migrate!().run(&pool).await.unwrap();
        sqlx::raw_sql(
            "INSERT INTO game_sessions (id, game_name, status, is_active, spectator_code, claim_code)
             VALUES (1, 'Test', 'running', 1, 'SPECTATE', 'CLAIM');
             INSERT INTO teams (id, game_id, team_name) VALUES (1,1,'Red'), (2,1,'Blue'), (3,1,'Green');
             INSERT INTO players (id, game_id, team_id, player_name, phone_number, pin, number_confirmed, confirmation_code)
             VALUES (1,1,1,'Alex','1','hash',1,''), (2,1,2,'Sam','2','hash',1,''), (3,1,3,'Jo','3','hash',1,'');
             INSERT INTO auth_sessions (token, player_id) VALUES ('blue',2), ('green',3);
             UPDATE game_sessions SET hunted_team_id = 1;
             INSERT INTO box_holds (game_id,team_id,start_reason) VALUES (1,1,'game_start');",
        ).execute(&pool).await.unwrap();
        let mut reader = pool.begin().await.unwrap();
        let (before, _) = game_view(&mut reader, 1, ViewerMode::Spectator, Some("SPECTATE"))
            .await
            .unwrap();
        assert_eq!(before.hunted_team_id, Some(1));
        assert!(claim_for_session(&pool, "revoked", "CLAIM").await.is_err());
        let (blue, green) = tokio::join!(
            claim_for_session(&pool, "blue", "CLAIM"),
            claim_for_session(&pool, "green", "CLAIM"),
        );
        let (winner, loser) = match (blue, green) {
            (Ok(_), Err(e)) => (2, e),
            (Err(e), Ok(_)) => (3, e),
            outcomes => panic!("Expected one successful claim: {outcomes:?}"),
        };
        assert!(loser.to_string().contains("already used"), "{loser}");
        let hold: i64 = sqlx::query_scalar("SELECT team_id FROM box_holds WHERE ended_at IS NULL")
            .fetch_one(&mut *reader)
            .await
            .unwrap();
        assert_eq!(hold, 1);
        reader.commit().await.unwrap();
        let holds: Vec<(i64, bool)> =
            sqlx::query_as("SELECT team_id, ended_at IS NULL FROM box_holds ORDER BY id")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(holds, vec![(1, false), (winner, true)]);
        let current: (i64, String) =
            sqlx::query_as("SELECT hunted_team_id, claim_code FROM game_sessions")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(current.0, winner);
        assert_ne!(current.1, "CLAIM");
        pool.close().await;
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn a_locked_team_cannot_claim_and_a_claim_locks_the_old_holder() {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::migrate!().run(&pool).await.unwrap();
        sqlx::raw_sql(
            "INSERT INTO game_sessions (id, game_name, status, is_active, spectator_code, claim_code)
             VALUES (1, 'Test', 'running', 1, 'SPECTATE', 'CLAIM');
             INSERT INTO teams (id, game_id, team_name) VALUES (1,1,'Red'), (2,1,'Blue'), (3,1,'Green');
             INSERT INTO players (id, game_id, team_id, player_name, phone_number, pin, number_confirmed, confirmation_code)
             VALUES (1,1,1,'Alex','1','hash',1,''), (2,1,2,'Sam','2','hash',1,''), (3,1,3,'Jo','3','hash',1,'');
             INSERT INTO auth_sessions (token, player_id) VALUES ('blue',2), ('green',3);
             UPDATE game_sessions SET hunted_team_id = 1;
             INSERT INTO box_holds (game_id,team_id,start_reason) VALUES (1,1,'game_start');
             -- Red holds a challenge. Green is still doing an earlier mandatory one.
             INSERT INTO game_cards (id, game_id, pack_id, card_key, kind, category, template_key, definition_json)
             VALUES (1,1,'test','walk','challenge','Test','t','{}');
             INSERT INTO game_card_copies (id, game_id, game_card_id, kind, location)
             VALUES (1,1,1,'challenge','held'), (2,1,1,'challenge','held');
             INSERT INTO game_card_instances (id, game_id, copy_id, team_id, acquired_via)
             VALUES (1,1,1,1,'deal'), (2,1,2,3,'deal');
             INSERT INTO team_challenge_locks (game_id, team_id, instance_id, reason) VALUES (1,3,2,'claim');",
        )
        .execute(&pool)
        .await
        .unwrap();
        let refused = claim_for_session(&pool, "green", "CLAIM")
            .await
            .unwrap_err();
        assert!(
            refused.to_string().contains("mandatory challenge"),
            "{refused}"
        );

        claim_for_session(&pool, "blue", "CLAIM").await.unwrap();
        let locks: Vec<(i64, Option<i64>)> = sqlx::query_as(
            "SELECT team_id, instance_id FROM team_challenge_locks WHERE cleared_at IS NULL ORDER BY team_id",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        // Red lost The Box and has to pick a challenge; Green keeps its lock.
        assert_eq!(locks, [(1, None), (3, Some(2))]);
    }
}
