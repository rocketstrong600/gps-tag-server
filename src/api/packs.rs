use leptos::prelude::*;

use crate::{
    card_packs::{CardDef, ChannelScope, LoadedPack, PackManifest, PackSummary},
    models::{GamePackSetupState, GamePackSnapshot},
};

#[cfg(feature = "ssr")]
use crate::{
    api::{auth::require_admin, db, events, games::get_game, srv_cfg},
    card_packs::is_valid_pack_id,
    models::{GameStatus, ServerEvent},
    server::{pack_snapshot, packs},
};

#[server]
pub async fn admin_list_packs() -> Result<Vec<PackSummary>, ServerFnError> {
    require_admin().await?;
    let cfg = srv_cfg()?;
    Ok(packs::list_packs(&cfg.packs_dir))
}

#[server]
pub async fn admin_get_pack(pack_id: String) -> Result<LoadedPack, ServerFnError> {
    require_admin().await?;
    let cfg = srv_cfg()?;
    packs::load_pack(&cfg.packs_dir, &pack_id).map_err(ServerFnError::new)
}

#[server]
pub async fn admin_create_pack(
    pack_id: String,
    name: String,
    author: String,
    description: String,
) -> Result<LoadedPack, ServerFnError> {
    require_admin().await?;
    let cfg = srv_cfg()?;
    packs::create_pack(&cfg.packs_dir, pack_id.trim(), &name, &author, &description)
        .map_err(ServerFnError::new)
}

#[server]
pub async fn admin_duplicate_pack(
    src_pack_id: String,
    new_pack_id: String,
    new_name: String,
) -> Result<LoadedPack, ServerFnError> {
    require_admin().await?;
    let cfg = srv_cfg()?;
    packs::duplicate_pack(&cfg.packs_dir, &src_pack_id, new_pack_id.trim(), &new_name)
        .map_err(ServerFnError::new)
}

#[server]
pub async fn admin_delete_pack(pack_id: String) -> Result<(), ServerFnError> {
    require_admin().await?;
    let cfg = srv_cfg()?;
    packs::delete_pack(&cfg.packs_dir, &pack_id).map_err(ServerFnError::new)
}

#[server]
pub async fn admin_save_pack_manifest(manifest: PackManifest) -> Result<LoadedPack, ServerFnError> {
    require_admin().await?;
    let cfg = srv_cfg()?;
    packs::save_pack_manifest(&cfg.packs_dir, &manifest).map_err(ServerFnError::new)
}

#[server]
pub async fn admin_save_pack_cards(
    pack_id: String,
    cards: Vec<CardDef>,
) -> Result<LoadedPack, ServerFnError> {
    require_admin().await?;
    let cfg = srv_cfg()?;
    packs::save_pack_cards(&cfg.packs_dir, &pack_id, &cards).map_err(ServerFnError::new)
}

#[server]
pub async fn admin_delete_pack_asset(
    pack_id: String,
    rel_path: String,
) -> Result<LoadedPack, ServerFnError> {
    require_admin().await?;
    let cfg = srv_cfg()?;
    packs::delete_pack_asset(&cfg.packs_dir, &pack_id, &rel_path).map_err(ServerFnError::new)?;
    packs::load_pack(&cfg.packs_dir, &pack_id).map_err(ServerFnError::new)
}

/// Fetch available disk packs, enabled toggles, and merged Curse Channel configs for a game in Setup.
#[server]
pub async fn admin_get_game_packs_setup(
    game_id: i64,
) -> Result<GamePackSetupState, ServerFnError> {
    require_admin().await?;
    let game = get_game(game_id)
        .await?
        .ok_or_else(|| ServerFnError::new("Game not found"))?;
    let cfg = srv_cfg()?;
    let pool = db()?;

    let available_packs = packs::list_packs(&cfg.packs_dir);
    let enabled_pack_ids: Vec<String> = sqlx::query_scalar(
        "SELECT pack_id FROM game_enabled_packs WHERE game_id = ? ORDER BY pack_id ASC",
    )
    .bind(game_id)
    .fetch_all(&pool)
    .await?;

    let channels =
        pack_snapshot::build_setup_channels(&pool, game_id, &cfg.packs_dir, &enabled_pack_ids)
            .await?;

    Ok(GamePackSetupState {
        game_id: game.id,
        status: game.status,
        available_packs,
        enabled_pack_ids,
        channels,
    })
}

