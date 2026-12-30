//! Which packs a game plays with: chosen and adjusted before it starts, then
//! frozen into its own copy.
use leptos::prelude::*;

use crate::{
    model::{GamePackSetupState, GamePackSnapshot, PackRefresh},
    schema::ChannelScope,
};

#[cfg(feature = "ssr")]
use crate::{
    events::CardEvent,
    model::StandingCardSetup,
    schema::{is_valid_pack_id, Choice},
    server::{bump, cards, snapshot},
    storage,
};
#[cfg(feature = "ssr")]
use flow::{api::auth::require_admin, model::GameStatus, server::games::game_on};

/// Fetch available disk packs, enabled toggles, and merged channels for a game in Setup.
#[server]
pub async fn admin_get_game_packs_setup(game_id: i64) -> Result<GamePackSetupState, ServerFnError> {
    require_admin().await?;
    let cards = cards()?;
    let pool = cards.flow.pool;
    let game = game_on(&pool, game_id)
        .await?
        .ok_or_else(|| ServerFnError::new("Game not found"))?;

    let available_packs = storage::list_packs(&cards.packs_dir);
    let enabled_pack_ids: Vec<String> = sqlx::query_scalar(
        "SELECT pack_id FROM game_enabled_packs WHERE game_id = ? ORDER BY pack_id ASC",
    )
    .bind(game_id)
    .fetch_all(&pool)
    .await?;

    let channels =
        snapshot::build_setup_channels(&pool, game_id, &cards.packs_dir, &enabled_pack_ids)
            .await?;

    let excluded: Vec<(String, String)> =
        sqlx::query_as("SELECT pack_id, card_key FROM game_excluded_cards WHERE game_id = ?")
            .bind(game_id)
            .fetch_all(&pool)
            .await?;
    let mut standing_cards = Vec::new();
    for pack_id in &enabled_pack_ids {
        let Ok(pack) = storage::load_pack(&cards.packs_dir, pack_id) else {
            continue;
        };
        for card in pack.cards.into_iter().filter(|c| c.standing) {
            standing_cards.push(StandingCardSetup {
                included: !excluded.iter().any(|(p, c)| p == pack_id && *c == card.id),
                pack_id: pack_id.clone(),
                card_id: card.id,
                title: card.title,
                body: card.body,
            });
        }
    }

    Ok(GamePackSetupState {
        game_id: game.id,
        status: game.status,
        available_packs,
        enabled_pack_ids,
        channels,
        standing_cards,
    })
}

