use leptos::prelude::*;

use crate::models::{
    AdminGameState, AdminHomeState, GameSession, GameSettings, SessionState, TeamAllocRule,
};

#[cfg(feature = "ssr")]
pub(crate) mod settings;

#[cfg(feature = "ssr")]
use crate::{
    api::{
        auth::{active_player_on, is_admin, require_admin},
        boxes, db, effects_mgr, events,
        ledger::{close_open_hold_tx, open_hold_tx, pick_random_team_tx},
        srv_cfg,
        teams::auto_assign_teams_tx,
    },
    models::{GameStatus, HoldEndReason, HoldStartReason, ServerEvent},
    server::{
        cards::{box_curses::BoxReport, BoxOp},
        effects::{cancel_game_effects_tx, pause_game_effects_tx, resume_game_effects_tx},
        pack_snapshot::{seed_default_enabled_packs_tx, snapshot_game_packs_tx},
        unix_now,
    },
};

#[cfg(feature = "ssr")]
fn emit_game_changed(game_id: i64, is_active: bool) -> Result<(), ServerFnError> {
    let bus = events()?;
    let ev = ServerEvent::GameChanged { game_id };
    if is_active {
        // Include logged-out browsers watching the active lobby.
        bus.emit_all(ev);
    } else {
        bus.emit_game(game_id, ev);
    }
    Ok(())
}

#[cfg(feature = "ssr")]
pub(crate) fn generate_code(len: usize) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let bytes = uuid::Uuid::new_v4();
    bytes.as_bytes()[..len]
        .iter()
        .map(|b| ALPHABET[(*b as usize) % ALPHABET.len()] as char)
        .collect()
}

#[cfg(feature = "ssr")]
pub(crate) fn generate_spectator_code() -> String {
    generate_code(8)
}

#[cfg(feature = "ssr")]
pub(crate) fn generate_claim_code() -> String {
    generate_code(10)
}

/// Create Game
#[server]
pub async fn create_game(
    game_name: String,
    team_alloc_rule: TeamAllocRule,
    max_teams_rule: Option<i64>,
    tag_immunity_secs: Option<i64>,
    starting_cash: Option<i64>,
) -> Result<GameSession, ServerFnError> {
    require_admin().await?;
    let pool = db()?;
    let cfg = srv_cfg()?;
    let spectator_code = generate_spectator_code();
    let claim_code = generate_claim_code();
    let immunity = tag_immunity_secs.unwrap_or(0).max(0);
    let cash = starting_cash.unwrap_or(0).max(0);

    let mut tx = pool.begin().await?;
    let game = sqlx::query_as::<_, GameSession>(
        "INSERT INTO game_sessions (
             game_name, team_alloc_rule, max_teams_rule,
             spectator_code, claim_code, tag_immunity_secs,
             starting_cash, time_zone
         )
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)
         RETURNING id, game_name, is_active, status, team_alloc_rule, max_teams_rule,
                   hunted_team_id, tag_immunity_secs,
                   starting_cash, challenge_hand_limit, curse_hand_limit,
                   powerup_hand_limit, time_zone",
    )
    .bind(&game_name)
    .bind(team_alloc_rule)
    .bind(max_teams_rule)
    .bind(&spectator_code)
    .bind(&claim_code)
    .bind(immunity)
    .bind(cash)
    .bind(&cfg.time_zone)
    .fetch_one(&mut *tx)
    .await?;

    seed_default_enabled_packs_tx(&mut tx, game.id, &cfg.packs_dir).await?;
    tx.commit().await?;

    events()?.emit_admins(ServerEvent::GameCreated { game_id: game.id });
    Ok(game)
}

/// Get Game by ID
#[server]
pub async fn get_game(id: i64) -> Result<Option<GameSession>, ServerFnError> {
    game_on(&db()?, id).await
}