/// Enable or disable a card pack for a game still in `Setup`.
#[server]
pub async fn admin_toggle_game_pack(
    game_id: i64,
    pack_id: String,
    enabled: bool,
) -> Result<(), ServerFnError> {
    require_admin().await?;
    if !is_valid_pack_id(&pack_id) {
        return Err(ServerFnError::new("Invalid pack id"));
    }
    let game = get_game(game_id)
        .await?
        .ok_or_else(|| ServerFnError::new("Game not found"))?;
    if game.status != GameStatus::Setup {
        return Err(ServerFnError::new(
            "Enabled packs are frozen once a game has started",
        ));
    }

    let cfg = srv_cfg()?;
    if enabled {
        // Verify pack exists before enabling
        packs::load_pack(&cfg.packs_dir, &pack_id).map_err(ServerFnError::new)?;
    }

    let pool = db()?;
    if enabled {
        sqlx::query("INSERT OR IGNORE INTO game_enabled_packs (game_id, pack_id) VALUES (?, ?)")
            .bind(game_id)
            .bind(&pack_id)
            .execute(&pool)
            .await?;
    } else {
        sqlx::query("DELETE FROM game_enabled_packs WHERE game_id = ? AND pack_id = ?")
            .bind(game_id)
            .bind(&pack_id)
            .execute(&pool)
            .await?;
    }

    events()?.emit_admins(ServerEvent::GameChanged {
        game_id: Some(game_id),
    });
    Ok(())
}

/// Override a Curse Channel's rules or merge it into another channel (`merge_into`) for a game in `Setup`.
#[server]
pub async fn admin_save_game_channel_override(
    game_id: i64,
    channel_key: String,
    applies_to: ChannelScope,
    max_active: u8,
    cooldown_secs: u32,
    merge_into: Option<String>,
) -> Result<(), ServerFnError> {
    require_admin().await?;
    if !is_valid_pack_id(&channel_key) {
        return Err(ServerFnError::new("Invalid channel key"));
    }
    let clean_merge = merge_into
        .map(|m| m.trim().to_string())
        .filter(|m| !m.is_empty());
    if let Some(target) = &clean_merge {
        if !is_valid_pack_id(target) {
            return Err(ServerFnError::new("Invalid merge target channel key"));
        }
        if target == &channel_key {
            return Err(ServerFnError::new("A channel cannot merge into itself"));
        }
    } else if max_active == 0 && applies_to != ChannelScope::None {
        return Err(ServerFnError::new(
            "max_active must be at least 1 (or set applies_to to 'Off')",
        ));
    }

    let game = get_game(game_id)
        .await?
        .ok_or_else(|| ServerFnError::new("Game not found"))?;
    if game.status != GameStatus::Setup {
        return Err(ServerFnError::new(
            "Channel rules are frozen once a game has started",
        ));
    }

    let pool = db()?;
    // Reject merge cycles immediately when saving.
    if let Some(target) = &clean_merge {
        let existing: Vec<(String, String)> = sqlx::query_as(
            "SELECT channel_key, merge_into
             FROM game_channel_overrides
             WHERE game_id = ? AND merge_into IS NOT NULL",
        )
        .bind(game_id)
        .fetch_all(&pool)
        .await?;
        let mut merge_map: std::collections::BTreeMap<String, String> =
            existing.into_iter().collect();
        merge_map.insert(channel_key.clone(), target.clone());
        pack_snapshot::resolve_merge_target(&channel_key, &merge_map)
            .map_err(ServerFnError::new)?;
    }

    sqlx::query(
        "INSERT INTO game_channel_overrides
             (game_id, channel_key, applies_to, max_active, cooldown_secs, merge_into)
         VALUES (?, ?, ?, ?, ?, ?)
         ON CONFLICT(game_id, channel_key) DO UPDATE SET
             applies_to = excluded.applies_to,
             max_active = excluded.max_active,
             cooldown_secs = excluded.cooldown_secs,
             merge_into = excluded.merge_into",
    )
    .bind(game_id)
    .bind(&channel_key)
    .bind(pack_snapshot::scope_to_db(applies_to))
    .bind(max_active as i64)
    .bind(cooldown_secs as i64)
    .bind(&clean_merge)
    .execute(&pool)
    .await?;

    events()?.emit_admins(ServerEvent::GameChanged {
        game_id: Some(game_id),
    });
    Ok(())
}

/// Remove a per-game Curse Channel override so it reverts to the pack default.
#[server]
pub async fn admin_reset_game_channel_override(
    game_id: i64,
    channel_key: String,
) -> Result<(), ServerFnError> {
    require_admin().await?;
    let game = get_game(game_id)
        .await?
        .ok_or_else(|| ServerFnError::new("Game not found"))?;
    if game.status != GameStatus::Setup {
        return Err(ServerFnError::new(
            "Channel rules are frozen once a game has started",
        ));
    }

    let pool = db()?;
    sqlx::query("DELETE FROM game_channel_overrides WHERE game_id = ? AND channel_key = ?")
        .bind(game_id)
        .bind(&channel_key)
        .execute(&pool)
        .await?;

    events()?.emit_admins(ServerEvent::GameChanged {
        game_id: Some(game_id),
    });
    Ok(())
}

/// Read the frozen SQLite snapshot (channels, templates, cards) for a started/completed game.
#[server]
pub async fn admin_get_game_pack_snapshot(
    game_id: i64,
) -> Result<GamePackSnapshot, ServerFnError> {
    require_admin().await?;
    let pool = db()?;
    pack_snapshot::load_game_pack_snapshot(&pool, game_id)
        .await
        .map_err(ServerFnError::new)
}
