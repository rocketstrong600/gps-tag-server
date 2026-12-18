//! Start-of-game Card Pack snapshotting and immutable snapshot asset serving.
//!
//! When `admin_start_game` transitions `Setup -> Running`, all enabled packs
//! and any per-game Curse Channel overrides are validated and frozen into SQLite
//! (`game_curse_channels`, `game_card_templates`, `game_cards`, `game_pack_assets`).
//! Editing or deleting a pack on disk afterwards never affects an active or completed game.

use std::collections::{BTreeMap, BTreeSet};

use axum::{
    extract::{Path as AxumPath, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
};
use sqlx::{Sqlite, SqlitePool, Transaction};

use crate::{
    card_packs::{
        default_curse_channels, CardDef, CardKind, CardTemplateDef, ChannelScope, CurseChannelDef,
        LoadedPack, PackFontDef,
    },
    models::{GameChannelConfig, GamePackSnapshot, SnapshottedCardItem},
    server::{box_ota::hex_sha256, packs, state::AppState},
};

pub fn scope_to_db(scope: ChannelScope) -> &'static str {
    match scope {
        ChannelScope::Hunted => "hunted",
        ChannelScope::All => "all",
        ChannelScope::None => "none",
    }
}

pub fn scope_from_db(raw: &str) -> ChannelScope {
    match raw {
        "all" => ChannelScope::All,
        "none" => ChannelScope::None,
        _ => ChannelScope::Hunted,
    }
}

fn kind_to_db(kind: CardKind) -> &'static str {
    match kind {
        CardKind::Challenge => "challenge",
        CardKind::Curse => "curse",
        CardKind::Powerup => "powerup",
    }
}

/// Enable every valid pack with `enabled_by_default = true` when a new game is created.
pub async fn seed_default_enabled_packs_tx(
    tx: &mut Transaction<'_, Sqlite>,
    game_id: i64,
    packs_dir: &str,
) -> Result<(), sqlx::Error> {
    for summary in packs::list_packs(packs_dir) {
        if summary.enabled_by_default && summary.error_count == 0 {
            sqlx::query(
                "INSERT OR IGNORE INTO game_enabled_packs (game_id, pack_id) VALUES (?, ?)",
            )
            .bind(game_id)
            .bind(&summary.id)
            .execute(&mut **tx)
            .await?;
        }
    }
    Ok(())
}

/// Follow `merge_into` links until a canonical (non-merged) channel key is reached,
/// rejecting cycles (e.g. `a -> b -> a`).
pub fn resolve_merge_target(
    key: &str,
    merge_map: &BTreeMap<String, String>,
) -> Result<String, String> {
    let mut current = key;
    let mut visited = BTreeSet::new();
    visited.insert(current);
    while let Some(next) = merge_map.get(current) {
        if !visited.insert(next.as_str()) {
            return Err(format!(
                "Curse channel merge cycle detected involving '{key}' and '{next}'"
            ));
        }
        current = next.as_str();
    }
    Ok(current.to_string())
}