#[cfg(feature = "ssr")]
pub(crate) async fn game_on<'e>(
    conn: impl sqlx::Executor<'e, Database = sqlx::Sqlite>,
    id: i64,
) -> Result<Option<GameSession>, ServerFnError> {
    let game = sqlx::query_as::<_, GameSession>(
        "SELECT id, game_name, is_active, status, team_alloc_rule, max_teams_rule,
                hunted_team_id, tag_immunity_secs,
                starting_cash, challenge_hand_limit, curse_hand_limit,
                powerup_hand_limit, time_zone
         FROM game_sessions
         WHERE id = ?
         LIMIT 1",
    )
    .bind(id)
    .fetch_optional(conn)
    .await?;

    Ok(game)
}

/// Get All Games
#[server]
pub async fn get_games() -> Result<Vec<GameSession>, ServerFnError> {
    require_admin().await?;
    let pool = db()?;

    let games: Vec<GameSession> = sqlx::query_as::<_, GameSession>(
        "SELECT id, game_name, is_active, status, team_alloc_rule, max_teams_rule,
                hunted_team_id, tag_immunity_secs,
                starting_cash, challenge_hand_limit, curse_hand_limit,
                powerup_hand_limit, time_zone
         FROM game_sessions
         ORDER BY created_at DESC",
    )
    .fetch_all(&pool)
    .await?;

    Ok(games)
}

/// Delete Game
#[server]
pub async fn delete_game(id: i64) -> Result<(), ServerFnError> {
    require_admin().await?;
    let pool = db()?;

    sqlx::query("DELETE FROM game_sessions WHERE id = ?")
        .bind(id)
        .execute(&pool)
        .await?;
    let uploads = crate::api::app_state()?.server_config.uploads_dir.clone();
    crate::server::media::remove_game_uploads(&uploads, id).await;
    // Its curses went with it, so a Box still enforcing one should stop.
    boxes()?.report(BoxReport::Curses(vec![BoxOp::Resync]));
    events()?.emit_all(ServerEvent::GameChanged { game_id: id });
    Ok(())
}

#[server]
pub async fn get_admin_home() -> Result<AdminHomeState, ServerFnError> {
    if !is_admin().await? {
        return Ok(AdminHomeState::Unauthorized);
    }

    let games = get_games().await?;
    Ok(AdminHomeState::Authorized { games })
}

#[server]
pub async fn get_admin_game(id: i64) -> Result<AdminGameState, ServerFnError> {
    let mut tx = db()?.begin().await?;
    if !crate::api::auth::is_admin_on(&mut *tx).await? {
        return Ok(AdminGameState::Unauthorized);
    }
    let Some(game) = game_on(&mut *tx, id).await? else {
        return Ok(AdminGameState::NotFound);
    };
    let (settings, spectator_code, claim_code) = settings::load(&mut tx, &game).await?;
    tx.commit().await?;

    Ok(AdminGameState::Authorized {
        game: Box::new(game),
        settings,
        spectator_code,
        claim_code,
    })
}

/// Rotate a game's rolling NFC claim code and push it to any connected boxes if active.
#[server]
pub async fn admin_rotate_claim_code(game_id: i64) -> Result<String, ServerFnError> {
    require_admin().await?;
    let pool = db()?;
    let new_code = generate_claim_code();

    let is_active: Option<bool> = sqlx::query_scalar(
        "UPDATE game_sessions
         SET claim_code = ?
         WHERE id = ?
         RETURNING is_active",
    )
    .bind(&new_code)
    .bind(game_id)
    .fetch_optional(&pool)
    .await?;

    let Some(is_active) = is_active else {
        return Err(ServerFnError::new("Game not found"));
    };

    if is_active {
        boxes()?.sync_claim_nfc_all(&new_code);
    }
    events()?.emit_game(game_id, ServerEvent::ClaimCodeChanged { game_id });
    Ok(new_code)
}

