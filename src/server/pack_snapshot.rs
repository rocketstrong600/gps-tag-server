//! Start-of-game Card Pack snapshotting and immutable snapshot asset serving.
//!
//! When `admin_start_game` transitions `Setup -> Running`, all enabled packs
//! and any per-game Curse Channel overrides are validated and frozen into SQLite
//! (`game_curse_channels`, `game_card_templates`, `game_cards`, `game_pack_assets`).
//! Editing or deleting a pack on disk afterwards doesn't affect a game until
//! the Gamemaster refreshes its packs ([`refresh_game_packs_tx`]).

use std::collections::{BTreeMap, BTreeSet};

use axum::{
    extract::{Path as AxumPath, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
};
use sqlx::{Sqlite, SqlitePool, Transaction};

use crate::{
    card_packs::{
        default_curse_channels, CardDef, CardKind, CardTemplateDef, ChannelScope, CheckpointMode,
        CurseChannelDef,
        LoadedPack, PackFontDef, StandingRule,
    },
    models::{GameChannelConfig, GamePackSnapshot, PackRefresh, SnapshottedCardItem},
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

/// The game's enabled packs, loaded from disk and validated.
async fn load_enabled_packs(
    tx: &mut Transaction<'_, Sqlite>,
    game_id: i64,
    packs_dir: &str,
) -> Result<Vec<LoadedPack>, String> {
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
    Ok(loaded_packs)
}

/// Curse Channels after defaults, the packs and the game's overrides, and
/// the merge links that send one channel's cards to another.
struct MergedChannels {
    channels: BTreeMap<String, CurseChannelDef>,
    merge_map: BTreeMap<String, String>,
}

impl MergedChannels {
    /// The canonical channels: those not merged into another.
    fn canonical(&self) -> impl Iterator<Item = (&String, &CurseChannelDef)> {
        self.channels
            .iter()
            .filter(|(key, _)| !self.merge_map.contains_key(*key))
    }

    /// The card with its channel moved to where merges send it.
    fn resolve_card(&self, card: &CardDef) -> Result<CardDef, String> {
        let mut card = card.clone();
        if let Some(ck) = card.channel.as_deref() {
            card.channel = Some(resolve_merge_target(ck, &self.merge_map)?);
        }
        Ok(card)
    }
}

async fn merge_channels(
    tx: &mut Transaction<'_, Sqlite>,
    game_id: i64,
    loaded_packs: &[LoadedPack],
) -> Result<MergedChannels, String> {
    // Defaults -> enabled packs -> per-game GM overrides.
    let mut merged_channels = default_curse_channels();
    for pack in loaded_packs {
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
    Ok(MergedChannels {
        channels: merged_channels,
        merge_map,
    })
}

async fn insert_channel(
    tx: &mut Transaction<'_, Sqlite>,
    game_id: i64,
    key: &str,
    ch: &CurseChannelDef,
) -> Result<(), String> {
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
    Ok(())
}

/// Freeze a pack's templates, fonts and every image and font they or its
/// cards use. Assets are replaced in place, so a refresh serves new artwork
/// under the same paths.
async fn snapshot_pack_style(
    tx: &mut Transaction<'_, Sqlite>,
    game_id: i64,
    pack: &LoadedPack,
    packs_dir: &str,
) -> Result<(), String> {
    let pack_id = &pack.manifest.pack.id;
    let fonts_json = serde_json::to_string(&pack.manifest.fonts)
        .map_err(|e| format!("Serialize fonts failed: {e}"))?;

    let mut referenced_assets: BTreeSet<String> = BTreeSet::new();
    for font in pack.manifest.fonts.values() {
        referenced_assets.insert(font.file.clone());
    }

    for (tpl_key, tpl) in &pack.manifest.templates {
        referenced_assets.extend(tpl.images().cloned());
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
        referenced_assets.extend(card.front_image.iter().chain(&card.back_image).cloned());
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
    Ok(())
}

/// Add a card to the game's snapshot, returning its row id. Its copies are
/// dealt separately.
async fn insert_card(
    tx: &mut Transaction<'_, Sqlite>,
    game_id: i64,
    pack_id: &str,
    card: &CardDef,
) -> Result<i64, String> {
    let def_json = serde_json::to_string(card)
        .map_err(|e| format!("Serialize card '{}' failed: {e}", card.id))?;
    sqlx::query_scalar(
        "INSERT INTO game_cards
             (game_id, pack_id, card_key, kind, category, channel_key,
              rarity, can_backfire, copies, template_key, definition_json, standing)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
         RETURNING id",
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
    .bind(card.standing.map(StandingRule::as_str))
    .fetch_one(&mut **tx)
    .await
    .map_err(|e| format!("Snapshot card '{pack_id}/{}' failed: {e}", card.id))
}

/// The cards a game leaves out of its enabled packs, by pack and card id.
async fn excluded_cards(
    tx: &mut Transaction<'_, Sqlite>,
    game_id: i64,
) -> Result<BTreeSet<(String, String)>, String> {
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT pack_id, card_key FROM game_excluded_cards WHERE game_id = ?")
            .bind(game_id)
            .fetch_all(&mut **tx)
            .await
            .map_err(|e| format!("Failed to read excluded cards: {e}"))?;
    Ok(rows.into_iter().collect())
}

/// Load & validate all enabled packs for `game_id` and freeze channels, templates,
/// fonts, cards, and referenced image/font assets into SQLite inside the start-game tx.
pub async fn snapshot_game_packs_tx(
    tx: &mut Transaction<'_, Sqlite>,
    game_id: i64,
    packs_dir: &str,
) -> Result<(), String> {
    let loaded_packs = load_enabled_packs(tx, game_id, packs_dir).await?;
    let merged = merge_channels(tx, game_id, &loaded_packs).await?;
    for (key, ch) in merged.canonical() {
        insert_channel(tx, game_id, key, ch).await?;
    }
    let excluded = excluded_cards(tx, game_id).await?;
    for pack in &loaded_packs {
        let pack_id = &pack.manifest.pack.id;
        snapshot_pack_style(tx, game_id, pack, packs_dir).await?;
        for card in &pack.cards {
            if !excluded.contains(&(pack_id.clone(), card.id.clone())) {
                insert_card(tx, game_id, pack_id, &merged.resolve_card(card)?).await?;
            }
        }
    }
    Ok(())
}

/// Bring a running game's snapshot up to date with the packs on disk, so
/// Card Studio edits reach a game in progress.
///
/// Templates, fonts and artwork are replaced. Cards keep their identity, so
/// copies in hands and checkpoint approvals carry on with the new text. New
/// cards, and copies added to a card's stock, are shuffled into their piles.
/// Channel names and colours follow the packs, but limits stay as the game
/// started. Edits the dealt copies can't follow (a card removed, its stock
/// lowered, its type changed, or the checkpoints of a card a team holds
/// changed) are refused, and nothing changes.
pub async fn refresh_game_packs_tx(
    tx: &mut Transaction<'_, Sqlite>,
    game_id: i64,
    packs_dir: &str,
) -> Result<PackRefresh, String> {
    let loaded_packs = load_enabled_packs(tx, game_id, packs_dir).await?;
    let merged = merge_channels(tx, game_id, &loaded_packs).await?;

    for (key, ch) in merged.canonical() {
        let updated = sqlx::query(
            "UPDATE game_curse_channels SET name = ?, description = ?, icon = ?, color = ?
             WHERE game_id = ? AND channel_key = ?",
        )
        .bind(&ch.name)
        .bind(&ch.description)
        .bind(&ch.icon)
        .bind(&ch.color)
        .bind(game_id)
        .bind(key)
        .execute(&mut **tx)
        .await
        .map_err(|e| format!("Refresh curse channel '{key}': {e}"))?
        .rows_affected();
        if updated == 0 {
            insert_channel(tx, game_id, key, ch).await?;
        }
    }

    sqlx::query("DELETE FROM game_card_templates WHERE game_id = ?")
        .bind(game_id)
        .execute(&mut **tx)
        .await
        .map_err(|e| format!("Clear templates: {e}"))?;

    let existing: Vec<(i64, String, String, String, i64, String)> = sqlx::query_as(
        "SELECT id, pack_id, card_key, kind, copies, definition_json FROM game_cards WHERE game_id = ?",
    )
    .bind(game_id)
    .fetch_all(&mut **tx)
    .await
    .map_err(|e| format!("Read snapshot cards: {e}"))?;
    let mut existing: BTreeMap<(String, String), (i64, String, i64, String)> = existing
        .into_iter()
        .map(|(id, pack, key, kind, copies, json)| ((pack, key), (id, kind, copies, json)))
        .collect();

    let excluded = excluded_cards(tx, game_id).await?;
    let mut refused = Vec::new();
    let mut refresh = PackRefresh::default();
    for pack in &loaded_packs {
        let pack_id = &pack.manifest.pack.id;
        snapshot_pack_style(tx, game_id, pack, packs_dir).await?;
        for card in &pack.cards {
            if excluded.contains(&(pack_id.clone(), card.id.clone())) {
                continue;
            }
            let card = merged.resolve_card(card)?;
            let kind = kind_to_db(card.kind);
            // Standing cards are dealt to each team, not stocked.
            let stocked = card.kind != CardKind::Powerup && card.standing.is_none();
            match existing.remove(&(pack_id.clone(), card.id.clone())) {
                Some((_, old_kind, ..)) if old_kind != kind => {
                    refused.push(format!("{} changed type ({old_kind} → {kind})", card.title));
                }
                Some((_, _, old_copies, _)) if stocked && i64::from(card.copies) < old_copies => {
                    refused.push(format!("{} has fewer copies ({old_copies} → {})", card.title, card.copies));
                }
                Some((id, _, old_copies, old_json)) => {
                    let def_json = serde_json::to_string(&card)
                        .map_err(|e| format!("Serialize card '{}' failed: {e}", card.id))?;
                    if def_json == old_json {
                        continue;
                    }
                    let old: CardDef = serde_json::from_str(&old_json)
                        .map_err(|e| format!("Read snapshot card '{pack_id}/{}': {e}", card.id))?;
                    if old.standing != card.standing {
                        refused.push(format!("{} changed whether every team holds it", card.title));
                        continue;
                    }
                    if steps(&old) != steps(&card) && in_play(tx, id).await? {
                        refused.push(format!("{}'s checkpoints changed while a team holds it", card.title));
                        continue;
                    }
                    sqlx::query(
                        "UPDATE game_cards SET category = ?, channel_key = ?, rarity = ?,
                             can_backfire = ?, copies = ?, template_key = ?, definition_json = ?
                         WHERE id = ?",
                    )
                    .bind(&card.category)
                    .bind(&card.channel)
                    .bind(card.rarity.map(i64::from))
                    .bind(card.can_backfire)
                    .bind(card.copies as i64)
                    .bind(&card.template)
                    .bind(def_json)
                    .bind(id)
                    .execute(&mut **tx)
                    .await
                    .map_err(|e| format!("Refresh card '{pack_id}/{}': {e}", card.id))?;
                    if stocked {
                        add_stock(tx, game_id, id, kind, i64::from(card.copies) - old_copies).await?;
                    }
                    refresh.updated += 1;
                }
                None => {
                    let id = insert_card(tx, game_id, pack_id, &card).await?;
                    if stocked {
                        add_stock(tx, game_id, id, kind, i64::from(card.copies)).await?;
                    }
                    refresh.added.push(card.title.clone());
                }
            }
        }
    }
    for (_, key) in existing.keys() {
        refused.push(format!("{key} was removed from its pack"));
    }
    if !refused.is_empty() {
        return Err(format!(
            "A game in progress can't follow these edits, because copies are already dealt. Undo them; to change a card anyway, restore its original entry and add the edited version under a new id:\n- {}",
            refused.join("\n- ")
        ));
    }
    // A standing card the refresh added goes into every hand.
    crate::server::cards::deal_standing_tx(tx, game_id, crate::api::ledger::unix_now())
        .await
        .map_err(|e| format!("Deal standing cards: {e}"))?;
    Ok(refresh)
}

/// The checkpoints a card's approvals and submissions are filed under, and
/// the order they must come in.
fn steps(card: &CardDef) -> (Vec<&str>, bool, CheckpointMode) {
    (
        card.checkpoints.iter().map(|c| c.id.as_str()).collect(),
        card.verify.is_some(),
        card.checkpoint_mode,
    )
}

/// Whether a team holds a copy of the card or has it in play.
async fn in_play(tx: &mut Transaction<'_, Sqlite>, game_card_id: i64) -> Result<bool, String> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM game_card_copies
                       WHERE game_card_id = ? AND location IN ('held', 'active'))",
    )
    .bind(game_card_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(|e| format!("Check card {game_card_id} in play: {e}"))
}

/// Shuffle `count` more copies of a card into its draw pile.
async fn add_stock(
    tx: &mut Transaction<'_, Sqlite>,
    game_id: i64,
    game_card_id: i64,
    kind: &str,
    count: i64,
) -> Result<(), String> {
    if count <= 0 {
        return Ok(());
    }
    sqlx::query(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?)
         INSERT INTO game_card_copies(game_id, game_card_id, kind, location)
         SELECT ?, ?, ?, 'deck' FROM n",
    )
    .bind(count)
    .bind(game_id)
    .bind(game_card_id)
    .bind(kind)
    .execute(&mut **tx)
    .await
    .map_err(|e| format!("Restock card {game_card_id}: {e}"))?;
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
    async fn refreshing_follows_pack_edits_without_touching_cards_in_play() {
        let dir = std::env::temp_dir().join(format!("gps-tag-refresh-test-{}", uuid::Uuid::new_v4()));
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
             VALUES (1, 'Refresh', 1, 'running', 'SPEC9999', 'CLAIM99999')",
        )
        .execute(&pool)
        .await
        .unwrap();
        let mut tx = pool.begin().await.unwrap();
        seed_default_enabled_packs_tx(&mut tx, 1, dir_str).await.unwrap();
        snapshot_game_packs_tx(&mut tx, 1, dir_str).await.unwrap();
        // As dealing does: one copy per `copies`, all in the deck.
        sqlx::query(
            "WITH RECURSIVE stock(id,kind,n) AS (
               SELECT id,kind,copies FROM game_cards WHERE game_id = 1 AND kind IN ('challenge','curse')
               UNION ALL SELECT id,kind,n-1 FROM stock WHERE n > 1
             )
             INSERT INTO game_card_copies(game_id, game_card_id, kind, location)
             SELECT 1,id,kind,'deck' FROM stock",
        )
        .execute(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();

        let row = |key: String| {
            let pool = pool.clone();
            async move {
                let (id, json): (i64, String) = sqlx::query_as(
                    "SELECT id, definition_json FROM game_cards WHERE game_id = 1 AND card_key = ?",
                )
                .bind(&key)
                .fetch_one(&pool)
                .await
                .unwrap();
                let stock: i64 = sqlx::query_scalar(
                    "SELECT count(*) FROM game_card_copies WHERE game_card_id = ? AND location = 'deck'",
                )
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
                (id, serde_json::from_str::<CardDef>(&json).unwrap(), stock)
            }
        };

        let original = packs::load_pack(dir_str, "starter-pack").unwrap().cards;
        let challenges: Vec<usize> =
            (0..original.len()).filter(|&i| original[i].kind == CardKind::Challenge).collect();
        let (edited, other) = (original[challenges[0]].id.clone(), original[challenges[1]].id.clone());
        let (before_id, _, before_stock) = row(edited.clone()).await;
        let mut cards = original.clone();
        cards[challenges[0]].title = "Retitled".to_string();
        cards[challenges[0]].copies += 1;
        let mut added = cards[challenges[0]].clone();
        added.id = "added-card".to_string();
        added.title = "Added".to_string();
        added.copies = 1;
        cards.push(added);
        packs::save_pack_cards(dir_str, "starter-pack", &cards).unwrap();

        let mut tx = pool.begin().await.unwrap();
        let refresh = refresh_game_packs_tx(&mut tx, 1, dir_str).await.unwrap();
        tx.commit().await.unwrap();
        assert_eq!(refresh.updated, 1, "only the retitled card changed");
        assert_eq!(refresh.added, ["Added"]);
        let (after_id, def, after_stock) = row(edited.clone()).await;
        assert_eq!(after_id, before_id, "a card keeps its identity, so copies in hands follow it");
        assert_eq!(def.title, "Retitled");
        assert_eq!(after_stock, before_stock + 1);
        assert_eq!(row("added-card".to_string()).await.2, 1);

        // Edits the dealt copies can't follow are refused, changing nothing.
        let refused = |cards: Vec<CardDef>| {
            let pool = pool.clone();
            async move {
                packs::save_pack_cards(dir_str, "starter-pack", &cards).unwrap();
                let mut tx = pool.begin().await.unwrap();
                refresh_game_packs_tx(&mut tx, 1, dir_str).await.unwrap_err()
            }
        };
        let base = cards.clone();
        let mut removed = base.clone();
        removed.retain(|c| c.id != other);
        assert!(refused(removed).await.contains(&format!("{other} was removed")));
        let mut fewer = base.clone();
        fewer[challenges[0]].copies -= 1;
        assert!(refused(fewer).await.contains("Retitled has fewer copies"));
        let mut swapped = base.clone();
        let curse = swapped.iter().position(|c| c.kind == CardKind::Curse).unwrap();
        let mut challenge = base[challenges[0]].clone();
        challenge.id = swapped[curse].id.clone();
        swapped[curse] = challenge;
        let err = refused(swapped).await;
        assert!(err.contains("changed type (curse → challenge)"), "{err}");

        // A held card's checkpoints stay; one nobody holds can change them.
        let (other_id, ..) = row(other.clone()).await;
        sqlx::query("UPDATE game_card_copies SET location = 'held' WHERE game_card_id = ?")
            .bind(other_id)
            .execute(&pool)
            .await
            .unwrap();
        let reshaped = |cards: &mut Vec<CardDef>, i: usize| {
            let card = &mut cards[i];
            match card.verify.take() {
                Some(verify) => {
                    card.checkpoints = vec![crate::card_packs::CheckpointDef {
                        id: "new-step".to_string(),
                        label: "New step".to_string(),
                        reward_cash: None,
                        verify,
                    }]
                }
                None => card.checkpoints.iter_mut().for_each(|c| c.id.push_str("-renamed")),
            }
        };
        let mut held = base.clone();
        reshaped(&mut held, challenges[1]);
        assert!(refused(held).await.contains("checkpoints changed while a team holds it"));
        let mut loose = base.clone();
        reshaped(&mut loose, challenges[0]);
        packs::save_pack_cards(dir_str, "starter-pack", &loose).unwrap();
        let mut tx = pool.begin().await.unwrap();
        assert_eq!(refresh_game_packs_tx(&mut tx, 1, dir_str).await.unwrap().updated, 1);
        drop(tx);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn a_standing_card_left_out_in_setup_is_dealt_once_a_refresh_adds_it() {
        let dir = std::env::temp_dir().join(format!("gps-tag-standing-test-{}", uuid::Uuid::new_v4()));
        let dir_str = dir.to_str().unwrap();
        packs::ensure_starter_pack(dir_str);
        let mut cards = packs::load_pack(dir_str, "starter-pack").unwrap().cards;
        let template = cards.iter().find(|c| c.kind == CardKind::Curse).unwrap().template.clone();
        let tag: CardDef = serde_json::from_value(serde_json::json!({
            "id": "photo-tag", "kind": "curse", "category": "Hunted", "channel": "box_movement",
            "template": template, "title": "Photo Tag", "body": "Snap the Hunted with The Box.",
            "standing": "photo_tag", "targeting": {"target": "hunted"},
            "verify": {"capture": "photo", "reviewer": "gm_only"},
            "effects": [{"type": "box_dont_move", "warmup_secs": 15, "duration_secs": 60, "max_accel_mg": 250}],
        }))
        .unwrap();
        cards.push(tag);
        packs::save_pack_cards(dir_str, "starter-pack", &cards).unwrap();
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::migrate!().run(&pool).await.unwrap();
        sqlx::raw_sql(
            "INSERT INTO game_sessions (id, game_name, is_active, status, spectator_code, claim_code)
                VALUES (1, 'Standing', 1, 'running', 'SPEC9999', 'CLAIM99999');
             INSERT INTO teams (id, game_id, team_name) VALUES (1, 1, 'Red'), (2, 1, 'Blue');
             INSERT INTO game_excluded_cards (game_id, pack_id, card_key) VALUES (1, 'starter-pack', 'photo-tag');",
        )
        .execute(&pool)
        .await
        .unwrap();
        let mut tx = pool.begin().await.unwrap();
        seed_default_enabled_packs_tx(&mut tx, 1, dir_str).await.unwrap();
        snapshot_game_packs_tx(&mut tx, 1, dir_str).await.unwrap();
        tx.commit().await.unwrap();
        let held = || {
            let pool = pool.clone();
            async move {
                sqlx::query_as::<_, (i64, String)>(
                    "SELECT i.team_id, g.standing FROM game_card_instances i
                     JOIN game_card_copies c ON c.id = i.copy_id JOIN game_cards g ON g.id = c.game_card_id
                     WHERE g.card_key = 'photo-tag' AND c.location = 'held' AND i.closed_at IS NULL ORDER BY i.team_id",
                )
                .fetch_all(&pool)
                .await
                .unwrap()
            }
        };
        let snapshotted: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM game_cards WHERE card_key = 'photo-tag')")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert!(!snapshotted, "left out in Setup");

        // A refresh that finds it, once it's no longer left out, deals it to
        // every team, and none of it to the deck.
        sqlx::query("DELETE FROM game_excluded_cards").execute(&pool).await.unwrap();
        let mut tx = pool.begin().await.unwrap();
        let refresh = refresh_game_packs_tx(&mut tx, 1, dir_str).await.unwrap();
        tx.commit().await.unwrap();
        assert_eq!(refresh.added, ["Photo Tag"]);
        assert_eq!(held().await, [(1, "photo_tag".to_string()), (2, "photo_tag".to_string())]);
        let in_deck: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM game_card_copies c JOIN game_cards g ON g.id = c.game_card_id
             WHERE g.card_key = 'photo-tag' AND c.location = 'deck'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(in_deck, 0);

        // It can't stop standing while every team holds it.
        let last = cards.last_mut().unwrap();
        last.standing = None;
        last.rarity = Some(50);
        last.verify = None;
        packs::save_pack_cards(dir_str, "starter-pack", &cards).unwrap();
        let mut tx = pool.begin().await.unwrap();
        let err = refresh_game_packs_tx(&mut tx, 1, dir_str).await.unwrap_err();
        assert!(err.contains("Photo Tag changed whether every team holds it"), "{err}");
        drop(tx);
        std::fs::remove_dir_all(&dir).unwrap();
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
