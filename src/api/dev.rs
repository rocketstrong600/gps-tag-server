use leptos::prelude::*;

use crate::models::DevDiagnosticsSnapshot;

#[cfg(feature = "ssr")]
use crate::{
    api::{auth::require_admin, events, srv_cfg},
    models::{DevCheckStatus, DevInvariantCheck, FlowEvent},
    server::{audio, box_ota, packs, state::AppState, unix_now},
};

/// Returns `true` ONLY when the server is running with `dev_mode = true` in `Config.toml`.
/// Used by UI components to completely hide dev diagnostics in production.
#[server]
pub async fn get_dev_mode() -> Result<bool, ServerFnError> {
    Ok(srv_cfg()?.dev_mode)
}

/// Emit a development-only `DevPing` SSE event to `EventAudience::Admins` so the browser
/// can measure live end-to-end HTTP -> EventBus -> SSE delivery latency.
#[server]
pub async fn admin_dev_sse_ping(seq: u64, client_sent_ms: i64) -> Result<(), ServerFnError> {
    require_admin().await?;
    let cfg = srv_cfg()?;
    if !cfg.dev_mode {
        return Err(ServerFnError::new(
            "Dev diagnostics are disabled when dev_mode = false",
        ));
    }
    events()?.emit_admins(FlowEvent::DevPing {
        seq,
        sent_at_ms: client_sent_ms,
    });
    Ok(())
}