/// Rotate a game's spectator code, immediately revoking all previously shared links/cookies.
#[server]
pub async fn admin_rotate_spectator_code(game_id: i64) -> Result<String, ServerFnError> {
    require_admin().await?;
    let pool = db()?;
    let new_code = generate_spectator_code();

    let rows = sqlx::query("UPDATE game_sessions SET spectator_code = ? WHERE id = ?")
        .bind(&new_code)
        .bind(game_id)
        .execute(&pool)
        .await?
        .rows_affected();

    if rows == 0 {
        return Err(ServerFnError::new("Game not found"));
    }

    // Emit to All so revoked spectator sessions immediately refetch and lose access.
    events()?.emit_all(ServerEvent::SpectatorCodeChanged { game_id });
    Ok(new_code)
}

/// Largest hand limit the Gamemaster can set.
pub const MAX_HAND_LIMIT: i64 = 50;

/// Update the GM's card and clock controls together, while the game is in setup.
#[server(input = leptos::server_fn::codec::Json)]
pub async fn admin_update_game_settings(
    game_id: i64,
    settings: GameSettings,
) -> Result<(), ServerFnError> {
    require_admin().await?;
    let active = settings::save(&db()?, game_id, settings, &srv_cfg()?.time_zone).await?;
    emit_game_changed(game_id, active)
}

#[server]
pub async fn set_active_game(game_id: Option<i64>) -> Result<(), ServerFnError> {
    require_admin().await?;
    let pool = db()?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let now = unix_now();

    // Validate destination exists BEFORE deactivating the current game (B2).
    if let Some(target_id) = game_id {
        let exists: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM game_sessions WHERE id = ?)")
                .bind(target_id)
                .fetch_one(&mut *tx)
                .await?;
        if !exists {
            return Err(ServerFnError::new("Target game not found"));
        }
    }

    // If a different game is currently active and Running, pause it atomically so it
    // doesn't keep accruing time / deadlines invisibly in the background (B2).
    let prev_active: Option<(i64, GameStatus)> =
        sqlx::query_as("SELECT id, status FROM game_sessions WHERE is_active = 1 LIMIT 1")
            .fetch_optional(&mut *tx)
            .await?;

    let mut auto_paused_id: Option<i64> = None;
    let mut paused_changes = crate::server::cards::Changes::default();
    if let Some((prev_id, prev_status)) = prev_active {
        if Some(prev_id) != game_id && prev_status == GameStatus::Running {
            sqlx::query("UPDATE game_sessions SET status = 'paused' WHERE id = ?")
                .bind(prev_id)
                .execute(&mut *tx)
                .await?;
            close_open_hold_tx(&mut tx, prev_id, now, HoldEndReason::Paused).await?;
            paused_changes = pause_game_effects_tx(&mut tx, prev_id, now).await?;
            auto_paused_id = Some(prev_id);
        }
    }

    sqlx::query("UPDATE game_sessions SET is_active = 0 WHERE is_active = 1 AND id IS NOT ?")
        .bind(game_id)
        .execute(&mut *tx)
        .await?;

    let mut activated_claim_code: Option<String> = None;
    if let Some(id) = game_id {
        activated_claim_code = sqlx::query_scalar(
            "UPDATE game_sessions
             SET is_active = 1
             WHERE id = ?
             RETURNING claim_code",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
    }

    tx.commit().await?;

    let switched = prev_active.map(|(id, _)| id) != game_id;
    if switched {
        // Clear cached box recent events so the new game's spectator view never inherits old events (S2).
        boxes()?.clear_recent_events();
        crate::api::comms()?.notify_changed();
    }
    if let Some(paused) = auto_paused_id {
        effects_mgr()?.notify();
        crate::server::cards::publish_game(&crate::api::app_state()?, paused, &paused_changes);
    }
    if let Some(code) = activated_claim_code {
        boxes()?.sync_claim_nfc_all(&code);
    }
    if switched {
        events()?.emit_all(ServerEvent::ActiveGameChanged {
            previous: prev_active.map(|(id, _)| id),
            current: game_id,
        });
    }
    Ok(())
}