/// Compute the merged Curse Channels for a game in `Setup`, combining built-in defaults,
/// all enabled packs' `[channels.*]` definitions, and any `game_channel_overrides`.
pub async fn build_setup_channels(
    pool: &SqlitePool,
    game_id: i64,
    packs_dir: &str,
    enabled_pack_ids: &[String],
) -> Result<Vec<GameChannelConfig>, sqlx::Error> {
    let mut merged = default_curse_channels();
    let mut sources: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

    for pack_id in enabled_pack_ids {
        if let Ok(loaded) = packs::load_pack(packs_dir, pack_id) {
            for (key, def) in loaded.manifest.channels {
                merged.insert(key.clone(), def);
                sources.entry(key).or_default().insert(pack_id.clone());
            }
            for card in &loaded.cards {
                if let Some(ck) = &card.channel {
                    sources
                        .entry(ck.clone())
                        .or_default()
                        .insert(pack_id.clone());
                }
            }
        }
    }

    let overrides: Vec<(String, String, i64, i64, Option<String>)> = sqlx::query_as(
        "SELECT channel_key, applies_to, max_active, cooldown_secs, merge_into
         FROM game_channel_overrides
         WHERE game_id = ?",
    )
    .bind(game_id)
    .fetch_all(pool)
    .await?;

    let mut override_map: BTreeMap<String, (ChannelScope, u8, u32, Option<String>)> =
        BTreeMap::new();
    for (key, applies_to, max_active, cooldown_secs, merge_into) in overrides {
        override_map.insert(
            key,
            (
                scope_from_db(&applies_to),
                max_active.clamp(0, u8::MAX as i64) as u8,
                cooldown_secs.max(0) as u32,
                merge_into,
            ),
        );
    }

    let mut out = Vec::with_capacity(merged.len());
    for (key, def) in merged {
        let (applies_to, max_active, cooldown_secs, merge_into, is_overridden) =
            if let Some((scope, max_a, cd, m_into)) = override_map.get(&key) {
                (*scope, *max_a, *cd, m_into.clone(), true)
            } else {
                (
                    def.applies_to,
                    def.max_active,
                    def.cooldown_secs,
                    None,
                    false,
                )
            };
        let source_packs = sources
            .remove(&key)
            .map(|s| s.into_iter().collect())
            .unwrap_or_default();
        out.push(GameChannelConfig {
            channel_key: key,
            name: def.name,
            description: def.description,
            icon: def.icon,
            color: def.color,
            applies_to,
            max_active,
            cooldown_secs,
            clears_on_handoff: def.clears_on_handoff,
            merge_into,
            source_packs,
            is_overridden,
        });
    }
    Ok(out)
}

