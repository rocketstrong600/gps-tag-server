//! A game's own copy of its packs, with GPS Tag's starter pack and tables.
use std::collections::BTreeMap;

use card_studio::{schema::*, server::snapshot::*};

use super::packs;

#[tokio::test]
async fn snapshot_persists_overrides_and_survives_disk_pack_deletion() {
    crate::card_packs::install_card_game();
    let dir = std::env::temp_dir().join(format!(
        "gps-tag-snapshot-test-{}",
        uuid::Uuid::new_v4()
    ));
    let dir_str = dir.to_str().unwrap();
    packs::ensure_starter_pack(dir_str);

    let pool = crate::server::test_pool().await;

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
    assert_eq!(snap.kinds.into_values().collect::<Vec<_>>(), [4, 1, 2]);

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
    crate::card_packs::install_card_game();
    let dir = std::env::temp_dir().join(format!("gps-tag-refresh-test-{}", uuid::Uuid::new_v4()));
    let dir_str = dir.to_str().unwrap();
    packs::ensure_starter_pack(dir_str);
    let pool = crate::server::test_pool().await;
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
        (0..original.len()).filter(|&i| original[i].kind.id == "challenge").collect();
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
    let curse = swapped.iter().position(|c| c.kind.id == "curse").unwrap();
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
                card.checkpoints = vec![CheckpointDef {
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
    crate::card_packs::install_card_game();
    let dir = std::env::temp_dir().join(format!("gps-tag-standing-test-{}", uuid::Uuid::new_v4()));
    let dir_str = dir.to_str().unwrap();
    packs::ensure_starter_pack(dir_str);
    let mut cards = packs::load_pack(dir_str, "starter-pack").unwrap().cards;
    let template = cards.iter().find(|c| c.kind.id == "curse").unwrap().template.clone();
    let tag: CardDef = serde_json::from_value(serde_json::json!({
        "id": "photo-tag", "kind": "curse", "category": "Hunted", "channel": "box_movement",
        "template": template, "title": "Photo Tag", "body": "Snap the Hunted with The Box.",
        "standing": true, "targeting": {"target": "hunted"},
        "verify": {"capture": "photo", "reviewer": "gm_only"},
        "effects": [{"type": "box_dont_move", "warmup_secs": 15, "duration_secs": 60, "max_accel_mg": 250}],
    }))
    .unwrap();
    cards.push(tag);
    packs::save_pack_cards(dir_str, "starter-pack", &cards).unwrap();
    let pool = crate::server::test_pool().await;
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
            sqlx::query_as::<_, (i64, bool)>(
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
    assert_eq!(held().await, [(1, true), (2, true)]);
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
    last.standing = false;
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
    crate::card_packs::install_card_game();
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

    let pool = crate::server::test_pool().await;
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