/// What isn't ready for the game to start, each a sentence. A start with
/// problems still goes ahead: the Gamemaster decides.
#[server]
pub async fn admin_start_check(game_id: i64) -> Result<Vec<String>, ServerFnError> {
    require_admin().await?;
    let online = boxes()?.list_boxes().iter().any(|b| b.online);
    Ok(crate::server::start_check::problems(&db()?, game_id, online).await?)
}

/// Start a game (`Setup` -> `Running`), randomly assigning teams in `Auto` mode,
/// randomly picking the initial Hunted team, and opening the first `box_holds` span.
#[server]
pub async fn admin_start_game(game_id: i64) -> Result<GameSession, ServerFnError> {
    require_admin().await?;
    let mut tx = db()?.begin_with("BEGIN IMMEDIATE").await?;
    let game = game_on(&mut *tx, game_id)
        .await?
        .ok_or_else(|| ServerFnError::new("Game not found"))?;

    if !game.is_active {
        return Err(ServerFnError::new("Activate this game before starting it"));
    }
    if game.status != GameStatus::Setup {
        return Err(ServerFnError::new("Game has already started"));
    }

    let cfg = srv_cfg()?;

    let did_auto_assign = game.team_alloc_rule == TeamAllocRule::Auto;
    if did_auto_assign {
        auto_assign_teams_tx(&mut tx, &game).await?;
    }

    let initial_hunted = pick_random_team_tx(&mut tx, game.id).await?;
    let fresh_claim_code = generate_claim_code();
    // Freeze enabled packs, per-game curse channel overrides, templates, cards, and assets into SQLite.
    snapshot_game_packs_tx(&mut tx, game.id, &cfg.packs_dir)
        .await
        .map_err(ServerFnError::new)?;

    let started_rows = sqlx::query(
        "UPDATE game_sessions
         SET status = 'running', claim_code = ?
         WHERE id = ? AND is_active = 1 AND status = 'setup'",
    )
    .bind(&fresh_claim_code)
    .bind(game.id)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if started_rows == 0 {
        return Err(ServerFnError::new(
            "Game could not be started (must be active and in setup)",
        ));
    }

    let mut rng = <rand::rngs::StdRng as rand::SeedableRng>::from_os_rng();
    crate::server::cards::deal_tx(&mut tx, game.id, unix_now(), &mut rng).await?;

    // Pack loading and dealing must not count towards the first hold.
    let now = unix_now();
    open_hold_tx(
        &mut tx,
        game.id,
        initial_hunted,
        now,
        HoldStartReason::GameStart,
        HoldEndReason::AdminOverride,
    )
    .await?;

    if game.starting_cash > 0 {
        sqlx::query(
            "INSERT INTO team_ledger
                 (game_id, team_id, currency, delta, reason, source_type, created_at)
             SELECT ?, id, 'cash', ?, 'Starting cash', 'starting_cash', ?
             FROM teams
             WHERE game_id = ?",
        )
        .bind(game.id)
        .bind(game.starting_cash)
        .bind(now)
        .bind(game.id)
        .execute(&mut *tx)
        .await?;
    }

    let updated = sqlx::query_as::<_, GameSession>(
        "SELECT id, game_name, is_active, status, team_alloc_rule, max_teams_rule,
                hunted_team_id, tag_immunity_secs,
                starting_cash, challenge_hand_limit, curse_hand_limit,
                powerup_hand_limit, time_zone
         FROM game_sessions
         WHERE id = ?
         LIMIT 1",
    )
    .bind(game.id)
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;

    boxes()?.sync_claim_nfc_all(&fresh_claim_code);
    emit_game_changed(updated.id, updated.is_active)?;
    Ok(updated)
}