/// Load & validate all enabled packs for `game_id` and freeze channels, templates,
/// fonts, cards, and referenced image/font assets into SQLite inside the start-game tx.
pub async fn snapshot_game_packs_tx(
    tx: &mut Transaction<'_, Sqlite>,
    game_id: i64,
    packs_dir: &str,
) -> Result<(), String> {
    let enabled_pack_ids: Vec<String> = sqlx::query_scalar(
        "SELECT pack_id FROM game_enabled_packs WHERE game_id = ? ORDER BY pack_id ASC",
    )
    .bind(game_id)
    .fetch_all(&mut **tx)
    .await
    .map_err(|e| format!("Failed to read enabled packs: {e}"))?;

    let mut loaded_packs: Vec<LoadedPack> = Vec::with_capacity(enabled_pack_ids.len());
    for pack_id in &enabled_pack_ids {
        let pack = packs::load_pack(packs_dir, pack_id)
            .map_err(|e| format!("Enabled pack '{pack_id}' could not be loaded: {e}"))?;
        if !pack.validation.is_valid() {
            return Err(format!(
                "Enabled pack '{}' has validation errors:\n- {}",
                pack.manifest.pack.name,
                pack.validation.errors.join("\n- ")
            ));
        }
        loaded_packs.push(pack);
    }

    // 1. Merge Curse Channels (defaults -> enabled packs -> per-game GM overrides)
    let mut merged_channels = default_curse_channels();
    for pack in &loaded_packs {
        for (key, def) in &pack.manifest.channels {
            merged_channels.insert(key.clone(), def.clone());
        }
    }

    let overrides: Vec<(String, String, i64, i64, Option<String>)> = sqlx::query_as(
        "SELECT channel_key, applies_to, max_active, cooldown_secs, merge_into
         FROM game_channel_overrides
         WHERE game_id = ?",
    )
    .bind(game_id)
    .fetch_all(&mut **tx)
    .await
    .map_err(|e| format!("Failed to read channel overrides: {e}"))?;

    let mut merge_map: BTreeMap<String, String> = BTreeMap::new();
    for (key, applies_to, max_active, cooldown_secs, merge_into) in overrides {
        // Ignore dormant overrides whose source channel isn't present in any currently enabled pack (B8).
        if !merged_channels.contains_key(&key) {
            continue;
        }
        if let Some(target) = merge_into {
            if !merged_channels.contains_key(&target) {
                return Err(format!(
                    "Channel '{key}' cannot merge into unknown channel '{target}' (re-enable its pack or reset the override)"
                ));
            }
            merge_map.insert(key, target);
        } else if let Some(ch) = merged_channels.get_mut(&key) {
            ch.applies_to = scope_from_db(&applies_to);
            ch.max_active = max_active.clamp(0, u8::MAX as i64) as u8;
            ch.cooldown_secs = cooldown_secs.max(0) as u32;
        }
    }

    // Validate all merge chains are acyclic before inserting canonical channels.
    for key in merge_map.keys() {
        resolve_merge_target(key, &merge_map)?;
    }

    for (key, ch) in &merged_channels {
        if merge_map.contains_key(key) {
            continue; // Merged into its canonical target channel
        }
        sqlx::query(
            "INSERT INTO game_curse_channels
                 (game_id, channel_key, name, description, icon, color, applies_to, max_active,
                  cooldown_secs, clears_on_handoff)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(game_id)
        .bind(key)
        .bind(&ch.name)
        .bind(&ch.description)
        .bind(&ch.icon)
        .bind(&ch.color)
        .bind(scope_to_db(ch.applies_to))
        .bind(ch.max_active as i64)
        .bind(ch.cooldown_secs as i64)
        .bind(ch.clears_on_handoff)
        .execute(&mut **tx)
        .await
        .map_err(|e| format!("Failed to snapshot curse channel '{key}': {e}"))?;
    }

    // 2. Snapshot templates, fonts, cards, and all referenced asset blobs per pack
    for pack in &loaded_packs {
        let pack_id = &pack.manifest.pack.id;
        let fonts_json = serde_json::to_string(&pack.manifest.fonts)
            .map_err(|e| format!("Serialize fonts failed: {e}"))?;

        let mut referenced_assets: BTreeSet<String> = BTreeSet::new();
        for font in pack.manifest.fonts.values() {
            referenced_assets.insert(font.file.clone());
        }

        for (tpl_key, tpl) in &pack.manifest.templates {
            referenced_assets.insert(tpl.front_image.clone());
            referenced_assets.insert(tpl.back_image.clone());
            let layout_json = serde_json::to_string(tpl)
                .map_err(|e| format!("Serialize template '{tpl_key}' failed: {e}"))?;
            sqlx::query(
                "INSERT INTO game_card_templates
                     (game_id, pack_id, template_key, layout_json, fonts_json)
                 VALUES (?, ?, ?, ?, ?)",
            )
            .bind(game_id)
            .bind(pack_id)
            .bind(tpl_key)
            .bind(layout_json)
            .bind(&fonts_json)
            .execute(&mut **tx)
            .await
            .map_err(|e| format!("Snapshot template '{pack_id}/{tpl_key}' failed: {e}"))?;
        }

        for card in &pack.cards {
            let mut card = card.clone();
            if let Some(ck) = card.channel.as_deref() {
                let resolved = resolve_merge_target(ck, &merge_map)?;
                card.channel = Some(resolved);
            }
            if let Some(img) = &card.front_image {
                referenced_assets.insert(img.clone());
            }
            if let Some(img) = &card.back_image {
                referenced_assets.insert(img.clone());
            }
            let def_json = serde_json::to_string(&card)
                .map_err(|e| format!("Serialize card '{}' failed: {e}", card.id))?;
            sqlx::query(
                "INSERT INTO game_cards
                     (game_id, pack_id, card_key, kind, category, channel_key,
                      rarity, can_backfire, copies, template_key, definition_json)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(game_id)
            .bind(pack_id)
            .bind(&card.id)
            .bind(kind_to_db(card.kind))
            .bind(&card.category)
            .bind(&card.channel)
            .bind(card.rarity.map(i64::from))
            .bind(card.can_backfire)
            .bind(card.copies as i64)
            .bind(&card.template)
            .bind(def_json)
            .execute(&mut **tx)
            .await
            .map_err(|e| format!("Snapshot card '{pack_id}/{}' failed: {e}", card.id))?;
        }

        for rel_path in referenced_assets {
            let clean_rel = packs::sanitize_asset_rel_path(&rel_path, true)?;
            let content_type = packs::asset_content_type(&clean_rel)
                .ok_or_else(|| format!("Unsupported asset type '{clean_rel}'"))?;
            let disk_path = packs::resolve_asset_disk_path(packs_dir, pack_id, &clean_rel)?;
            let bytes = std::fs::read(&disk_path)
                .map_err(|e| format!("Read snapshot asset '{pack_id}/{clean_rel}': {e}"))?;
            let sha256 = hex_sha256(&bytes);

            sqlx::query(
                "INSERT OR REPLACE INTO game_pack_assets
                     (game_id, pack_id, rel_path, content_type, sha256, data)
                 VALUES (?, ?, ?, ?, ?, ?)",
            )
            .bind(game_id)
            .bind(pack_id)
            .bind(&clean_rel)
            .bind(content_type)
            .bind(&sha256)
            .bind(bytes)
            .execute(&mut **tx)
            .await
            .map_err(|e| format!("Store snapshot asset '{pack_id}/{clean_rel}': {e}"))?;
        }
    }

    Ok(())
}

/// A `game_curse_channels` row.
#[derive(sqlx::FromRow)]
struct ChannelRow {
    channel_key: String,
    name: String,
    description: String,
    icon: Option<String>,
    color: String,
    applies_to: String,
    max_active: i64,
    cooldown_secs: i64,
    clears_on_handoff: bool,
}

/// A started game's Curse Channels, after overrides and merges, by key.
pub(crate) async fn game_channel_defs<'e>(
    conn: impl sqlx::Executor<'e, Database = Sqlite>,
    game_id: i64,
) -> Result<BTreeMap<String, CurseChannelDef>, String> {
    let rows: Vec<ChannelRow> = sqlx::query_as(
        "SELECT channel_key, name, description, icon, color, applies_to, max_active, cooldown_secs,
                clears_on_handoff
         FROM game_curse_channels
         WHERE game_id = ?
         ORDER BY channel_key ASC",
    )
    .bind(game_id)
    .fetch_all(conn)
    .await
    .map_err(|e| format!("Read game_curse_channels failed: {e}"))?;
    Ok(rows
        .into_iter()
        .map(|row| {
            let def = CurseChannelDef {
                name: row.name,
                description: row.description,
                icon: row.icon,
                color: row.color,
                applies_to: scope_from_db(&row.applies_to),
                max_active: row.max_active.clamp(0, u8::MAX as i64) as u8,
                cooldown_secs: row.cooldown_secs.max(0) as u32,
                clears_on_handoff: row.clears_on_handoff,
            };
            (row.channel_key, def)
        })
        .collect())
}

/// Load the frozen snapshot of channels, templates, fonts, and cards for a started game.
pub async fn load_game_pack_snapshot(
    pool: &SqlitePool,
    game_id: i64,
) -> Result<GamePackSnapshot, String> {
    let channel_map = game_channel_defs(pool, game_id).await?;
    let channels = channel_map
        .iter()
        .map(|(key, def)| GameChannelConfig {
            channel_key: key.clone(),
            name: def.name.clone(),
            description: def.description.clone(),
            icon: def.icon.clone(),
            color: def.color.clone(),
            applies_to: def.applies_to,
            max_active: def.max_active,
            cooldown_secs: def.cooldown_secs,
            clears_on_handoff: def.clears_on_handoff,
            merge_into: None,
            source_packs: Vec::new(),
            is_overridden: false,
        })
        .collect();

    let tpl_rows: Vec<(String, String, String, String)> = sqlx::query_as(
        "SELECT pack_id, template_key, layout_json, fonts_json
         FROM game_card_templates
         WHERE game_id = ?",
    )
    .bind(game_id)
    .fetch_all(pool)
    .await
    .map_err(|e| format!("Read game_card_templates failed: {e}"))?;

    let mut templates_map: BTreeMap<(String, String), (CardTemplateDef, BTreeMap<String, PackFontDef>)> =
        BTreeMap::new();
    for (pack_id, tpl_key, layout_json, fonts_json) in tpl_rows {
        let tpl: CardTemplateDef = serde_json::from_str(&layout_json)
            .map_err(|e| format!("Corrupt template JSON for {pack_id}/{tpl_key}: {e}"))?;
        let fonts: BTreeMap<String, PackFontDef> = serde_json::from_str(&fonts_json)
            .map_err(|e| format!("Corrupt fonts JSON for {pack_id}/{tpl_key}: {e}"))?;
        templates_map.insert((pack_id, tpl_key), (tpl, fonts));
    }

    let card_rows: Vec<(i64, String, String, String)> = sqlx::query_as(
        "SELECT id, pack_id, template_key, definition_json
         FROM game_cards
         WHERE game_id = ?
         ORDER BY pack_id ASC, kind ASC, id ASC",
    )
    .bind(game_id)
    .fetch_all(pool)
    .await
    .map_err(|e| format!("Read game_cards failed: {e}"))?;

    let mut pack_id_set = BTreeSet::new();
    let mut challenge_count = 0i64;
    let mut curse_count = 0i64;
    let mut powerup_count = 0i64;
    let mut cards = Vec::with_capacity(card_rows.len());

    for (id, pack_id, template_key, def_json) in card_rows {
        let card: CardDef = serde_json::from_str(&def_json)
            .map_err(|e| format!("Corrupt card JSON for #{id}: {e}"))?;
        pack_id_set.insert(pack_id.clone());
        match card.kind {
            CardKind::Challenge => challenge_count += 1,
            CardKind::Curse => curse_count += 1,
            CardKind::Powerup => powerup_count += 1,
        }
        let Some((template, fonts)) = templates_map.get(&(pack_id.clone(), template_key)) else {
            continue;
        };
        let channel = card
            .channel
            .as_ref()
            .and_then(|ck| channel_map.get(ck))
            .cloned();
        cards.push(SnapshottedCardItem {
            id,
            pack_id,
            card,
            template: template.clone(),
            fonts: fonts.clone(),
            channel,
        });
    }

    Ok(GamePackSnapshot {
        game_id,
        pack_ids: pack_id_set.into_iter().collect(),
        challenge_count,
        curse_count,
        powerup_count,
        channels,
        cards,
    })
}

/// `GET /api/games/{game_id}/pack-assets/{pack_id}/{*rel_path}` — serves immutable snapshotted
/// card artwork and fonts directly from `game_pack_assets` (immune to disk pack edits/deletions).
pub async fn snapshot_asset_handler(
    State(state): State<AppState>,
    req_headers: HeaderMap,
    AxumPath((game_id, pack_id, rel_path)): AxumPath<(i64, String, String)>,
) -> Response {
    let Ok(clean_rel) = packs::sanitize_asset_rel_path(&rel_path, false) else {
        return (StatusCode::BAD_REQUEST, "Invalid asset path").into_response();
    };
    let row: Option<(String, String, Vec<u8>)> = sqlx::query_as(
        "SELECT content_type, sha256, data
         FROM game_pack_assets
         WHERE game_id = ? AND pack_id = ? AND rel_path = ?
         LIMIT 1",
    )
    .bind(game_id)
    .bind(&pack_id)
    .bind(&clean_rel)
    .fetch_optional(&state.pool)
    .await
    .ok()
    .flatten();

    let Some((content_type, sha256, data)) = row else {
        return (StatusCode::NOT_FOUND, "Snapshotted pack asset not found").into_response();
    };

    let etag_val = format!("\"{sha256}\"");
    if req_headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|inm| inm.trim() == etag_val)
    {
        let mut resp = StatusCode::NOT_MODIFIED.into_response();
        let headers = resp.headers_mut();
        if let Ok(etag) = HeaderValue::from_str(&etag_val) {
            headers.insert(header::ETAG, etag);
        }
        headers.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("public, no-cache"),
        );
        return resp;
    }

    let mut resp = (StatusCode::OK, data).into_response();
    let headers = resp.headers_mut();
    if let Ok(ct) = HeaderValue::from_str(&content_type) {
        headers.insert(header::CONTENT_TYPE, ct);
    }
    if let Ok(etag) = HeaderValue::from_str(&etag_val) {
        headers.insert(header::ETAG, etag);
    }
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, no-cache"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    if content_type == "image/svg+xml" {
        headers.insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static("default-src 'none'; style-src 'unsafe-inline'; sandbox"),
        );
    }
    resp
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::sqlite::SqlitePoolOptions;

    #[tokio::test]
    async fn snapshot_persists_overrides_and_survives_disk_pack_deletion() {
        let dir = std::env::temp_dir().join(format!(
            "gps-tag-snapshot-test-{}",
            uuid::Uuid::new_v4()
        ));
        let dir_str = dir.to_str().unwrap();
        packs::ensure_starter_pack(dir_str);

        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::migrate!().run(&pool).await.unwrap();

        sqlx::query(
            "INSERT INTO game_sessions (id, game_name, is_active, status, spectator_code, claim_code)
             VALUES (1, 'SnapTest', 1, 'setup', 'SPEC9999', 'CLAIM99999')",
        )
        .execute(&pool)
        .await
        .unwrap();

        let mut tx = pool.begin().await.unwrap();
        seed_default_enabled_packs_tx(&mut tx, 1, dir_str)
            .await
            .unwrap();

        // Override `box_movement` channel for a small game
        sqlx::query(
            "INSERT INTO game_channel_overrides (game_id, channel_key, applies_to, max_active, cooldown_secs)
             VALUES (1, 'box_movement', 'none', 1, 45)",
        )
        .execute(&mut *tx)
        .await
        .unwrap();

        snapshot_game_packs_tx(&mut tx, 1, dir_str).await.unwrap();
        tx.commit().await.unwrap();

        // Delete the entire packs directory on disk — active/completed game must stay 100% intact!
        std::fs::remove_dir_all(&dir).unwrap();

        let snap = load_game_pack_snapshot(&pool, 1).await.unwrap();
        assert_eq!(snap.pack_ids, vec!["starter-pack".to_string()]);
        assert_eq!(snap.cards.len(), 7);
        assert_eq!(snap.challenge_count, 4);
        assert_eq!(snap.curse_count, 1);
        assert_eq!(snap.powerup_count, 2);

        let box_ch = snap
            .channels
            .iter()
            .find(|c| c.channel_key == "box_movement")
            .unwrap();
        assert_eq!(box_ch.applies_to, ChannelScope::None);
        assert_eq!(box_ch.cooldown_secs, 45);
        assert!(box_ch.clears_on_handoff, "the GM override keeps the pack's handoff rule");
        assert!(snap
            .channels
            .iter()
            .filter(|c| c.channel_key != "box_movement")
            .all(|c| !c.clears_on_handoff));

        // Only curses keep a rarity column value.
        let rarities: Vec<(String, Option<i64>)> = sqlx::query_as(
            "SELECT kind, rarity FROM game_cards WHERE game_id = 1 ORDER BY kind",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert!(rarities
            .iter()
            .all(|(kind, r)| (kind == "curse") == r.is_some()));

        let asset_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM game_pack_assets WHERE game_id = 1 AND pack_id = 'starter-pack'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(asset_count, 6);
    }

    #[tokio::test]
    async fn channel_merge_rewrites_cards_and_rejects_cycles() {
        // Cycle detection unit test
        let mut cyc = BTreeMap::new();
        cyc.insert("a".to_string(), "b".to_string());
        cyc.insert("b".to_string(), "a".to_string());
        assert!(resolve_merge_target("a", &cyc).is_err());

        // End-to-end snapshot merge: merge `box_movement` into `disruption`
        let dir = std::env::temp_dir().join(format!(
            "gps-tag-merge-test-{}",
            uuid::Uuid::new_v4()
        ));
        let dir_str = dir.to_str().unwrap();
        packs::ensure_starter_pack(dir_str);

        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::migrate!().run(&pool).await.unwrap();
        sqlx::query(
            "INSERT INTO game_sessions (id, game_name, is_active, status, spectator_code, claim_code)
             VALUES (1, 'MergeTest', 1, 'setup', 'SPEC7777', 'CLAIM77777')",
        )
        .execute(&pool)
        .await
        .unwrap();

        let mut tx = pool.begin().await.unwrap();
        seed_default_enabled_packs_tx(&mut tx, 1, dir_str)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO game_channel_overrides (game_id, channel_key, applies_to, max_active, cooldown_secs, merge_into)
             VALUES (1, 'box_movement', 'hunted', 1, 180, 'disruption')",
        )
        .execute(&mut *tx)
        .await
        .unwrap();
        snapshot_game_packs_tx(&mut tx, 1, dir_str).await.unwrap();
        tx.commit().await.unwrap();

        let snap = load_game_pack_snapshot(&pool, 1).await.unwrap();
        // `box_movement` must not exist as a separate frozen channel anymore
        assert!(snap.channels.iter().all(|c| c.channel_key != "box_movement"));
        // Fragile Box (originally `box_movement`) must now carry `disruption`
        let fragile = snap
            .cards
            .iter()
            .find(|c| c.card.id == "curse-fragile-box")
            .unwrap();
        assert_eq!(fragile.card.channel.as_deref(), Some("disruption"));
        assert_eq!(
            fragile.channel.as_ref().map(|c| c.name.as_str()),
            Some("Disruption")
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
