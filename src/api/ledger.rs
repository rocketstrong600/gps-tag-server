use leptos::prelude::*;

use crate::models::{ClaimPageState, LedgerCurrency, Scoreboard, ViewerMode};

#[cfg(feature = "ssr")]
use std::collections::HashMap;

#[cfg(feature = "ssr")]
use crate::{
    api::{
        auth::{get_active_player, is_admin, require_admin, require_confirmed_player},
        boxes, db, events,
        games::{generate_claim_code, get_active_game, get_game},
        spectator::is_spectator_of_with_code,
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
    let game = get_game(game_id)
        .await?
        .ok_or_else(|| ServerFnError::new("Game not found"))?;

    // Explicitly authorize only the requested presentation role so shared-browser cookies
    // (e.g. GM opening /spectate or a player with a stale spectator cookie) never bleed (S1).
    let (viewer_is_admin, viewer_is_spectator, viewer_player) = match viewer_mode {
        ViewerMode::Admin => {
            if !is_admin().await? {
                return Err(ServerFnError::new("Unauthorized"));
            }
            (true, false, None)
        }
        ViewerMode::Spectator => {
            let ok = is_spectator_of_with_code(game_id, spectator_code.as_deref()).await?
                || (game.status == GameStatus::Completed);
            if !ok {
                return Err(ServerFnError::new("Unauthorized"));
            }
            (false, true, None)
        }
        ViewerMode::Player => {
            let p = get_active_player().await?;
            if game.status != GameStatus::Completed {
                let allowed = p
                    .as_ref()
                    .is_some_and(|pl| pl.number_confirmed && pl.game_id == game_id);
                if !allowed {
                    return Err(ServerFnError::new("Unauthorized"));
                }
            }
            (false, false, p)
        }
    };

    let viewer_team_id = viewer_player.as_ref().and_then(|p| p.team_id);
    let can_see_all_cash =
        viewer_is_admin || viewer_is_spectator || game.status == GameStatus::Completed;

    let pool = db()?;
    let now = unix_now();

    let teams: Vec<Team> = sqlx::query_as(
        "SELECT id, game_id, team_name
         FROM teams
         WHERE game_id = ?
         ORDER BY id ASC",
    )
    .bind(game_id)
    .fetch_all(&pool)
    .await?;

    let history: Vec<BoxHold> = sqlx::query_as(
        "SELECT id, game_id, team_id, started_at, ended_at, start_reason, end_reason
         FROM box_holds
         WHERE game_id = ?
         ORDER BY started_at DESC, id DESC",
    )
    .bind(game_id)
    .fetch_all(&pool)
    .await?;

    let ledger_totals: Vec<(i64, LedgerCurrency, i64)> = sqlx::query_as(
        "SELECT team_id, currency, COALESCE(SUM(delta), 0)
         FROM team_ledger
         WHERE game_id = ?
         GROUP BY team_id, currency",
    )
    .bind(game_id)
    .fetch_all(&pool)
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
    .fetch_all(&pool)
    .await?;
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

    // Sort highest effective time score first (tie-break by team_id).
    team_scores.sort_by(|a, b| {
        let a_total =
            (a.banked_secs + a.holding_since.map_or(0, |s| (now - s).max(0)) + a.bonus_secs).max(0);
        let b_total =
            (b.banked_secs + b.holding_since.map_or(0, |s| (now - s).max(0)) + b.bonus_secs).max(0);
        b_total
            .cmp(&a_total)
            .then_with(|| a.team_id.cmp(&b.team_id))
    });

    Ok(Scoreboard {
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

/// Gamemaster manual cash or points adjustment for a team.
#[server]
pub async fn admin_adjust_team_ledger(
    game_id: i64,
    team_id: i64,
    currency: LedgerCurrency,
    delta: i64,
    reason: String,
) -> Result<(), ServerFnError> {
    require_admin().await?;
    if delta == 0 {
        return Err(ServerFnError::new("Adjustment amount must be non-zero"));
    }
    let clean_reason = reason.trim();
    if clean_reason.is_empty() {
        return Err(ServerFnError::new("Enter a short reason for the adjustment"));
    }

    let pool = db()?;
    let mut tx = pool.begin().await?;

    let valid_team: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM teams WHERE id = ? AND game_id = ?)")
            .bind(team_id)
            .bind(game_id)
            .fetch_one(&mut *tx)
            .await?;
    if !valid_team {
        return Err(ServerFnError::new("Team does not belong to this game"));
    }

    record_ledger_tx(
        &mut tx,
        game_id,
        team_id,
        currency,
        delta,
        clean_reason,
        LedgerSourceType::Admin,
        None,
        unix_now(),
    )
    .await?;

    tx.commit().await?;

    let bus = events()?;
    bus.emit_game(game_id, ServerEvent::ScoresChanged { game_id });
    bus.emit_game(game_id, ServerEvent::EffectsChanged { game_id });
    Ok(())
}

/// Returns remaining immunity seconds based on *running* hold time since the latest
/// non-resume capture (pausing freezes immunity rather than consuming it).
#[cfg(feature = "ssr")]
async fn remaining_immunity_secs<'e, E>(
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
    let Some(game) = get_active_game().await? else {
        return Ok(ClaimPageState::InvalidOrExpired);
    };

    let pool = db()?;
    let active_code: String =
        sqlx::query_scalar("SELECT claim_code FROM game_sessions WHERE id = ? LIMIT 1")
            .bind(game.id)
            .fetch_one(&pool)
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

    let Some(player) = get_active_player().await? else {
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
        .fetch_one(&pool)
        .await?;

    if game.hunted_team_id == Some(team_id) {
        return Ok(ClaimPageState::AlreadyHunted { team_name });
    }

    let remaining =
        remaining_immunity_secs(&pool, game.id, game.tag_immunity_secs, unix_now()).await?;
    if remaining > 0 {
        return Ok(ClaimPageState::ImmunityActive {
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
        return Err(ServerFnError::new("Enter or tap the box NFC claim code"));
    }

    let caller = require_confirmed_player().await?;
    let pool = db()?;
    let now = unix_now();
    let new_code = generate_claim_code();

    let mut tx = pool.begin().await?;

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
         FROM players p
         JOIN teams t ON t.id = p.team_id AND t.game_id = p.game_id
         WHERE p.id = ? AND p.game_id = ? AND p.number_confirmed = 1
         LIMIT 1",
    )
    .bind(caller.id)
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
            "Post-tag immunity active ({remaining}s remaining)"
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
    .bind(&normalized)
    .execute(&mut *tx)
    .await?
    .rows_affected();

    if updated == 0 {
        return Err(ServerFnError::new(
            "Claim code expired or already used — tap The Box again",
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

    tx.commit().await?;

    let box_mgr = boxes()?;
    box_mgr.sync_claim_nfc_all(&new_code);
    box_mgr.play_sound_all("success");

    let bus = events()?;
    bus.emit_all(ServerEvent::GameChanged {
        game_id: Some(game_id),
    });
    bus.emit_game(game_id, ServerEvent::ScoresChanged { game_id });
    Ok(team_name)
}

/// Gamemaster override to transfer box ownership to a specific team (Running or Paused).
#[server]
pub async fn admin_set_hunted(game_id: i64, team_id: i64) -> Result<(), ServerFnError> {
    require_admin().await?;

    let pool = db()?;
    let mut tx = pool.begin().await?;

    // Validate game status inside the write transaction so a concurrent pause/complete
    // can never be crossed (C2).
    let row: Option<(GameStatus, bool)> =
        sqlx::query_as("SELECT status, is_active FROM game_sessions WHERE id = ? LIMIT 1")
            .bind(game_id)
            .fetch_optional(&mut *tx)
            .await?;
    let Some((status, is_active)) = row else {
        return Err(ServerFnError::new("Game not found"));
    };

    if !matches!(status, GameStatus::Running | GameStatus::Paused) {
        return Err(ServerFnError::new(
            "Box ownership can only be changed while a game is running or paused",
        ));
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

    sqlx::query("UPDATE game_sessions SET claim_code = ? WHERE id = ?")
        .bind(&new_code)
        .bind(game_id)
        .execute(&mut *tx)
        .await?;

    tx.commit().await?;

    if is_active {
        boxes()?.sync_claim_nfc_all(&new_code);
    }

    let bus = events()?;
    if is_active {
        bus.emit_all(ServerEvent::GameChanged {
            game_id: Some(game_id),
        });
    } else {
        bus.emit_admins(ServerEvent::GameChanged {
            game_id: Some(game_id),
        });
    }
    bus.emit_game(game_id, ServerEvent::ScoresChanged { game_id });
    Ok(())
}