/// Pause a running game (`Running` -> `Paused`), close the active `box_holds` span,
/// and freeze all active `timed_effects`.
#[server]
pub async fn admin_pause_game(game_id: i64) -> Result<GameSession, ServerFnError> {
    require_admin().await?;
    let game = get_game(game_id)
        .await?
        .ok_or_else(|| ServerFnError::new("Game not found"))?;

    if game.status != GameStatus::Running {
        return Err(ServerFnError::new("Only a running game can be paused"));
    }

    let pool = db()?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let now = unix_now();

    let updated = sqlx::query_as::<_, GameSession>(
        "UPDATE game_sessions
         SET status = 'paused'
         WHERE id = ? AND status = 'running'
         RETURNING id, game_name, is_active, status, team_alloc_rule, max_teams_rule,
                   hunted_team_id, tag_immunity_secs,
                   starting_cash, challenge_hand_limit, curse_hand_limit,
                   powerup_hand_limit, time_zone",
    )
    .bind(game.id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ServerFnError::new("Only a running game can be paused"))?;

    close_open_hold_tx(&mut tx, game.id, now, HoldEndReason::Paused).await?;
    let changes = pause_game_effects_tx(&mut tx, game.id, now).await?;

    tx.commit().await?;

    effects_mgr()?.notify();
    crate::server::cards::publish_game(&crate::api::app_state()?, game.id, &changes);
    emit_game_changed(updated.id, updated.is_active)?;
    Ok(updated)
}

/// Resume a paused game (`Paused` -> `Running`), open a new `box_holds` span,
/// and resume all paused `timed_effects`.
#[server]
pub async fn admin_resume_game(game_id: i64) -> Result<GameSession, ServerFnError> {
    require_admin().await?;
    let game = get_game(game_id)
        .await?
        .ok_or_else(|| ServerFnError::new("Game not found"))?;

    if !game.is_active {
        return Err(ServerFnError::new("Activate this game before resuming it"));
    }
    if game.status != GameStatus::Paused {
        return Err(ServerFnError::new("Only a paused game can be resumed"));
    }

    let pool = db()?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let now = unix_now();

    let resumed = sqlx::query(
        "UPDATE game_sessions SET status = 'running' WHERE id = ? AND status = 'paused' AND is_active = 1",
    )
    .bind(game.id)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if resumed == 0 {
        return Err(ServerFnError::new(
            "Only an active paused game can be resumed",
        ));
    }

    let current_hunted: Option<i64> =
        sqlx::query_scalar("SELECT hunted_team_id FROM game_sessions WHERE id = ? LIMIT 1")
            .bind(game.id)
            .fetch_one(&mut *tx)
            .await?;

    let hunted_id = match current_hunted {
        Some(tid) => tid,
        None => pick_random_team_tx(&mut tx, game.id).await?,
    };

    // Detect if the GM transferred The Box to a different team while paused (B1):
    // if so, open an `admin_override` span so the new team receives fresh immunity & capture count.
    let last_span_team_id: Option<i64> = sqlx::query_scalar(
        "SELECT team_id FROM box_holds WHERE game_id = ? ORDER BY id DESC LIMIT 1",
    )
    .bind(game.id)
    .fetch_optional(&mut *tx)
    .await?;

    let start_reason = if last_span_team_id == Some(hunted_id) {
        HoldStartReason::Resume
    } else {
        HoldStartReason::AdminOverride
    };

    open_hold_tx(
        &mut tx,
        game.id,
        hunted_id,
        now,
        start_reason,
        HoldEndReason::AdminOverride,
    )
    .await?;
    crate::api::teams::ensure_holder_tx(&mut tx, game.id).await?;
    let changes = resume_game_effects_tx(&mut tx, game.id, now).await?;

    let updated = sqlx::query_as::<_, GameSession>(
        "SELECT id, game_name, is_active, status, team_alloc_rule, max_teams_rule,
                hunted_team_id, tag_immunity_secs,
                starting_cash, challenge_hand_limit, curse_hand_limit,
                powerup_hand_limit, time_zone
         FROM game_sessions
         WHERE id = ?
         LIMIT 1",
    )
    .bind(game.id)
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;

    effects_mgr()?.notify();
    crate::server::cards::publish_game(&crate::api::app_state()?, game.id, &changes);
    // Evidence waits while a game is paused.
    crate::api::app_state()?.decisions.notify();
    emit_game_changed(updated.id, updated.is_active)?;
    Ok(updated)
}