/// Put a standing card of an enabled pack in a game still in `Setup`, or
/// leave it out.
#[server]
pub async fn admin_set_game_card_included(
    game_id: i64,
    pack_id: String,
    card_id: String,
    included: bool,
) -> Result<(), ServerFnError> {
    require_admin().await?;
    if !is_valid_pack_id(&pack_id) || !is_valid_pack_id(&card_id) {
        return Err(ServerFnError::new("Invalid card"));
    }
    let flow = cards()?.flow;
    let mut tx = begin_setup_edit(&flow.pool, game_id).await?;
    if included {
        sqlx::query("DELETE FROM game_excluded_cards WHERE game_id = ? AND pack_id = ? AND card_key = ?")
            .bind(game_id)
            .bind(&pack_id)
            .bind(&card_id)
            .execute(&mut *tx)
            .await?;
    } else {
        sqlx::query("INSERT OR IGNORE INTO game_excluded_cards (game_id, pack_id, card_key) VALUES (?, ?, ?)")
            .bind(game_id)
            .bind(&pack_id)
            .bind(&card_id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    flow.events.emit_admins(CardEvent::PacksChanged { game_id });
    Ok(())
}

/// Serialize setup changes with game start so edits cannot land after the snapshot.
#[cfg(feature = "ssr")]
async fn begin_setup_edit(
    pool: &sqlx::SqlitePool,
    game_id: i64,
) -> Result<sqlx::Transaction<'static, sqlx::Sqlite>, ServerFnError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let status: GameStatus = sqlx::query_scalar("SELECT status FROM game_sessions WHERE id = ?")
        .bind(game_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| ServerFnError::new("Game not found"))?;
    if status != GameStatus::Setup {
        return Err(ServerFnError::new(
            "Packs and channel rules are frozen once a game has started",
        ));
    }
    Ok(tx)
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
    let cards = cards()?;
    if enabled {
        // Verify pack exists before enabling
        storage::load_pack(&cards.packs_dir, &pack_id).map_err(ServerFnError::new)?;
    }

    let flow = cards.flow;
    let mut tx = begin_setup_edit(&flow.pool, game_id).await?;
    if enabled {
        sqlx::query("INSERT OR IGNORE INTO game_enabled_packs (game_id, pack_id) VALUES (?, ?)")
            .bind(game_id)
            .bind(&pack_id)
            .execute(&mut *tx)
            .await?;
    } else {
        sqlx::query("DELETE FROM game_enabled_packs WHERE game_id = ? AND pack_id = ?")
            .bind(game_id)
            .bind(&pack_id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;

    flow.events.emit_admins(CardEvent::PacksChanged { game_id });
    Ok(())
}

/// Override a channel's rules or merge it into another channel (`merge_into`) for a game in `Setup`.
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

    let flow = cards()?.flow;
    let mut tx = begin_setup_edit(&flow.pool, game_id).await?;
    // Reject merge cycles immediately when saving.
    if let Some(target) = &clean_merge {
        let existing: Vec<(String, String)> = sqlx::query_as(
            "SELECT channel_key, merge_into
             FROM game_channel_overrides
             WHERE game_id = ? AND merge_into IS NOT NULL",
        )
        .bind(game_id)
        .fetch_all(&mut *tx)
        .await?;
        let mut merge_map: std::collections::BTreeMap<String, String> =
            existing.into_iter().collect();
        merge_map.insert(channel_key.clone(), target.clone());
        snapshot::resolve_merge_target(&channel_key, &merge_map)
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
    .bind(applies_to.id())
    .bind(max_active as i64)
    .bind(cooldown_secs as i64)
    .bind(&clean_merge)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    flow.events.emit_admins(CardEvent::PacksChanged { game_id });
    Ok(())
}

/// Remove a per-game channel override so it reverts to the pack default.
#[server]
pub async fn admin_reset_game_channel_override(
    game_id: i64,
    channel_key: String,
) -> Result<(), ServerFnError> {
    require_admin().await?;
    let flow = cards()?.flow;
    let mut tx = begin_setup_edit(&flow.pool, game_id).await?;
    sqlx::query("DELETE FROM game_channel_overrides WHERE game_id = ? AND channel_key = ?")
        .bind(game_id)
        .bind(&channel_key)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;

    flow.events.emit_admins(CardEvent::PacksChanged { game_id });
    Ok(())
}

/// Read the frozen SQLite snapshot (channels, templates, cards) for a started/completed game.
#[server]
pub async fn admin_get_game_pack_snapshot(game_id: i64) -> Result<GamePackSnapshot, ServerFnError> {
    require_admin().await?;
    snapshot::load_game_pack_snapshot(&cards()?.flow.pool, game_id)
        .await
        .map_err(ServerFnError::new)
}

/// Bring a running game's cards up to date with the packs on disk, so edits
/// made in Card Studio reach the game in progress.
#[server]
pub async fn admin_refresh_game_packs(game_id: i64) -> Result<PackRefresh, ServerFnError> {
    require_admin().await?;
    let cards = cards()?;
    let mut tx = cards.flow.pool.begin_with("BEGIN IMMEDIATE").await?;
    let game = game_on(&mut *tx, game_id)
        .await?
        .ok_or_else(|| ServerFnError::new("Game not found"))?;
    match game.status {
        GameStatus::Running | GameStatus::Paused => {}
        GameStatus::Setup => {
            return Err(ServerFnError::new("Packs are read when the game starts"))
        }
        GameStatus::Completed => return Err(ServerFnError::new("The game has finished")),
    }
    let refresh = snapshot::refresh_game_packs_tx(&mut tx, game_id, &cards.packs_dir)
        .await
        .map_err(ServerFnError::new)?;
    sqlx::query("UPDATE game_sessions SET shop_revision = shop_revision + 1 WHERE id = ?")
        .bind(game_id)
        .execute(&mut *tx)
        .await?;
    bump(&mut tx, game_id).await?;
    tx.commit().await?;

    // Players refetch the catalog on PacksChanged and their tables on DecksChanged.
    let events = &cards.flow.events;
    events.emit_game(game_id, CardEvent::PacksChanged { game_id });
    events.emit_game(game_id, CardEvent::DecksChanged { game_id });
    Ok(refresh)
}
