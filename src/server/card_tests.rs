//! The card service against a real SQLite file, so `BEGIN IMMEDIATE` and the
//! schema's constraints and triggers behave as they do in a game.
use super::{gps_tag::GpsTag, test_proof::TestProof, unix_now};
use card_studio::{
    card_type::CardKind,
    rules::CardGrant,
    schema::CardDef,
    server::*,
};
use proof::server::{Proof, Settle};
use rand::{rngs::StdRng, SeedableRng};
use serde_json::{json, Value};
use sqlx::{
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions},
    SqlitePool,
};
use std::time::Duration;

/// Red and Blue (the Hunted) each have two confirmed players; Green has one.
/// Every team starts with $200.
struct Game {
    rules: GpsTag,
    pool: SqlitePool,
    path: std::path::PathBuf,
    /// Each action gets the next seed, so its rolls are reproducible but not
    /// copies of the previous action's.
    seed: std::sync::atomic::AtomicU64,
}

impl Drop for Game {
    fn drop(&mut self) {
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", self.path.display()));
        }
    }
}

const RED: i64 = 1;
const BLUE: i64 = 2;
const GREEN: i64 = 3;

/// The type packs call `id`.
fn kind(id: &str) -> CardKind {
    CardKind::find(id).unwrap()
}

fn card(id: &str, kind: &str, extra: Value) -> Value {
    let mut card = json!({ "id": id, "kind": kind, "template": "t", "title": id, "body": "" });
    card.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    card
}

fn challenge(id: &str, extra: Value) -> Value {
    card(id, "challenge", extra)
}

fn curse(id: &str, rarity: u8, extra: Value) -> Value {
    let mut extra = extra;
    extra["rarity"] = rarity.into();
    extra
        .as_object_mut()
        .unwrap()
        .entry("targeting")
        .or_insert(json!({ "target": "hunter" }));
    card(id, "curse", extra)
}

/// A game with these cards in its snapshot. `setup` runs before the deal,
/// to change settings while the game is still in setup.
async fn start(cards: &[Value], setup: &'static str) -> Game {
    let path = std::env::temp_dir().join(format!("gps-cards-{}.db", uuid::Uuid::new_v4()));
    let pool = SqlitePoolOptions::new()
        .max_connections(4)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(&path)
                .create_if_missing(true)
                .journal_mode(SqliteJournalMode::Wal)
                .busy_timeout(Duration::from_secs(5)),
        )
        .await
        .unwrap();
    crate::server::tables::migrate(&mut *pool.acquire().await.unwrap()).await.unwrap();
    crate::card_packs::install_card_game();
    sqlx::raw_sql(
        "INSERT INTO game_sessions (id, game_name, is_active, spectator_code, claim_code)
            VALUES (1, 'Test', 1, 'SPECTATE', 'CLAIM');
         INSERT INTO teams (id, game_id, team_name) VALUES (1,1,'Red'), (2,1,'Blue'), (3,1,'Green');
         INSERT INTO players (id, game_id, team_id, player_name, phone_number, pin, number_confirmed, confirmation_code)
            VALUES (1,1,1,'Alex','1','x',1,''), (2,1,1,'Kim','2','x',1,''),
                   (3,1,2,'Sam','3','x',1,''), (4,1,3,'Jo','4','x',1,'');
         INSERT INTO auth_sessions (token, player_id) VALUES ('red',1), ('red2',2), ('blue',3), ('green',4);
         INSERT INTO auth_sessions (token, is_admin) VALUES ('gm',1);
         UPDATE game_sessions SET hunted_team_id = 2;
         INSERT INTO team_ledger (game_id, team_id, currency, delta, reason, source_type)
            SELECT 1, id, 'cash', 200, 'Starting cash', 'starting_cash' FROM teams;",
    )
    .execute(&pool)
    .await
    .unwrap();
    let mut conn = pool.acquire().await.unwrap();
    let numbers = CardKind::all().map(crate::models::CardTypeSettings::new);
    settings::store(&mut conn, 1, numbers).await.unwrap();
    drop(conn);
    for card in cards {
        let kind = CardKind::find(card["kind"].as_str().unwrap()).unwrap();
        sqlx::query(
            "INSERT INTO game_cards (game_id, pack_id, card_key, kind, category, rarity, can_backfire,
                copies, template_key, definition_json, standing, unlimited)
             VALUES (1, 'test', ?, ?, 'Test', ?, ?, ?, 't', ?, ?, ?)",
        )
        .bind(card["id"].as_str())
        .bind(&kind.id)
        .bind(card["rarity"].as_i64())
        .bind(card["can_backfire"].as_bool().unwrap_or(true))
        .bind(card["copies"].as_i64().unwrap_or(1))
        .bind(card.to_string())
        .bind(card["standing"].as_bool().unwrap_or(false))
        .bind(!kind.runs_out())
        .execute(&pool)
        .await
        .unwrap();
    }
    sqlx::raw_sql(setup).execute(&pool).await.unwrap();
    let rules = GpsTag::offline(&pool).await;
    let mut tx = pool.begin().await.unwrap();
    deal_tx(&rules, &mut tx, 1, 0, &mut StdRng::seed_from_u64(1))
        .await
        .unwrap();
    sqlx::query("UPDATE game_sessions SET status = 'running'")
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    Game {
        rules,
        pool,
        path,
        seed: 7.into(),
    }
}

impl Game {
    fn proof(&self) -> Proof {
        TestProof::new(self.rules.clone(), &self.pool, Default::default()).proof
    }

    /// Settle proof `submission`: what that changed.
    async fn settle(&self, submission: i64, by: &'static str, settle: Settle) -> Changes {
        TestProof::new(self.rules.clone(), &self.pool, Default::default()).settle(submission, by, settle, unix_now()).await
    }

    async fn buy(&self, team: i64, spend: i64) -> Action {
        let mut conn = self.pool.acquire().await.unwrap();
        let session = Session::load(&self.rules, &mut conn, 1).await.unwrap();
        Action::BuyUnseen(
            mystery_preview(&mut conn, &session, team, kind("curse"), spend)
                .await
                .unwrap(),
        )
    }

    async fn act(&self, token: &str, team: i64, action: Action) -> Result<Changes> {
        execute_with_rng(
            &self.rules,
            &self.pool,
            token,
            1,
            team,
            action,
            &mut StdRng::seed_from_u64(
                self.seed.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            ),
        )
        .await
    }

    async fn refused(&self, token: &str, team: i64, action: Action, message: &str) {
        let error = self.act(token, team, action).await.unwrap_err().to_string();
        assert!(
            error.contains(message),
            "expected {message:?}, got {error:?}"
        );
    }