/// Complete a game (`Running` | `Paused` -> `Completed`), close any open `box_holds` span,
/// and cancel any remaining active `timed_effects`.
#[server]
pub async fn admin_complete_game(game_id: i64) -> Result<GameSession, ServerFnError> {
    require_admin().await?;
    let game = get_game(game_id)
        .await?
        .ok_or_else(|| ServerFnError::new("Game not found"))?;

    if !matches!(game.status, GameStatus::Running | GameStatus::Paused) {
        return Err(ServerFnError::new(
            "Only a running or paused game can be completed",
        ));
    }

    let pool = db()?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let now = unix_now();

    let updated = sqlx::query_as::<_, GameSession>(
        "UPDATE game_sessions
         SET status = 'completed'
         WHERE id = ? AND status IN ('running', 'paused')
         RETURNING id, game_name, is_active, status, team_alloc_rule, max_teams_rule,
                   hunted_team_id, tag_immunity_secs,
                   starting_cash, challenge_hand_limit, curse_hand_limit,
                   powerup_hand_limit, time_zone",
    )
    .bind(game.id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ServerFnError::new("Only a running or paused game can be completed"))?;

    close_open_hold_tx(&mut tx, game.id, now, HoldEndReason::Completed).await?;
    let changes = cancel_game_effects_tx(&mut tx, game.id, now).await?;
    sqlx::query(
        "UPDATE comms_queue SET status = 'failed', last_error = 'Game completed'
         WHERE game_id = ? AND purpose = 'verify' AND status IN ('pending', 'sending')",
    )
    .bind(game.id)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    crate::api::comms()?.notify_changed();

    effects_mgr()?.notify();
    crate::server::cards::publish_game(&crate::api::app_state()?, game.id, &changes);
    emit_game_changed(updated.id, updated.is_active)?;
    Ok(updated)
}

/// Gets the currently activated game
#[server]
pub async fn get_active_game() -> Result<Option<GameSession>, ServerFnError> {
    active_game_on(&db()?).await
}

#[cfg(feature = "ssr")]
pub(crate) async fn active_game_on<'e>(
    conn: impl sqlx::Executor<'e, Database = sqlx::Sqlite>,
) -> Result<Option<GameSession>, ServerFnError> {
    let active_game = sqlx::query_as::<_, GameSession>(
        "SELECT id, game_name, is_active, status, team_alloc_rule, max_teams_rule,
                hunted_team_id, tag_immunity_secs,
                starting_cash, challenge_hand_limit, curse_hand_limit,
                powerup_hand_limit, time_zone
         FROM game_sessions
         WHERE is_active = 1
         LIMIT 1",
    )
    .fetch_optional(conn)
    .await?;

    Ok(active_game)
}

#[server]
pub async fn get_active_game_id() -> Result<i64, ServerFnError> {
    Ok(get_active_game()
        .await?
        .ok_or_else(|| ServerFnError::new("ActiveGameRequired"))?
        .id)
}

#[server]
pub async fn get_session_state() -> Result<SessionState, ServerFnError> {
    let mut tx = db()?.begin().await?;
    let Some(game) = active_game_on(&mut *tx).await? else {
        return Ok(SessionState::NoActiveGame);
    };

    let player = active_player_on(&mut *tx).await?;
    tx.commit().await?;

    if game.status == GameStatus::Completed {
        return Ok(SessionState::GameCompleted { game, player });
    }

    let Some(player) = player else {
        return Ok(SessionState::LoggedOut { game });
    };

    if !player.number_confirmed {
        return Ok(SessionState::PhoneConfirm { game, player });
    }

    match game.status {
        GameStatus::Setup => Ok(SessionState::GameSetup { game, player }),
        GameStatus::Running | GameStatus::Paused => Ok(SessionState::GameRunning { game, player }),
        GameStatus::Completed => Ok(SessionState::GameCompleted {
            game,
            player: Some(player),
        }),
    }
}