/// Run live subsystem & database invariant checks and return SSE/pool telemetry.
/// Returns `Ok(None)` when `dev_mode = false`.
#[server]
pub async fn admin_get_dev_diagnostics() -> Result<Option<DevDiagnosticsSnapshot>, ServerFnError> {
    // An SSR render can release its owner while the diagnostics queries are in flight.
    // Resolve the request's services once, before crossing any await points.
    let state = use_context::<AppState>()
        .ok_or_else(|| ServerFnError::new("AppState missing from context"))?;
    require_admin().await?;
    let cfg = state.server_config;
    if !cfg.dev_mode {
        return Ok(None);
    }

    let pool = state.flow.pool;
    let now = unix_now();
    let (sse_subscribers, sse_emitted_total, sse_lagged_total, recent_bus_events) =
        state.flow.events.dev_stats();
    let db_pool_size = pool.size();
    let db_pool_idle = pool.num_idle();

    let mut checks: Vec<DevInvariantCheck> = Vec::new();

    // 1. SQLite WAL & Foreign Keys
    let journal_mode: String = sqlx::query_scalar("PRAGMA journal_mode")
        .fetch_one(&pool)
        .await
        .unwrap_or_else(|_| "unknown".to_string());
    let fk_enabled: i64 = sqlx::query_scalar("PRAGMA foreign_keys")
        .fetch_one(&pool)
        .await
        .unwrap_or(0);
    let sqlite_ok = journal_mode.eq_ignore_ascii_case("wal") && fk_enabled == 1;
    checks.push(DevInvariantCheck {
        name: "SQLite WAL & Foreign Keys".to_string(),
        status: if sqlite_ok {
            DevCheckStatus::Pass
        } else {
            DevCheckStatus::Fail
        },
        detail: format!(
            "journal_mode={journal_mode}, foreign_keys={fk_enabled}, pool={db_pool_size} ({db_pool_idle} idle)"
        ),
    });

    // 2. Single Active Game Invariant
    let active_games: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM game_sessions WHERE is_active = 1")
            .fetch_one(&pool)
            .await
            .unwrap_or(-1);
    checks.push(DevInvariantCheck {
        name: "Single Active Game".to_string(),
        status: if (0..=1).contains(&active_games) {
            DevCheckStatus::Pass
        } else {
            DevCheckStatus::Fail
        },
        detail: format!("{active_games} active game(s)"),
    });

    // 3. Box Holds Span Integrity
    // Every `running` game must have exactly 1 open hold span; non-running games must have 0.
    let running_missing_hold: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM game_sessions g
         WHERE g.status = 'running'
           AND (SELECT COUNT(*) FROM box_holds h WHERE h.game_id = g.id AND h.ended_at IS NULL) != 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap_or(-1);
    let non_running_open_hold: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM box_holds h
         JOIN game_sessions g ON g.id = h.game_id
         WHERE h.ended_at IS NULL AND g.status != 'running'",
    )
    .fetch_one(&pool)
    .await
    .unwrap_or(-1);
    let holds_ok = running_missing_hold == 0 && non_running_open_hold == 0;
    checks.push(DevInvariantCheck {
        name: "Box Holds Span Integrity".to_string(),
        status: if holds_ok {
            DevCheckStatus::Pass
        } else {
            DevCheckStatus::Fail
        },
        detail: if holds_ok {
            "All running games have 1 open span; non-running games have 0".to_string()
        } else {
            format!(
                "{running_missing_hold} running game(s) without open span, {non_running_open_hold} stray open span(s)"
            )
        },
    });

    // 4. Timed Effects Scheduler Health
    // Catch EffectsManager stalls (>5s overdue active effects) or pause leaks (`started_at IS NOT NULL` in paused games).
    let overdue_effects: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM timed_effects
         WHERE status = 'active' AND started_at IS NOT NULL AND (started_at + remaining_secs) < ? - 5",
    )
    .bind(now)
    .fetch_one(&pool)
    .await
    .unwrap_or(-1);
    let unpaused_in_paused_game: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM timed_effects e
         JOIN game_sessions g ON g.id = e.game_id
         WHERE e.status = 'active' AND e.started_at IS NOT NULL AND g.status = 'paused'",
    )
    .fetch_one(&pool)
    .await
    .unwrap_or(-1);
    let active_effects: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM timed_effects WHERE status = 'active'")
            .fetch_one(&pool)
            .await
            .unwrap_or(0);
    let eff_ok = overdue_effects == 0 && unpaused_in_paused_game == 0;
    checks.push(DevInvariantCheck {
        name: "Timed Effects Scheduler".to_string(),
        status: if eff_ok {
            DevCheckStatus::Pass
        } else {
            DevCheckStatus::Fail
        },
        detail: if eff_ok {
            format!("{active_effects} active effect(s), 0 overdue, 0 pause leaks")
        } else {
            format!("{overdue_effects} overdue (>5s), {unpaused_in_paused_game} ticking in paused game")
        },
    });

    // 5. Comms Queue Health
    let comms_pending: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM comms_queue WHERE status IN ('pending', 'sending')",
    )
    .fetch_one(&pool)
    .await
    .unwrap_or(0);
    let comms_failed: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM comms_queue WHERE status = 'failed'")
            .fetch_one(&pool)
            .await
            .unwrap_or(0);
    checks.push(DevInvariantCheck {
        name: "Comms Queue (SMS / calls)".to_string(),
        status: if comms_failed > 0 {
            DevCheckStatus::Warn
        } else {
            DevCheckStatus::Pass
        },
        detail: format!("{comms_pending} queued/sending, {comms_failed} failed"),
    });

    // 6. Hardware Box, WASM OTA & Audio Packs
    let box_snaps = state.boxes.list_boxes();
    let online_boxes = box_snaps.iter().filter(|b| b.online).count();
    let wasm_ok = box_ota::load_box_wasm(&cfg.box_wasm_path).await.is_ok();
    let clip_count = audio::list_clips(&cfg.audio_dir).await.len();
    checks.push(DevInvariantCheck {
        name: "Hardware Boxes, WASM & Audio".to_string(),
        status: if wasm_ok && clip_count > 0 {
            DevCheckStatus::Pass
        } else {
            DevCheckStatus::Warn
        },
        detail: format!(
            "{online_boxes}/{} box(es) online · box_logic.wasm {} · {clip_count} WAV clip(s)",
            box_snaps.len(),
            if wasm_ok { "ready" } else { "missing" }
        ),
    });

    // 7. Card Packs Integrity
    let pack_list = packs::list_packs(&cfg.packs_dir);
    let total_pack_errors: usize = pack_list.iter().map(|p| p.error_count).sum();
    let total_pack_warnings: usize = pack_list.iter().map(|p| p.warning_count).sum();
    let total_cards: usize = pack_list.iter().map(|p| p.card_count).sum();
    checks.push(DevInvariantCheck {
        name: "Card Packs Integrity".to_string(),
        status: if total_pack_errors > 0 {
            DevCheckStatus::Fail
        } else if total_pack_warnings > 0 {
            DevCheckStatus::Warn
        } else {
            DevCheckStatus::Pass
        },
        detail: format!(
            "{} pack(s), {total_cards} cards, {total_pack_errors} errors, {total_pack_warnings} warnings",
            pack_list.len()
        ),
    });

    // 8. Public Base URL Reachability (NFC Claim Links for Phones)
    let pub_lower = cfg.public_base_url.to_ascii_lowercase();
    let pub_looks_local = pub_lower.contains("localhost")
        || pub_lower.contains("127.0.0.1")
        || pub_lower.contains("10.42.0.1")
        || pub_lower.contains("[::1]");
    checks.push(DevInvariantCheck {
        name: "Public NFC URL Reachability".to_string(),
        status: if pub_looks_local {
            DevCheckStatus::Warn
        } else {
            DevCheckStatus::Pass
        },
        detail: if pub_looks_local {
            format!(
                "public_base_url='{}' is local/USB-debug only — phones on LAN cannot open NFC claim links (box_base_url='{}')",
                cfg.public_base_url,
                cfg.effective_box_base_url()
            )
        } else {
            format!(
                "public_base_url='{}' · box_base_url='{}'",
                cfg.public_base_url,
                cfg.effective_box_base_url()
            )
        },
    });

    Ok(Some(DevDiagnosticsSnapshot {
        server_now: now,
        sse_subscribers,
        sse_emitted_total,
        sse_lagged_total,
        db_pool_size,
        db_pool_idle,
        checks,
        recent_bus_events,
    }))
}