    async fn id_of(&self, card_key: &str) -> i64 {
        sqlx::query_scalar("SELECT id FROM game_cards WHERE card_key = ?")
            .bind(card_key)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    async fn grant(&self, team: i64, card_key: &str) -> i64 {
        let game_card_id = self.id_of(card_key).await;
        self.act("gm", team, Action::Grant { game_card_id })
            .await
            .unwrap();
        self.hand(team)
            .await
            .into_iter()
            .rev()
            .find(|c| c.1 == card_key)
            .unwrap()
            .0
    }

    /// Open instances: (instance, card key, acquired via, copy location).
    async fn hand(&self, team: i64) -> Vec<(i64, String, String, String)> {
        sqlx::query_as(
            "SELECT i.id, d.card_key, i.acquired_via, c.location
             FROM game_card_instances i JOIN game_card_copies c ON c.id = i.copy_id
             JOIN game_cards d ON d.id = c.game_card_id
             WHERE i.team_id = ? AND i.closed_at IS NULL ORDER BY i.id",
        )
        .bind(team)
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }

    async fn keys(&self, team: i64) -> Vec<String> {
        self.hand(team).await.into_iter().map(|c| c.1).collect()
    }

    async fn balance(&self, team: i64, currency: &str) -> i64 {
        sqlx::query_scalar(
            "SELECT coalesce(sum(delta), 0) FROM team_ledger WHERE team_id = ? AND currency = ?",
        )
        .bind(team)
        .bind(currency)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn cash(&self, team: i64) -> i64 {
        self.balance(team, "cash").await
    }

    /// How many copies of a kind sit in each location, as `location:count`.
    async fn stock(&self, kind: &str) -> Vec<String> {
        sqlx::query_scalar(
            "SELECT location || ':' || count(*) FROM game_card_copies WHERE kind = ?
             GROUP BY location ORDER BY location",
        )
        .bind(kind)
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }

    async fn closed(&self, instance: i64) -> Option<String> {
        sqlx::query_scalar("SELECT closed_reason FROM game_card_instances WHERE id = ?")
            .bind(instance)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    async fn lock(&self, team: i64) -> Option<Lock> {
        open_lock(&mut self.pool.acquire().await.unwrap(), 1, team)
            .await
            .unwrap()
    }

    /// Lock in `instance_id` for the lock the team has open now.
    async fn pick(&self, team: i64, instance_id: i64) -> Action {
        let lock_id = self.table(team).await.claim_lock.map_or(0, |lock| lock.id);
        Action::PickMandatory { instance_id, lock_id }
    }

    async fn handoff(&self, holder: i64) {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        handoff_tx(
            &self.rules,
            &mut tx,
            1,
            holder,
            10,
            "claim",
            &mut StdRng::seed_from_u64(3),
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }

    async fn approve(
        &self,
        team: i64,
        instance_id: i64,
        checkpoint: Option<&str>,
    ) -> Result<Changes> {
        self.act(
            "gm",
            team,
            Action::Approve {
                instance_id,
                checkpoint: checkpoint.map(Into::into),
                checkpoint_option: None,
                completion_option: None,
            },
        )
        .await
    }

    async fn sql(&self, sql: &'static str) {
        sqlx::raw_sql(sql).execute(&self.pool).await.unwrap();
    }
}

#[tokio::test]
async fn starting_hands_are_dealt_a_round_at_a_time_from_the_stock() {
    let game = start(
        &[
            challenge("a", json!({ "copies": 2 })),
            challenge("b", json!({})),
            challenge("c", json!({})),
            challenge("d", json!({})),
            curse("slow", 20, json!({ "copies": 3 })),
        ],
        "",
    )
    .await;
    // Five copies for three teams with three each: two full rounds, then the
    // deck runs out before the third team's third card.
    let sizes = [
        game.hand(RED).await.len(),
        game.hand(BLUE).await.len(),
        game.hand(GREEN).await.len(),
    ];
    assert_eq!(sizes.iter().sum::<usize>(), 5);
    assert!(sizes.iter().all(|&n| n == 1 || n == 2), "{sizes:?}");
    for team in [RED, BLUE, GREEN] {
        assert!(game
            .hand(team)
            .await
            .iter()
            .all(|c| c.2 == "deal" && c.3 == "held"));
    }
    assert_eq!(game.stock("challenge").await, ["held:5"]);
    assert_eq!(game.stock("curse").await, ["deck:3"]);
    let revision: i64 = sqlx::query_scalar("SELECT card_revision FROM game_sessions")
        .fetch_one(&game.pool)
        .await
        .unwrap();
    assert!(revision > 0, "the deal invalidates every table");
}

#[tokio::test]
async fn draws_stop_at_the_limit_and_a_reshuffled_copy_is_a_fresh_draw() {
    let plate = json!({ "vars": { "plate": { "pattern": "[A-Z]{6}" } },
        "checkpoints": [{ "id": "one", "label": "One", "verify": { "capture": "photo" } },
                        { "id": "two", "label": "Two", "verify": { "capture": "photo" } }] });
    let game = start(
        &[challenge("plate", plate), challenge("other", json!({}))],
        "UPDATE game_card_types SET starting = 0, hand_limit = 1 WHERE kind = 'challenge'",
    )
    .await;
    game.act("red", RED, Action::Draw(kind("challenge"))).await.unwrap();
    game.refused("red2", RED, Action::Draw(kind("challenge")), "Hand limit reached")
        .await;
    game.act("blue", BLUE, Action::Draw(kind("challenge"))).await.unwrap();
    game.refused("green", GREEN, Action::Draw(kind("challenge")), "No challenges left")
        .await;

    // Whoever holds the plate card gets one checkpoint approved, then throws it away.
    let (team, token) = if game.keys(RED).await == ["plate"] {
        (RED, "red")
    } else {
        (BLUE, "blue")
    };
    let first = game.hand(team).await[0].0;
    game.approve(team, first, Some("one")).await.unwrap();
    game.act(token, team, Action::Discard { instance_id: first })
        .await
        .unwrap();
    assert_eq!(game.closed(first).await.as_deref(), Some("discarded"));
    assert_eq!(game.cash(team).await, 180);

    // Green's draw reshuffles the discard pile: same copy, new instance, own
    // vars, and none of the earlier progress.
    game.act("green", GREEN, Action::Draw(kind("challenge"))).await.unwrap();
    let (second, key, via, _) = game.hand(GREEN).await.remove(0);
    assert_eq!((key.as_str(), via.as_str()), ("plate", "draw"));
    assert_ne!(second, first);
    let copies: Vec<i64> =
        sqlx::query_scalar("SELECT DISTINCT copy_id FROM game_card_instances WHERE id IN (?, ?)")
            .bind(first)
            .bind(second)
            .fetch_all(&game.pool)
            .await
            .unwrap();
    assert_eq!(copies.len(), 1, "the same physical copy");
    let vars: Vec<String> =
        sqlx::query_scalar("SELECT vars_json FROM game_card_instances WHERE id IN (?, ?)")
            .bind(first)
            .bind(second)
            .fetch_all(&game.pool)
            .await
            .unwrap();
    for vars in vars {
        let plate = serde_json::from_str::<Value>(&vars).unwrap()["plate"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(
            plate.len() == 6 && plate.chars().all(|c| c.is_ascii_uppercase()),
            "{plate}"
        );
    }
    let approvals: i64 =
        sqlx::query_scalar("SELECT count(*) FROM checkpoint_approvals WHERE instance_id = ?")
            .bind(second)
            .fetch_one(&game.pool)
            .await
            .unwrap();
    assert_eq!(approvals, 0);
}

#[tokio::test]
async fn completing_a_challenge_pays_once_and_grants_what_the_deck_has() {
    let triangle = json!({
        "checkpoint_mode": "sequential",
        "economy": { "reward_cash": 100, "reward_time_secs": 60 },
        "checkpoints": [
            { "id": "clock", "label": "Public clock", "reward_cash": 10, "verify": { "capture": "photo" } },
            { "id": "bridge", "label": "Footbridge", "verify": { "capture": "video" } },
        ],
        "on_complete": [
            { "type": "draw_cards", "deck": "challenge", "count": 2 },
            { "type": "grant_curse_card" },
            { "type": "send_sms", "body": "Nice work" },
        ],
    });
    let game = start(
        &[
            challenge("triangle", triangle),
            challenge("spare", json!({})),
            curse("slow", 20, json!({})),
        ],
        "UPDATE game_card_types SET starting = 0 WHERE kind = 'challenge'",
    )
    .await;
    let id = game.grant(RED, "triangle").await;

    game.approve(RED, id, Some("bridge")).await.unwrap_err();
    game.approve(RED, id, Some("clock")).await.unwrap();
    game.approve(RED, id, Some("clock")).await.unwrap();
    assert_eq!(
        game.cash(RED).await,
        210,
        "a repeated approval pays nothing"
    );
    game.approve(RED, id, None).await.unwrap_err();

    let done = game.approve(RED, id, Some("bridge")).await.unwrap();
    assert_eq!(game.cash(RED).await, 310);
    assert_eq!(game.balance(RED, "time_secs").await, 60);
    assert_eq!(game.closed(id).await.as_deref(), Some("completed"));
    // Only one challenge was left to draw; the risk-free curse arrives as a reward.
    let mut held = game
        .hand(RED)
        .await
        .into_iter()
        .map(|c| (c.1, c.2))
        .collect::<Vec<_>>();
    held.sort();
    let reward = |key: &str| (key.to_string(), "reward".to_string());
    assert_eq!(held, [reward("slow"), reward("spare")]);
    assert_eq!(
        done.shortfalls,
        [(
            CardGrant::Draw {
                deck: kind("challenge"),
                count: 2
            },
            1
        )]
    );
    assert_eq!(done.deferred.len(), 1, "the Gamemaster handles the text");
    assert_eq!(game.stock("challenge").await, ["discard:1", "held:1"]);

    // A late or repeated approval of a finished card changes nothing.
    game.approve(RED, id, Some("bridge")).await.unwrap();
    assert_eq!(game.cash(RED).await, 310);
    let messages: Vec<String> = sqlx::query_scalar(
        "SELECT message FROM game_card_notices
        WHERE game_id = 1 AND team_id = 1 AND reason = 'triangle' AND acknowledged_at IS NULL",
    )
    .fetch_all(&game.pool)
    .await
    .unwrap();
    assert_eq!(
        messages.len(),
        2,
        "repeated approvals cannot duplicate GM notices"
    );
    assert!(messages.iter().any(|m| m.contains("Nice work")));
    assert!(messages.iter().any(|m| m.contains("1 challenge")));
}

#[tokio::test]
async fn mark_complete_settles_attempts_still_waiting() {
    let steps = json!({
        "checkpoints": [
            { "id": "clock", "label": "Clock", "verify": { "capture": "text" } },
            { "id": "bridge", "label": "Bridge", "verify": { "capture": "text" } },
        ],
    });
    let game = start(
        &[challenge("steps", steps)],
        "UPDATE game_card_types SET starting = 0 WHERE kind = 'challenge'",
    )
    .await;
    let id = game.grant(RED, "steps").await;
    for (step, status) in [("clock", "needs_review"), ("bridge", "pending")] {
        sqlx::query(
            "INSERT INTO submissions (asked_by, game_id, team_id, subject_id, step_id, player_id,
             capture, text_answer, status, next_attempt_at) VALUES ('card', 1, 1, ?, ?, 1, 'text', 'x', ?, 0)",
        )
        .bind(id)
        .bind(step)
        .bind(status)
        .execute(&game.pool)
        .await
        .unwrap();
    }
    // The Gamemaster's queue loses the clock attempt.
    assert!(game.approve(RED, id, Some("clock")).await.unwrap().queue);
    let statuses: Vec<(String, String)> =
        sqlx::query_as("SELECT step_id, status FROM submissions ORDER BY id")
            .fetch_all(&game.pool)
            .await
            .unwrap();
    assert_eq!(
        statuses,
        [
            ("clock".into(), "cancelled".into()),
            ("bridge".into(), "pending".into())
        ]
    );
    let by: (String, Option<i64>) = sqlx::query_as(
        "SELECT approved_by, submission_id FROM checkpoint_approvals WHERE checkpoint_id = 'clock'",
    )
    .fetch_one(&game.pool)
    .await
    .unwrap();
    assert_eq!(by, ("gm".into(), None));
    // Removing the card cancels the bridge attempt, and the queue loses it too.
    game.sql("UPDATE submissions SET status = 'needs_review' WHERE step_id = 'bridge'")
        .await;
    let removed = game.act("gm", RED, Action::Remove { instance_id: id }).await.unwrap();
    assert!(removed.queue);
}

#[tokio::test]
async fn curse_purchases_check_the_price_and_can_backfire() {
    let slow = json!({ "copies": 2, "effects": [{ "type": "lethargy", "duration_secs": 300 }] });
    let game = start(
        &[
            curse("slow", 20, slow),
            curse("safe", 20, json!({ "can_backfire": false })),
        ],
        "UPDATE game_card_types SET odds_json = json_set(odds_json, '$.steps', json('[{\"spend\":50,\"rarity\":20,\"backfire\":1},{\"spend\":300,\"rarity\":20,\"backfire\":1}]')) WHERE kind = 'curse'",
    )
    .await;
    game.refused("red", RED, game.buy(RED, 40).await, "minimum")
        .await;
    game.refused("red", RED, game.buy(RED, 250).await, "Not enough cash")
        .await;
    game.sql("UPDATE team_ledger SET delta = 400 WHERE team_id = 1 AND currency = 'cash'").await;
    game.refused("red", RED, game.buy(RED, 301).await, "most you can spend")
        .await;
    game.sql("UPDATE team_ledger SET delta = 200 WHERE team_id = 1 AND currency = 'cash'").await;

    // Every purchase backfires, and only `slow` can hit a Hunter.
    let changes = game.act("red", RED, game.buy(RED, 60).await).await.unwrap();
    assert_eq!(game.cash(RED).await, 140);
    let (id, key, via, location) = game.hand(RED).await.remove(0);
    assert_eq!(
        (key.as_str(), via.as_str(), location.as_str()),
        ("slow", "backfire", "active")
    );
    assert_eq!(changes.backfires, [id]);
    let effect: (i64, i64, String) = sqlx::query_as(
        "SELECT target_team_id, duration_secs, status FROM timed_effects WHERE card_instance_id = ?",
    )
    .bind(id)
    .fetch_one(&game.pool)
    .await
    .unwrap();
    assert_eq!(effect, (RED, 300, "active".into()));

    // When the effect ends, its copy goes to the discard pile.
    game.sql("UPDATE timed_effects SET status = 'expired', ended_at = 400")
        .await;
    assert_eq!(game.closed(id).await.as_deref(), Some("expired"));
    assert_eq!(game.stock("curse").await, ["deck:2", "discard:1"]);

    // The Hunted can't be hit by `slow` and `safe` never backfires, so Blue's
    // purchases are ordinary draws.
    for _ in 0..2 {
        game.act("blue", BLUE, game.buy(BLUE, 50).await)
            .await
            .unwrap();
    }
    assert!(game
        .hand(BLUE)
        .await
        .iter()
        .all(|c| c.2 == "shop" && c.3 == "held"));
    assert_eq!(game.cash(BLUE).await, 100);
}

#[tokio::test]
async fn power_ups_never_run_out_but_respect_role_cash_and_limit() {
    let radar = json!({ "used_by": "hunter", "economy": { "cost_cash": 70 } });
    let game = start(
        &[card("radar", "powerup", radar)],
        "UPDATE game_card_types SET hand_limit = 2 WHERE kind = 'powerup'",
    )
    .await;
    let game_card_id = game.id_of("radar").await;
    for _ in 0..2 {
        game.act("red", RED, Action::Buy { game_card_id })
            .await
            .unwrap();
    }
    assert_eq!(game.keys(RED).await, ["radar", "radar"]);
    assert_eq!(game.cash(RED).await, 60);
    game.refused("red", RED, Action::Buy { game_card_id }, "Hand limit")
        .await;
    game.refused(
        "blue",
        BLUE,
        Action::Buy { game_card_id },
        "cannot buy",
    )
    .await;
    game.sql("UPDATE team_ledger SET delta = 50 WHERE team_id = 3")
        .await;
    game.refused(
        "green",
        GREEN,
        Action::Buy { game_card_id },
        "Not enough cash",
    )
    .await;
}

#[tokio::test]
async fn a_claim_locks_the_other_hunters_by_the_decided_rules() {
    let game = start(
        &[challenge("held", json!({})), challenge("spare", json!({}))],
        "UPDATE game_card_types SET starting = 0 WHERE kind = 'challenge'",
    )
    .await;
    game.grant(RED, "held").await;
    // Red claims. Blue and Green hold nothing, so the first of them to be
    // locked draws the spare and must do it. Then nothing is left to draw,
    // so the other isn't locked.
    game.handoff(RED).await;
    assert_eq!(game.lock(RED).await, None, "the claimer is never locked");
    let mut locked = Vec::new();
    for team in [BLUE, GREEN] {
        match (game.lock(team).await, game.hand(team).await.as_slice()) {
            (None, []) => {}
            (Some(Lock::Picked(id)), [(held, key, via, _)]) if id == *held => {
                assert_eq!((key.as_str(), via.as_str()), ("spare", "draw"));
                locked.push(team);
            }
            other => panic!("team {team}: {other:?}"),
        }
    }
    assert_eq!(locked.len(), 1);

    // Blue claims: Red has a challenge, so it has to pick one. An open lock stays as it is.
    game.handoff(BLUE).await;
    assert_eq!(game.lock(RED).await, Some(Lock::Pending));
    game.handoff(GREEN).await;
    let locks: i64 = sqlx::query_scalar("SELECT count(*) FROM team_challenge_locks")
        .fetch_one(&game.pool)
        .await
        .unwrap();
    assert_eq!(locks, 2, "a new claim never stacks a second lock");
}

#[tokio::test]
async fn a_lock_survives_until_its_challenge_is_done() {
    let game = start(
        &[
            challenge("a", json!({})),
            challenge("b", json!({})),
            challenge("c", json!({})),
        ],
        "UPDATE game_card_types SET starting = 0 WHERE kind = 'challenge'",
    )
    .await;
    let a = game.grant(RED, "a").await;
    let b = game.grant(RED, "b").await;
    game.grant(RED, "c").await;
    game.handoff(BLUE).await;

    // A pending pick can't be dodged by throwing cards away.
    game.refused(
        "red",
        RED,
        Action::Discard { instance_id: a },
        "Pick a mandatory challenge",
    )
    .await;
    game.act("red", RED, game.pick(RED, b).await)
        .await
        .unwrap();
    game.refused(
        "red",
        RED,
        game.pick(RED, a).await,
        "already locked one in",
    )
    .await;
    game.refused(
        "red",
        RED,
        Action::Discard { instance_id: b },
        "Mandatory challenge",
    )
    .await;

    // The GM removing the picked card re-opens the pick.
    game.act("gm", RED, Action::Remove { instance_id: b })
        .await
        .unwrap();
    assert_eq!(game.lock(RED).await, Some(Lock::Pending));

    // Any other challenge still pays, but leaves the pick open.
    game.approve(RED, a, None).await.unwrap();
    assert_eq!(game.lock(RED).await, Some(Lock::Pending));
    assert_eq!(game.keys(RED).await, ["c"]);
    let c = game.hand(RED).await[0].0;
    game.act("red", RED, game.pick(RED, c).await)
        .await
        .unwrap();
    game.approve(RED, c, None).await.unwrap();
    assert_eq!(game.lock(RED).await, None);
    let kept: Option<i64> = sqlx::query_scalar("SELECT instance_id FROM team_challenge_locks WHERE team_id = 1")
        .fetch_one(&game.pool)
        .await
        .unwrap();
    assert_eq!(kept, Some(c), "a finished lock still says what was done");
    let d = game.grant(RED, "a").await;
    game.refused("red", RED, game.pick(RED, d).await, "doesn't owe")
        .await;
}

/// Every curse a reward draws backfires, and is a blocker that takes the place
/// of a challenge.
const ALL_BACKFIRE: &str = "UPDATE game_card_types SET starting = 0 WHERE kind = 'challenge';
         UPDATE game_card_types SET odds_json = json_set(odds_json, '$.steps', json('[{\"spend\":50,\"rarity\":20,\"backfire\":1},{\"spend\":300,\"rarity\":20,\"backfire\":1}]')) WHERE kind = 'curse'";

fn blocker(id: &str) -> Value {
    curse(
        id,
        40,
        json!({"targeting": {"target": "any_team"},
            "effects": [{"type": "replace_hand_card_blocker", "remove_cost_cash": 50}]}),
    )
}

#[tokio::test]
async fn a_backfired_reward_never_takes_the_challenge_that_earned_it() {
    let reward = json!([{"type": "grant_curse_card", "risk_free": false}]);
    let steps = json!({"checkpoints": [
        {"id": "first", "label": "First", "verify": {"capture": "photo"}},
        {"id": "last", "label": "Last", "verify": {"capture": "photo", "choice": {"prompt": "Which?", "options": [
            {"id": "risk", "label": "Took the risk", "criteria": "", "on_choose": reward},
            {"id": "safe", "label": "Played safe", "criteria": ""}]}}},
    ]});
    let whole = json!({ "on_complete": reward });
    // Paid for the whole card, or for its last step.
    for (risky, checkpoints) in [(whole, vec![None]), (steps, vec![Some("first"), Some("last")])] {
        let game = start(
            &[challenge("risky", risky), challenge("spare", json!({})), blocker("take-this")],
            ALL_BACKFIRE,
        )
        .await;
        let risky = game.grant(RED, "risky").await;
        game.handoff(BLUE).await;
        let green = game.hand(GREEN).await[0].0;
        game.act("gm", GREEN, Action::Remove { instance_id: green }).await.unwrap();

        // The curse takes a challenge slot, but not the card just finished. Red
        // still owed a pick, so it draws what it has to do instead.
        for checkpoint in checkpoints {
            let option = (checkpoint == Some("last")).then_some("risk");
            let approve = Action::Approve {
                instance_id: risky,
                checkpoint: checkpoint.map(Into::into),
                checkpoint_option: option.map(Into::into),
                completion_option: None,
            };
            game.act("gm", RED, approve).await.unwrap();
        }
        assert_eq!(game.closed(risky).await.as_deref(), Some("completed"));
        let mut hand = game.hand(RED).await;
        hand.sort_by(|a, b| a.1.cmp(&b.1));
        assert_eq!(hand.iter().map(|c| c.1.as_str()).collect::<Vec<_>>(), ["spare", "take-this"]);
        assert_eq!(game.lock(RED).await, Some(Lock::Picked(hand[0].0)));
    }
}

#[tokio::test]
async fn a_team_that_loses_its_last_challenge_to_a_reward_picks_from_what_else_it_pays() {
    let risky = json!({"on_complete": [
        {"type": "grant_curse_card", "risk_free": false},
        {"type": "draw_cards", "deck": "challenge", "count": 1},
    ]});
    // With another in hand for the blocker to take, and without.
    for other in [false, true] {
        let game = start(
            &[
                challenge("risky", risky.clone()),
                challenge("other", json!({})),
                challenge("spare", json!({"copies": 4})),
                blocker("take-this"),
            ],
            ALL_BACKFIRE,
        )
        .await;
        let risky = game.grant(RED, "risky").await;
        if other {
            game.grant(RED, "other").await;
        }
        game.handoff(BLUE).await;
        game.approve(RED, risky, None).await.unwrap();
        // One challenge, the reward, and Red still chooses.
        let challenges = game.hand(RED).await.into_iter().filter(|c| c.1 != "take-this");
        assert_eq!(challenges.count(), 1);
        assert_eq!(game.lock(RED).await, Some(Lock::Pending));
    }
}

#[tokio::test]
async fn a_pick_held_up_on_its_way_never_answers_a_later_handoff() {
    let game = start(
        &[challenge("a", json!({})), challenge("b", json!({}))],
        "UPDATE game_card_types SET starting = 0 WHERE kind = 'challenge'",
    )
    .await;
    let a = game.grant(RED, "a").await;
    let b = game.grant(RED, "b").await;
    game.handoff(BLUE).await;
    let held_up = game.pick(RED, a).await;
    game.act("red", RED, game.pick(RED, b).await).await.unwrap();
    game.approve(RED, b, None).await.unwrap();
    game.handoff(GREEN).await;
    game.refused("red", RED, held_up, "changed hands since").await;
    assert_eq!(game.lock(RED).await, Some(Lock::Pending));
}

#[tokio::test]
async fn a_team_that_finishes_its_last_challenge_before_picking_draws_another_or_is_let_off() {
    const NO_DEAL: &str = "UPDATE game_card_types SET starting = 0 WHERE kind = 'challenge'";
    let game = start(&[challenge("a", json!({})), challenge("b", json!({}))], NO_DEAL).await;
    let a = game.grant(RED, "a").await;
    game.handoff(BLUE).await;
    // Green, with nothing to pick from, drew the other one.
    let b = game.hand(GREEN).await[0].0;
    game.approve(GREEN, b, None).await.unwrap();
    assert_eq!(game.lock(GREEN).await, None);

    // Red's last one goes. The one it draws is its mandatory challenge, and
    // never the one it has just finished.
    game.approve(RED, a, None).await.unwrap();
    let hand = game.hand(RED).await;
    assert_eq!((hand.len(), hand[0].1.as_str()), (1, "b"));
    assert_eq!(game.lock(RED).await, Some(Lock::Picked(hand[0].0)));

    // With nothing to draw but the card it has finished, it's let off.
    let game = start(&[challenge("a", json!({}))], NO_DEAL).await;
    let a = game.grant(RED, "a").await;
    game.handoff(BLUE).await;
    game.approve(RED, a, None).await.unwrap();
    assert_eq!(game.lock(RED).await, None);
}

#[tokio::test]
async fn discards_cost_the_fee_unless_turned_off() {
    let game = start(
        &[challenge("a", json!({ "copies": 3 }))],
        "UPDATE game_card_types SET starting = 1 WHERE kind = 'challenge'",
    )
    .await;
    let red = game.hand(RED).await[0].0;
    game.act("red", RED, Action::Discard { instance_id: red })
        .await
        .unwrap();
    assert_eq!(game.cash(RED).await, 180);
    assert_eq!(game.stock("challenge").await, ["discard:1", "held:2"]);
    game.sql("UPDATE game_card_types SET discard_fee = -1 WHERE kind = 'challenge'")
        .await;
    let blue = game.hand(BLUE).await[0].0;
    game.refused(
        "blue",
        BLUE,
        Action::Discard { instance_id: blue },
        "disabled",
    )
    .await;
}

#[tokio::test]
async fn a_hand_full_of_curses_it_cant_play_can_be_thrown_away_for_a_fee() {
    // Blue holds The Box, so a curse for the Hunted is no use to it.
    let game = start(
        &[curse("fragile", 50, json!({"copies": 3, "targeting": {"target": "hunted"}}))],
        "UPDATE game_card_types SET hand_limit = 1, discard_fee = 30, odds_json = json_set(odds_json, '$.steps', json('[{\"spend\":50,\"rarity\":20,\"backfire\":0}]')) WHERE kind = 'curse'",
    )
    .await;
    game.act("blue", BLUE, game.buy(BLUE, 50).await).await.unwrap();
    let stuck = game.hand(BLUE).await[0].0;
    game.refused("blue", BLUE, game.buy(BLUE, 50).await, "limit").await;
    assert_eq!(game.table(BLUE).await.discard_price(stuck), Some(30));

    game.act("blue", BLUE, Action::Discard { instance_id: stuck }).await.unwrap();
    assert_eq!(game.cash(BLUE).await, 120);
    assert_eq!(game.stock("curse").await, ["deck:2", "discard:1"]);
    game.act("blue", BLUE, game.buy(BLUE, 50).await).await.unwrap();

    // With $70 left it can pay again, but not once the game turns it off.
    game.sql("UPDATE game_card_types SET discard_fee = -1 WHERE kind = 'curse'").await;
    let next = game.hand(BLUE).await[0].0;
    assert_eq!(game.table(BLUE).await.discard_price(next), None);
    game.refused("blue", BLUE, Action::Discard { instance_id: next }, "disabled").await;
    game.sql("UPDATE game_card_types SET discard_fee = 71 WHERE kind = 'curse'").await;
    game.refused("blue", BLUE, Action::Discard { instance_id: next }, "cash").await;
}

#[tokio::test]
async fn a_curse_on_the_team_or_one_it_always_holds_cant_be_thrown_away() {
    let game = start(
        &[
            curse("slow", 20, json!({"effects": [{"type": "lethargy", "duration_secs": 60}]})),
            card("tag", "curse", json!({"standing": true})),
        ],
        "UPDATE game_card_types SET odds_json = json_set(odds_json, '$.steps', json('[{\"spend\":50,\"rarity\":20,\"backfire\":1}]')) WHERE kind = 'curse'",
    )
    .await;
    let changes = game.act("red", RED, game.buy(RED, 50).await).await.unwrap();
    assert_eq!(changes.backfires.len(), 1);
    let table = game.table(RED).await;
    for card in &table.cards {
        let id = card.instance_id;
        assert_eq!(table.discard_price(id), None, "{}", card.face.card().title);
        game.refused("red", RED, Action::Discard { instance_id: id }, "Expected a curse to play").await;
    }
    assert_eq!(table.cards.len(), 2);
}

#[tokio::test]
async fn every_action_checks_the_game_the_caller_and_the_card() {
    let game = start(
        &[challenge("a", json!({ "copies": 3 }))],
        "UPDATE game_card_types SET starting = 1 WHERE kind = 'challenge'",
    )
    .await;
    let blue = game.hand(BLUE).await[0].0;
    game.refused("blue", RED, Action::Draw(kind("challenge")), "Unauthorized")
        .await;
    game.refused("nobody", RED, Action::Draw(kind("challenge")), "Unauthorized")
        .await;
    game.refused(
        "red",
        RED,
        Action::Remove { instance_id: blue },
        "Unauthorized",
    )
    .await;
    game.refused("gm", RED, Action::Draw(kind("challenge")), "Unauthorized").await;
    game.refused(
        "red",
        RED,
        Action::Discard { instance_id: blue },
        "not found",
    )
    .await;
    game.sql("UPDATE auth_sessions SET created_at = 0 WHERE token = 'red'")
        .await;
    game.refused("red", RED, Action::Draw(kind("challenge")), "Unauthorized").await;
    game.sql("UPDATE game_sessions SET status = 'paused'").await;
    game.refused(
        "blue",
        BLUE,
        Action::Discard { instance_id: blue },
        "running",
    )
    .await;
    assert_eq!(game.cash(BLUE).await, 200);
}

#[tokio::test]
async fn teammates_tapping_together_cannot_overdraw_stock_cash_or_rewards() {
    let paid = json!({ "copies": 2, "economy": { "reward_cash": 50 } });
    let radar = json!({ "used_by": "any", "economy": { "cost_cash": 150 } });
    let game = start(
        &[
            challenge("a", json!({ "copies": 3 })),
            challenge("paid", paid),
            card("radar", "powerup", radar),
        ],
        "UPDATE game_card_types SET starting = 0, hand_limit = 1 WHERE kind = 'challenge'",
    )
    .await;
    let (one, two) = tokio::join!(
        game.act("red", RED, Action::Draw(kind("challenge"))),
        game.act("red2", RED, Action::Draw(kind("challenge")))
    );
    assert!(one.is_ok() != two.is_ok(), "{one:?} {two:?}");
    assert_eq!(game.hand(RED).await.len(), 1);

    let game_card_id = game.id_of("radar").await;
    let (one, two) = tokio::join!(
        game.act("red", RED, Action::Buy { game_card_id }),
        game.act("red2", RED, Action::Buy { game_card_id }),
    );
    assert!(one.is_ok() != two.is_ok(), "{one:?} {two:?}");
    assert_eq!(game.cash(RED).await, 50);

    let paid = game.grant(BLUE, "paid").await;
    let (one, two) = tokio::join!(
        game.approve(BLUE, paid, None),
        game.approve(BLUE, paid, None)
    );
    one.unwrap();
    two.unwrap();
    assert_eq!(game.cash(BLUE).await, 250, "the reward is paid once");
}

impl Game {
    async fn table(&self, team: i64) -> card_studio::card_table::TableState {
        let mut conn = self.pool.acquire().await.unwrap();
        let session = Session::load(&self.rules, &mut conn, 1).await.unwrap();
        table(&mut conn, &session, team).await.unwrap()
    }

    async fn preview(&self, team: i64) -> Option<card_studio::rules::OddsBands> {
        let mut conn = self.pool.acquire().await.unwrap();
        let session = Session::load(&self.rules, &mut conn, 1).await.unwrap();
        let quote = mystery_preview(&mut conn, &session, team, kind("curse"), 60).await.unwrap();
        assert_eq!(quote.spend, 60, "a quote names the spend it priced");
        quote.odds
    }
}

#[tokio::test]
async fn a_table_shows_only_the_team_its_own_cards_without_gm_notes() {
    use card_studio::card_table::{AcquiredVia, CheckpointState, Countdown, SealKind};
    let secret = |id: &str| json!({ "id": id, "label": id, "verify": { "capture": "photo", "gm_notes": "secret" } });
    let hunt = json!({
        "verify": { "gm_notes": "secret" },
        "checkpoints": [secret("one"), secret("two")],
    });
    let slow = json!({ "effects": [{ "type": "lethargy", "duration_secs": 300 }] });
    let radar = json!({ "used_by": "hunter", "economy": { "cost_cash": 70 } });
    let game = start(
        &[
            challenge("hunt", hunt),
            challenge("spare", json!({ "copies": 2 })),
            curse("slow", 20, slow),
            card("radar", "powerup", radar),
        ],
        "UPDATE game_card_types SET starting = 0 WHERE kind = 'challenge';
         UPDATE game_card_types SET odds_json = json_set(odds_json, '$.steps', json('[{\"spend\":50,\"rarity\":20,\"backfire\":1},{\"spend\":300,\"rarity\":20,\"backfire\":1}]')) WHERE kind = 'curse'",
    )
    .await;
    let hunt = game.grant(RED, "hunt").await;
    game.approve(RED, hunt, Some("one")).await.unwrap();
    game.act("red", RED, game.buy(RED, 60).await).await.unwrap();

    let red = game.table(RED).await;
    let blue = game.table(BLUE).await;
    assert_eq!(red.revision, blue.revision, "the revision is game-wide");
    assert_eq!(red.ids().len(), 2);
    assert!(blue.cards.is_empty(), "Blue never sees Red's cards");

    let card = red.card(hunt).unwrap();
    assert_eq!(card.acquired_via, AcquiredVia::Gm);
    assert_eq!(card.status.checkpoint("one"), CheckpointState::Approved);
    assert_eq!(card.status.checkpoint("two"), CheckpointState::Open);
    let json = serde_json::to_string(&red).unwrap();
    assert!(!json.contains("secret"), "GM notes stay on the server");
    let notes = definitions(&mut game.pool.acquire().await.unwrap(), 1, RED)
        .await
        .unwrap();
    assert_eq!(
        notes[&hunt].checkpoints[0].verify.gm_notes.as_deref(),
        Some("secret")
    );

    // The backfire carries its running clock as a seal.
    let backfire = red.cards.iter().find(|c| c.instance_id != hunt).unwrap();
    assert_eq!(backfire.acquired_via, AcquiredVia::Backfire);
    let seal = backfire.status.seal.clone().unwrap();
    assert_eq!(seal.kind, SealKind::Hostile);
    assert!(matches!(seal.countdown, Countdown::Running { .. }));

    // Piles count what's left to draw for everyone, and only the holder's hand.
    assert_eq!((red.supply(kind("challenge")).left.unwrap(), red.supply(kind("challenge")).held), (2, 1));
    assert_eq!((blue.supply(kind("challenge")).left.unwrap(), blue.supply(kind("challenge")).held), (2, 0));
    assert_eq!(red.supply(kind("curse")).left.unwrap(), 0, "the only curse is active on Red");

    // Offers follow the team's role, by snapshot row ID.
    let radar = game.id_of("radar").await.to_string();
    assert_eq!(red.supply(kind("powerup")).offers.len(), 1);
    assert_eq!(red.supply(kind("powerup")).offers[0].card_id, radar);
    assert_eq!(red.supply(kind("powerup")).offers[0].price, 70);
    assert!(blue.supply(kind("powerup")).offers.is_empty(), "radar is for Hunters");

    // A claim locks Green, which has to draw and pick; Red now holds The Box.
    game.handoff(RED).await;
    game.sql("UPDATE game_sessions SET hunted_team_id = 1")
        .await;
    let green = game.table(GREEN).await;
    let picked = green.cards[0].instance_id;
    assert_eq!(
        green.claim_lock.and_then(|lock| lock.instance_id),
        Some(picked)
    );
    assert!(game.table(RED).await.supply(kind("powerup")).offers.is_empty());
}

#[tokio::test]
async fn the_shop_preview_reads_the_live_curse_pile() {
    let game = start(
        &[
            curse("slow", 20, json!({ "copies": 1, "effects": [{"type": "lethargy", "duration_secs": 60}] })),
            curse("safe", 90, json!({ "can_backfire": false })),
        ],
        "UPDATE game_card_types SET odds_json = json_set(odds_json, '$.steps', json('[{\"spend\":50,\"rarity\":20,\"backfire\":1},{\"spend\":300,\"rarity\":20,\"backfire\":1}]')) WHERE kind = 'curse'",
    )
    .await;
    use card_studio::rules::RiskBand;
    // Only `slow` can backfire, and only on a Hunter. Blue isn't told.
    assert_eq!(game.preview(RED).await.unwrap().risk, RiskBand::VeryHigh);
    assert_eq!(game.preview(BLUE).await, game.preview(RED).await);

    // Once `slow` is out of the deck, nothing left can backfire on anyone. The
    // shop still says it might, and the draw gives a card as usual.
    let first = game.act("red", RED, game.buy(RED, 60).await).await.unwrap();
    assert_eq!(first.backfires.len(), 1);
    assert_eq!(game.preview(BLUE).await.unwrap().risk, RiskBand::VeryHigh);
    let last = game.act("blue", BLUE, game.buy(BLUE, 60).await).await.unwrap();
    assert!(last.backfires.is_empty());
    assert_eq!(game.keys(BLUE).await, ["safe"]);
    assert_eq!(game.preview(GREEN).await, None, "no curse left to draw");
}

#[tokio::test]
async fn the_grant_picker_counts_only_what_a_grant_can_take() {
    let game = start(
        &[
            challenge("a", json!({ "copies": 1 })),
            challenge("b", json!({ "copies": 1 })),
        ],
        "UPDATE game_card_types SET starting = 0 WHERE kind = 'challenge'",
    )
    .await;
    let available = || async {
        let mut conn = game.pool.acquire().await.unwrap();
        game_cards(&mut conn, 1)
            .await
            .unwrap()
            .into_iter()
            .map(|c| (c.card.id, c.available))
            .collect::<Vec<_>>()
    };
    let a = game.grant(RED, "a").await;
    game.act("red", RED, Action::Discard { instance_id: a })
        .await
        .unwrap();
    // `a` is in the discard pile while `b` is still in the deck, so a grant
    // can't reach it yet.
    assert_eq!(available().await, [("a".into(), 0), ("b".into(), 1)]);
    game.refused(
        "gm",
        BLUE,
        Action::Grant {
            game_card_id: game.id_of("a").await,
        },
        "No copy",
    )
    .await;
    // Once the deck is out, the next grant reshuffles the discard pile.
    game.grant(BLUE, "b").await;
    assert_eq!(available().await, [("a".into(), 1), ("b".into(), 0)]);
    game.grant(BLUE, "a").await;
}

#[tokio::test]
async fn only_occupied_teams_receive_deals_and_handoff_draws() {
    let game = start(
        &[challenge("a", json!({"copies": 7}))],
        "INSERT INTO teams(id, game_id, team_name) VALUES (4, 1, 'Empty');
         UPDATE players SET number_confirmed = 0 WHERE team_id = 3;
         UPDATE game_card_types SET starting = 3 WHERE kind = 'challenge'",
    )
    .await;
    assert_eq!(game.hand(RED).await.len(), 3);
    assert_eq!(game.hand(BLUE).await.len(), 3);
    game.handoff(RED).await;
    for team in [GREEN, 4] {
        assert!(game.hand(team).await.is_empty());
        assert_eq!(game.lock(team).await, None);
    }
    game.sql("UPDATE players SET number_confirmed = 1 WHERE team_id = 3")
        .await;
    game.act("green", GREEN, Action::Draw(kind("challenge"))).await.unwrap();
    assert_eq!(game.hand(GREEN).await.len(), 1);
}

#[tokio::test]
async fn quotes_survive_private_writes_but_never_a_stock_or_role_change() {
    let game = start(
        &[
            curse(
                "mixed",
                30,
                json!({"copies":3,"targeting":{"target":"any_team"}}),
            ),
            card(
                "radar",
                "powerup",
                json!({"used_by":"hunter","economy":{"cost_cash":5}}),
            ),
        ],
        "",
    )
    .await;
    let red = game.buy(RED, 53).await;
    let blue = game.buy(BLUE, 53).await;
    assert_eq!(game.preview(RED).await, game.preview(BLUE).await);
    game.act(
        "green",
        GREEN,
        Action::Buy {
            game_card_id: game.id_of("radar").await,
        },
    )
    .await
    .unwrap();
    game.act("red", RED, red).await.unwrap();
    assert_eq!(game.cash(RED).await, 147);
    game.refused("blue", BLUE, blue, "shop changed").await;
    let blue = game.buy(BLUE, 53).await;
    game.sql("UPDATE game_sessions SET hunted_team_id = 1")
        .await;
    game.refused("blue", BLUE, blue, "shop changed").await;
    game.refused("blue", BLUE, game.buy(RED, 53).await, "shop changed")
        .await;
    assert_eq!(game.cash(BLUE).await, 200);
    assert!(game.hand(BLUE).await.is_empty());
}

#[tokio::test]
async fn handoff_settles_box_movement_and_its_cooldown_but_not_proof_requests() {
    let game = start(&[
        curse("speed", 30, json!({"channel":"box_movement","targeting":{"target":"hunted"},
            "effects":[{"type":"box_speed_limit","max_speed_mps":2,"duration_secs":120,"window_secs":5}]})),
        curse("proof", 30, json!({"channel":"task_prompt","verify":{"capture":"photo"},
            "targeting":{"target":"hunter","deadline_secs":90}})),
    ],"UPDATE game_card_types SET odds_json = json_set(odds_json, '$.steps', json('[{\"spend\":50,\"rarity\":20,\"backfire\":1},{\"spend\":300,\"rarity\":20,\"backfire\":1}]')) WHERE kind = 'curse';
       INSERT INTO game_curse_channels(game_id,channel_key,name,description,color,applies_to,max_active,cooldown_secs,clears_on_handoff)
       VALUES (1,'box_movement','Movement','','red','hunted',1,60,1);
       INSERT INTO timed_effects(game_id,kind,effect_type,label,channel_key,duration_secs,remaining_secs)
       VALUES(1,'channel_cooldown','cooldown','Cooldown','box_movement',60,60)").await;
    game.act("blue", BLUE, game.buy(BLUE, 50).await)
        .await
        .unwrap();
    game.act("red", RED, game.buy(RED, 50).await).await.unwrap();
    // Each backfire works on its buyer: The Box enforces the speed limit,
    // and the proof request waits for Red to see it.
    let active: Vec<(String, String, i64, bool)> = sqlx::query_as(
        "SELECT label, effect_type, duration_secs, awaiting_notice FROM timed_effects
         WHERE status = 'active' AND kind = 'curse' ORDER BY id",
    )
    .fetch_all(&game.pool)
    .await
    .unwrap();
    assert_eq!(
        active,
        [
            ("speed".to_owned(), "box_speed_limit".to_owned(), 120, false),
            ("proof".to_owned(), "deadline".to_owned(), 90, true),
        ]
    );
    game.handoff(RED).await;
    let active: Vec<(String, i64)> =
        sqlx::query_as("SELECT label,duration_secs FROM timed_effects WHERE status='active'")
            .fetch_all(&game.pool)
            .await
            .unwrap();
    assert_eq!(active, [("proof".to_owned(), 90)]);
    assert!(game.hand(BLUE).await.is_empty());
    assert_eq!(game.stock("curse").await, ["active:1", "discard:1"]);
}

#[tokio::test]
async fn neither_draws_nor_offers_serialize_verification_or_script_data() {
    let secret = json!({"verify":{"capture":"gps","gps_rule":{"lat":-33.8688,"lon":151.2093,"radius_m":60},
        "context":"secret","checks":[{"id":"a","question":"secret?"}]},
        "on_complete":[{"type":"send_sms","body":"secret"},{"type":"custom","handler":"secret"}],
        "effects":[{"type":"custom","handler":"secret","params":{"secret":1}}],
        "economy":{"cost_cash":5}});
    let game = start(
        &[
            challenge("riddle", secret.clone()),
            card("offer", "powerup", {
                let mut offer = secret;
                offer["used_by"] = "any".into();
                offer
            }),
        ],
        "UPDATE game_card_types SET starting = 0 WHERE kind = 'challenge'",
    )
    .await;
    game.grant(RED, "riddle").await;
    let table = game.table(RED).await;
    assert_eq!(table.supply(kind("powerup")).offers.len(), 1);
    let wire = serde_json::to_string(&table).unwrap();
    for private in [
        "secret",
        "33.8688",
        "151.2093",
        "gps_rule",
        "checks",
        "handler",
        "on_complete",
        "vars",
    ] {
        assert!(!wire.contains(private), "{private} leaked");
    }
    assert!(wire.contains("Location"));
}

mod play_tests;

mod standing_tests;
