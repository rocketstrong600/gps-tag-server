//! The Decision worker against a real SQLite file and a stub Gemini API on a
//! local port: what it sends, how it rules, and what an approval pays out.
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use flow::gps::Position;
use serde_json::{json, Value};
use sqlx::{
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions},
    SqlitePool,
};

use super::{
    cards::{queued, Changes},
    test_proof::TestProof,
    gps_tag::GpsTag,
};
use card_studio::model::CardReview;
use proof::{
    decision::CheckOutcome,
    model::GmRuling,
    server::{
        review, submissions,
        worker::{self, Job, Ruling},
        Config, Settle,
    },
};

const NOW: i64 = 1_800_000_000;
const PHOTO: i64 = 1;
const STEPS: i64 = 2;
const SPOT: i64 = 3;
const NEAR_BOX: i64 = 4;
const TRANSPORT: i64 = 5;
const PLAIN: i64 = 6;
const BOX_PHOTO: i64 = 7;
const JPEG: &[u8] = b"\xff\xd8\xff\xe0 a photo of a statue";

/// The stub's replies, in order, and everything it was sent.
#[derive(Default)]
struct Stub {
    replies: VecDeque<(u16, Value)>,
    requests: Vec<(HeaderMap, Value)>,
    uploaded: usize,
    deleted: Vec<String>,
    base: String,
}

type Shared = Arc<Mutex<Stub>>;

async fn decisions(
    State(stub): State<Shared>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let mut stub = stub.lock().unwrap();
    stub.requests.push((headers, body));
    let (status, reply) = stub.replies.pop_front().unwrap_or((500, json!({})));
    (StatusCode::from_u16(status).unwrap(), Json(reply)).into_response()
}

async fn start_upload(State(stub): State<Shared>, headers: HeaderMap) -> Response {
    let stub = stub.lock().unwrap();
    assert_eq!(headers["x-goog-upload-command"], "start");
    assert_eq!(headers["x-goog-api-key"], "test-key");
    let url = format!("{}/upload-session", stub.base);
    ([("x-goog-upload-url", url)], "{}").into_response()
}

async fn finish_upload(State(stub): State<Shared>, body: axum::body::Bytes) -> Json<Value> {
    stub.lock().unwrap().uploaded = body.len();
    Json(
        json!({ "file": { "name": "files/clip", "uri": "https://files.test/clip", "state": "PROCESSING" } }),
    )
}

async fn file_state() -> Json<Value> {
    Json(json!({ "name": "files/clip", "uri": "https://files.test/clip", "state": "ACTIVE" }))
}

async fn delete_file(State(stub): State<Shared>) -> StatusCode {
    stub.lock().unwrap().deleted.push("files/clip".into());
    StatusCode::OK
}

async fn stub() -> (Shared, String) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let shared: Shared = Arc::new(Mutex::new(Stub {
        base: base.clone(),
        ..Stub::default()
    }));
    let app = Router::new()
        .route("/v1beta/decisions", post(decisions))
        .route("/upload/v1beta/files", post(start_upload))
        .route("/upload-session", post(finish_upload))
        .route("/v1beta/files/clip", get(file_state).delete(delete_file))
        .layer(axum::extract::DefaultBodyLimit::disable())
        .with_state(shared.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (shared, base)
}

struct Game {
    rules: GpsTag,
    pool: SqlitePool,
    dir: PathBuf,
    tests: TestProof,
    stub: Shared,
    client: reqwest::Client,
}

impl Drop for Game {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn challenge(id: &str, extra: Value) -> String {
    let mut card =
        json!({ "id": id, "kind": "challenge", "template": "t", "title": id, "body": "" });
    card.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    card.to_string()
}

fn statue_check() -> Value {
    json!({ "id": "statue", "question": "Is there a {{thing}} in the photo?" })
}

async fn game() -> Game {
    crate::card_packs::install_card_game();
    let dir = std::env::temp_dir().join(format!("gps-ai-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(dir.join("uploads/1")).unwrap();
    let pool = SqlitePoolOptions::new()
        .max_connections(4)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(dir.join("game.db"))
                .create_if_missing(true)
                .journal_mode(SqliteJournalMode::Wal)
                .busy_timeout(Duration::from_secs(5)),
        )
        .await
        .unwrap();
    crate::server::tables::migrate(&mut *pool.acquire().await.unwrap()).await.unwrap();
    sqlx::raw_sql(
        "INSERT INTO game_sessions (id, game_name, is_active, status, spectator_code, claim_code, time_zone)
            VALUES (1, 'Test', 1, 'running', 's', 'c', 'Australia/Brisbane');
         INSERT INTO teams (id, game_id, team_name) VALUES (1,1,'Red'), (2,1,'Blue');
         UPDATE game_sessions SET hunted_team_id = 2;
         INSERT INTO players (id, game_id, team_id, player_name, phone_number, pin, number_confirmed, confirmation_code)
            VALUES (1,1,1,'Alex','1','x',1,'');
         INSERT INTO auth_sessions (token, player_id, created_at) VALUES ('red', 1, 1799999000);",
    )
    .execute(&pool)
    .await
    .unwrap();
    let cards = [
        challenge(
            "photo",
            json!({ "economy": { "reward_cash": 50 },
                    "verify": { "capture": "photo", "allow_appeal": true, "checks": [statue_check()] } }),
        ),
        challenge(
            "steps",
            json!({ "checkpoint_mode": "sequential", "economy": { "reward_cash": 30 }, "checkpoints": [
                { "id": "a", "label": "A", "reward_cash": 5, "verify": { "capture": "text",
                    "context": "Cairns, at {{current_time}}.",
                    "checks": [{ "id": "named", "question": "Does the answer name the lagoon?" }] } },
                { "id": "b", "label": "B", "verify": { "capture": "none", "reviewer": "honor" } },
            ] }),
        ),
        challenge(
            "spot",
            json!({ "verify": { "capture": "gps", "reviewer": "auto_gps",
                "gps_rule": { "lat": -16.9190, "lon": 145.7781, "radius_m": 50.0 } } }),
        ),
        challenge(
            "near-box",
            json!({ "verify": { "capture": "gps", "reviewer": "auto_gps",
                "gps_rule": { "kind": "within_box_m", "radius_m": 100.0 } } }),
        ),
        challenge(
            "transport",
            json!({ "verify": { "capture": "photo", "anti_spoof": false,
                "checks": [{ "id": "team", "question": "Is the team on board?" }],
                "choice": { "prompt": "What are they riding?", "options": [
                    { "id": "ferry", "label": "Ferry", "criteria": "A ferry.",
                      "on_choose": [{ "type": "add_cash", "delta": 100 }] },
                    { "id": "other", "label": "Nothing that counts", "criteria": "Anything else.", "reject": true },
                ] } } }),
        ),
        challenge(
            "plain",
            json!({ "verify": { "capture": "photo", "anti_spoof": false } }),
        ),
        challenge(
            "box-photo",
            json!({ "verify": { "capture": "photo", "anti_spoof": false, "require_gps": true,
                "gps_rule": { "kind": "within_box_m", "radius_m": 150.0 },
                "checks": [{ "id": "box", "question": "Is The Box in the photo?" }] } }),
        ),
    ];
    for (n, card) in cards.iter().enumerate() {
        let id = n as i64 + 1;
        sqlx::query(
            "INSERT INTO game_cards (id, game_id, pack_id, card_key, kind, category, template_key, definition_json)
             VALUES (?, 1, 'test', ?, 'challenge', 'Test', 't', ?)",
        )
        .bind(id)
        .bind(format!("card{id}"))
        .bind(card)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO game_card_copies (id, game_id, game_card_id, kind, location)
             VALUES (?, 1, ?, 'challenge', 'held')",
        )
        .bind(id)
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO game_card_instances (id, game_id, copy_id, team_id, acquired_via, vars_json)
             VALUES (?, 1, ?, 1, 'deal', '{\"thing\":\"statue\"}')",
        )
        .bind(id)
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    }
    let (stub, base) = stub().await;
    let config = Config {
        uploads_dir: dir.join("uploads").display().to_string(),
        decision_model: "gemini-decision-2".into(),
        decision_api_key: Some("test-key".into()),
        decision_api_base: base,
    };
    let rules = GpsTag::offline(&pool).await;
    Game {
        tests: TestProof::new(rules.clone(), &pool, config),
        rules,
        pool,
        dir,
        stub,
        client: reqwest::Client::new(),
    }
}

fn noul(p: f32) -> Value {
    json!({ "type": "noul", "noul": p, "confidence": 0.9 })
}

fn answered(answers: Value) -> (u16, Value) {
    (
        200,
        json!({ "answers": answers, "usage": { "total_input_tokens": 2304 } }),
    )
}

impl Game {
    fn reply(&self, reply: (u16, Value)) {
        self.stub.lock().unwrap().replies.push_back(reply);
    }

    fn sent(&self) -> Vec<(HeaderMap, Value)> {
        self.stub.lock().unwrap().requests.clone()
    }

    async fn photo(&self, instance: i64, bytes: &[u8]) -> i64 {
        let path = format!("1/{}.jpg", uuid::Uuid::new_v4().simple());
        std::fs::write(self.dir.join("uploads").join(&path), bytes).unwrap();
        sqlx::query_scalar(
            "INSERT INTO submissions (asked_by, game_id, team_id, subject_id, step_id, player_id, capture,
                created_at, media_path, mime_type, bytes, width, height, next_attempt_at)
             VALUES ('card', 1, 1, ?, 'default', 1, 'photo', ?, ?, 'image/jpeg', ?, 1600, 1200, ?) RETURNING id",
        )
        .bind(instance)
        .bind(NOW)
        .bind(path)
        .bind(bytes.len() as i64)
        .bind(NOW)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn answer(
        &self,
        instance: i64,
        step: &str,
        text: Option<&str>,
        fix: Option<(f64, f64, f64)>,
    ) -> i64 {
        let capture = match (text, fix) {
            (Some(_), _) => "text",
            (None, Some(_)) => "gps",
            _ => "none",
        };
        sqlx::query_scalar(
            "INSERT INTO submissions (asked_by, game_id, team_id, subject_id, step_id, player_id, capture,
                created_at, text_answer, lat, lon, accuracy_m, located_at, next_attempt_at)
             VALUES ('card', 1, 1, ?, ?, 1, ?, ?, ?, ?, ?, ?, ?, ?) RETURNING id",
        )
        .bind(instance)
        .bind(step)
        .bind(capture)
        .bind(NOW)
        .bind(text)
        .bind(fix.map(|f| f.0))
        .bind(fix.map(|f| f.1))
        .bind(fix.map(|f| f.2))
        .bind(fix.map(|_| NOW))
        .bind(NOW)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn job(&self, id: i64) -> Job {
        Job::load(&self.tests.proof, id).await.unwrap().unwrap()
    }

    async fn ruling(&self, id: i64, box_fix: Option<(Position, i64)>) -> Ruling {
        let job = self.job(id).await;
        worker::rule(&self.client, &self.tests.proof.config, &job, async { box_fix }).await
    }

    async fn decide(&self, id: i64) -> Option<Changes> {
        self.decide_with_box(id, None).await
    }

    async fn decide_with_box(&self, id: i64, box_fix: Option<(Position, i64)>) -> Option<Changes> {
        let job = self.job(id).await;
        let ruling = worker::rule(&self.client, &self.tests.proof.config, &job, async { box_fix }).await;
        let settled = worker::apply(&self.tests.proof, &job, ruling, NOW + 10).await.unwrap();
        settled.map(|settled| self.tests.changed(settled))
    }

    async fn status(&self, id: i64) -> (String, Option<String>, Option<String>, Option<String>) {
        sqlx::query_as(
            "SELECT status, decided_by, reason, last_error FROM submissions WHERE id = ?",
        )
        .bind(id)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn cash(&self) -> i64 {
        sqlx::query_scalar(
            "SELECT COALESCE(SUM(delta), 0) FROM team_ledger WHERE team_id = 1 AND currency = 'cash'",
        )
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn sql(&self, sql: &'static str) {
        sqlx::raw_sql(sql).execute(&self.pool).await.unwrap();
    }
}

#[tokio::test]
async fn a_confident_photo_is_approved_and_paid_like_mark_complete() {
    let game = game().await;
    let id = game.photo(PHOTO, JPEG).await;
    // As a `label_prompt` card's upload stores it.
    game.sql("UPDATE submissions SET label = 'A bronze pelican'")
        .await;
    game.reply(answered(
        json!({ "live-capture": noul(0.97), "statue": noul(0.95) }),
    ));
    let settled = game.decide(id).await.unwrap();
    assert!(settled.changed && settled.scores && !settled.queue);

    // The request: the key in its header, the photo inline at ultra_high, the
    // card's vars filled in, and the live-capture check asked first.
    let sent = game.sent();
    let (headers, body) = &sent[0];
    assert_eq!(headers["x-goog-api-key"], "test-key");
    assert_eq!(body["model"], "gemini-decision-2");
    assert_eq!(body["input"][0]["type"], "image");
    assert_eq!(body["input"][0]["data"], BASE64.encode(JPEG));
    assert_eq!(body["input"][0]["resolution"], "ultra_high");
    // The team's label goes after the task, marked as their own claim.
    let label = body["input"][2]["text"].as_str().unwrap();
    assert!(label.starts_with("The team says") && label.ends_with("\nA bronze pelican"));
    assert_eq!(
        body["questions"]["statue"]["instructions"],
        "Is there a statue in the photo?"
    );
    assert!(body["questions"]["live-capture"].is_object());

    assert_eq!(
        game.status(id).await,
        ("approved".into(), Some("ai".into()), None, None)
    );
    let usage: (String, i64) =
        sqlx::query_as("SELECT decision_model, input_tokens FROM submissions WHERE id = ?")
            .bind(id)
            .fetch_one(&game.pool)
            .await
            .unwrap();
    assert_eq!(usage, ("gemini-decision-2".into(), 2304));
    let answers: Vec<(String, f64, String)> = sqlx::query_as(
        "SELECT question_key, p_yes, outcome FROM decision_answers WHERE submission_id = ? ORDER BY question_key",
    )
    .bind(id)
    .fetch_all(&game.pool)
    .await
    .unwrap();
    assert_eq!(answers.len(), 2);
    assert_eq!(
        (answers[0].0.as_str(), answers[0].2.as_str()),
        ("live-capture", "pass")
    );
    assert_eq!(game.cash().await, 50);
    let closed: Option<String> =
        sqlx::query_scalar("SELECT closed_reason FROM game_card_instances WHERE id = ?")
            .bind(PHOTO)
            .fetch_one(&game.pool)
            .await
            .unwrap();
    assert_eq!(closed.as_deref(), Some("completed"));
    // Settled once: a second pass finds nothing pending.
    assert!(Job::load(&game.tests.proof, id).await.unwrap().is_none());
}

#[tokio::test]
async fn a_confident_fail_is_rejected_with_a_reason_and_can_be_appealed() {
    let game = game().await;
    let id = game.photo(PHOTO, JPEG).await;
    game.reply(answered(
        json!({ "live-capture": noul(0.97), "statue": noul(0.02) }),
    ));
    let settled = game.decide(id).await.unwrap();
    assert!(!settled.queue);
    assert_eq!(
        game.status(id).await,
        (
            "rejected".into(),
            Some("ai".into()),
            Some("Not convinced: Is there a statue in the photo?".into()),
            None
        )
    );
    assert_eq!(game.cash().await, 0);

    let appealed = submissions::record_appeal(&game.tests.proof, "red", 1, 1, id, NOW + 20)
        .await
        .unwrap();
    assert!(appealed.queued);
    assert_eq!(game.status(id).await.0, "appealed");
    let again = submissions::record_appeal(&game.tests.proof, "red", 1, 1, id, NOW + 30).await;
    assert!(again.is_err());
    // The Gamemaster's queue takes it from here; the worker leaves it alone.
    assert!(Job::load(&game.tests.proof, id).await.unwrap().is_none());
}

#[tokio::test]
async fn doubt_blocks_and_refusals_go_to_the_gamemaster() {
    let game = game().await;
    let unsure = game.photo(PHOTO, JPEG).await;
    game.reply(answered(
        json!({ "live-capture": noul(0.97), "statue": noul(0.5) }),
    ));
    assert!(game.decide(unsure).await.unwrap().queue);
    let (status, _, _, note) = game.status(unsure).await;
    assert_eq!(
        (status.as_str(), note.as_deref()),
        ("needs_review", Some("The Decision Model wasn't sure"))
    );
    let rows: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM decision_answers WHERE submission_id = ?")
            .bind(unsure)
            .fetch_one(&game.pool)
            .await
            .unwrap();
    assert_eq!(rows, 2, "a review keeps the answers for the Gamemaster");

    game.sql("UPDATE submissions SET status = 'cancelled', next_attempt_at = NULL")
        .await;
    let blocked = game.photo(PHOTO, JPEG).await;
    game.reply((
        200,
        json!({ "answers": {}, "prompt_feedback": { "block_reason": "image_safety" } }),
    ));
    game.decide(blocked).await.unwrap();
    let note = game.status(blocked).await.3.unwrap();
    assert_eq!(note, "Blocked by the Decision Model: image_safety");

    game.sql("UPDATE submissions SET status = 'cancelled', next_attempt_at = NULL")
        .await;
    let refused = game.photo(PHOTO, JPEG).await;
    game.reply((
        400,
        json!({ "error": { "message": "Unsupported MIME type" } }),
    ));
    game.decide(refused).await.unwrap();
    let note = game.status(refused).await.3.unwrap();
    assert_eq!(
        note,
        "The Decision Model refused the request: HTTP 400: Unsupported MIME type"
    );
}

#[tokio::test]
async fn transient_failures_back_off_then_reach_the_gamemaster() {
    let game = game().await;
    let id = game.photo(PHOTO, JPEG).await;
    let claimed = worker::claim_due(&game.pool, NOW, 3).await.unwrap();
    assert_eq!(claimed, [id]);
    assert!(
        worker::claim_due(&game.pool, NOW, 3).await.unwrap().is_empty(),
        "leased"
    );

    game.reply((503, json!({ "error": { "message": "Overloaded" } })));
    assert!(game.decide(id).await.is_none());
    let (status, at, error): (String, i64, String) =
        sqlx::query_as("SELECT status, next_attempt_at, last_error FROM submissions WHERE id = ?")
            .bind(id)
            .fetch_one(&game.pool)
            .await
            .unwrap();
    assert_eq!(
        (status.as_str(), at, error.as_str()),
        ("pending", NOW + 10 + 15, "HTTP 503: Overloaded")
    );

    // After a restart everything pending is due again at once.
    worker::recover(&game.pool, NOW + 11).await.unwrap();
    assert_eq!(worker::claim_due(&game.pool, NOW + 11, 3).await.unwrap(), [id]);

    game.sql("UPDATE submissions SET attempts = 4").await;
    game.reply((429, json!({})));
    game.decide(id).await.unwrap();
    let (status, _, _, note) = game.status(id).await;
    assert_eq!(status, "needs_review");
    assert!(note
        .unwrap()
        .starts_with("The Decision Model kept failing: HTTP 429"));
}

#[tokio::test]
async fn a_submission_that_wont_load_is_retried_then_reaches_the_gamemaster() {
    let game = game().await;
    let id = game.photo(PHOTO, JPEG).await;
    game.sql("UPDATE game_card_instances SET vars_json = '{\"n\": 1}'").await;
    let mut now = NOW;
    for _ in 1..4 {
        assert_eq!(worker::claim_due(&game.pool, now, 3).await.unwrap(), [id]);
        assert!(Job::load(&game.tests.proof, id).await.is_err());
        assert!(worker::unreadable(&game.tests.proof, id, "bad card", now).await.unwrap().is_none());
        assert_eq!(game.status(id).await.0, "pending");
        now += 15;
    }
    assert_eq!(worker::claim_due(&game.pool, now, 3).await.unwrap(), [id]);
    game.sql("UPDATE game_card_instances SET vars_json = '{}'").await;
    assert!(worker::unreadable(&game.tests.proof, id, "bad card", now).await.unwrap().is_some());
    assert_eq!(game.status(id).await.0, "needs_review");
}

#[tokio::test]
async fn paused_games_wait_and_unconfigured_servers_send_to_review() {
    let game = game().await;
    let id = game.photo(PHOTO, JPEG).await;
    game.sql("UPDATE submissions SET attempts = 1; UPDATE game_sessions SET status = 'paused'")
        .await;
    assert!(worker::claim_due(&game.pool, NOW, 3).await.unwrap().is_empty());
    // Paused while the model was answering: nothing is stored or paid.
    game.reply(answered(
        json!({ "live-capture": noul(0.97), "statue": noul(0.95) }),
    ));
    assert!(game.decide(id).await.is_none());
    let (status, attempts): (String, i64) =
        sqlx::query_as("SELECT status, attempts FROM submissions WHERE id = ?")
            .bind(id)
            .fetch_one(&game.pool)
            .await
            .unwrap();
    assert_eq!((status.as_str(), attempts), ("pending", 0));
    assert_eq!(game.cash().await, 0);
    // An unsure answer waits too, rather than queueing for a paused game.
    game.reply(answered(
        json!({ "live-capture": noul(0.97), "statue": noul(0.5) }),
    ));
    assert!(game.decide(id).await.is_none());
    assert_eq!(game.status(id).await.0, "pending");

    game.sql("UPDATE game_sessions SET status = 'running'")
        .await;
    let mut game = game;
    game.tests.proof.config.decision_api_key = None;
    game.decide(id).await.unwrap();
    assert_eq!(
        game.status(id).await.3.as_deref(),
        Some("No Decision Model is configured")
    );
}

#[tokio::test]
async fn typed_answers_and_honor_steps_complete_a_card() {
    let game = game().await;
    let a = game
        .answer(STEPS, "a", Some("The Esplanade Lagoon"), None)
        .await;
    game.reply(answered(json!({ "named": noul(0.99) })));
    game.decide(a).await.unwrap();
    let (_, body) = &game.sent()[0];
    assert_eq!(
        body["input"][0]["text"],
        "The team's typed answer:\nThe Esplanade Lagoon"
    );
    // The task, so a check can ask about it, then the card's context.
    // 1_800_000_000 is 08:00 UTC, 18:00 in Brisbane.
    assert_eq!(body["input"][1]["text"], "The team's challenge: steps\nThis step: A");
    assert_eq!(body["input"][2]["text"], "Cairns, at 18:00.");
    let approval: (String, Option<i64>) = sqlx::query_as(
        "SELECT approved_by, submission_id FROM checkpoint_approvals WHERE checkpoint_id = 'a'",
    )
    .fetch_one(&game.pool)
    .await
    .unwrap();
    assert_eq!(approval, ("ai".into(), Some(a)));
    assert_eq!(game.cash().await, 5);

    let b = game.answer(STEPS, "b", None, None).await;
    game.decide(b).await.unwrap();
    assert_eq!(game.status(b).await.1.as_deref(), Some("honor"));
    assert_eq!(
        game.cash().await,
        35,
        "the last step pays the card's reward too"
    );
    assert_eq!(game.sent().len(), 1, "honor steps never call the model");
}

#[tokio::test]
async fn gps_rules_judge_the_fix() {
    let game = game().await;
    let lagoon = (-16.9190, 145.7781);
    let north = |m: f64| lagoon.0 + m / 111_195.0;
    let inside = game
        .answer(SPOT, "default", None, Some((north(20.0), lagoon.1, 8.0)))
        .await;
    game.decide(inside).await.unwrap();
    assert_eq!(game.status(inside).await.1.as_deref(), Some("gps"));
    assert_eq!(game.status(inside).await.0, "approved");

    // The same card again, now far off and then too vague to tell.
    game.sql(
        "UPDATE game_card_instances SET closed_at = NULL, closed_reason = NULL WHERE id = 3;
              UPDATE game_card_copies SET location = 'held' WHERE id = 3;
              DELETE FROM submissions WHERE id = 1",
    )
    .await;
    let far = game
        .answer(SPOT, "default", None, Some((north(400.0), lagoon.1, 10.0)))
        .await;
    game.decide(far).await.unwrap();
    let reason = game.status(far).await.2.unwrap();
    assert_eq!(
        reason,
        "You were about 400 m from the spot. Get within 50 m and send again."
    );
    let vague = game
        .answer(SPOT, "default", None, Some((north(30.0), lagoon.1, 120.0)))
        .await;
    game.decide(vague).await.unwrap();
    assert_eq!(game.status(vague).await.0, "needs_review");

    // A card with no rule only wants a location.
    game.sql("UPDATE game_cards SET definition_json = json_remove(definition_json, '$.verify.gps_rule') WHERE id = 3;
              UPDATE submissions SET status = 'cancelled', next_attempt_at = NULL WHERE id = 3")
        .await;
    let anywhere = game
        .answer(
            SPOT,
            "default",
            None,
            Some((north(5_000.0), lagoon.1, 500.0)),
        )
        .await;
    game.decide(anywhere).await.unwrap();
    assert_eq!(game.status(anywhere).await.0, "approved");

    // The Box rule never says how far away The Box is.
    let the_box = Position {
        lat: lagoon.0,
        lon: lagoon.1,
        accuracy_m: 10.0,
    };
    let away = game
        .answer(
            NEAR_BOX,
            "default",
            None,
            Some((north(900.0), lagoon.1, 10.0)),
        )
        .await;
    game.decide_with_box(away, Some((the_box, NOW - 30)))
        .await
        .unwrap();
    assert_eq!(
        game.status(away).await.2.as_deref(),
        Some("You weren't within 100 m of The Box.")
    );
    let stale = game
        .answer(
            NEAR_BOX,
            "default",
            None,
            Some((north(10.0), lagoon.1, 5.0)),
        )
        .await;
    assert!(matches!(
        game.ruling(stale, Some((the_box, NOW - 600))).await,
        Ruling::Settle {
            settle: Settle::Review { .. },
            ..
        }
    ));
    game.decide_with_box(stale, Some((the_box, NOW + 5)))
        .await
        .unwrap();
    assert_eq!(game.status(stale).await.0, "approved");

    // ChosenPoint resolves its target from the instance's vars_json and populates GM review maps.
    const CHOSEN: i64 = 99;
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "INSERT INTO game_cards (id, game_id, pack_id, card_key, kind, category, template_key, rarity, definition_json)
         VALUES (99, 1, 'test', 'voodoo', 'curse', 'Hunter', 'curse', 85, '{{\"id\":\"voodoo\",\"kind\":\"curse\",\"template\":\"curse\",\"title\":\"Voodoo Doll\",\"body\":\"\",\"rarity\":85,\"can_backfire\":false,\"targeting\":{{\"target\":\"hunter\",\"blocks_claim\":true}},\"play_inputs\":[{{\"key\":\"spot\",\"label\":\"Target\",\"type\":\"location\"}}],\"verify\":{{\"capture\":\"gps\",\"reviewer\":\"auto_gps\",\"gps_rule\":{{\"input\":\"spot\",\"radius_m\":30.0}}}}}}');
         INSERT INTO game_card_copies (id, game_id, game_card_id, kind, location)
         VALUES (99, 1, 99, 'curse', 'active');
         INSERT INTO game_card_instances (id, game_id, copy_id, team_id, acquired_via, vars_json)
         VALUES (99, 1, 99, 1, 'incoming', '{{\"spot\":\"{:.6},{:.6}\"}}');
         INSERT INTO timed_effects (game_id, kind, effect_type, label, target_team_id, card_instance_id, duration_secs, remaining_secs, started_at, status, params_json)
         VALUES (1, 'curse', 'deadline', 'Voodoo Doll', 1, 99, 0, 0, NULL, 'active', '{{\"blocks_claim\":true}}');",
        lagoon.0, lagoon.1
    )))
    .execute(&game.pool)
    .await
    .unwrap();
    let chosen_far = game
        .answer(CHOSEN, "default", None, Some((north(200.0), lagoon.1, 8.0)))
        .await;
    game.decide(chosen_far).await.unwrap();
    assert_eq!(game.status(chosen_far).await.0, "rejected");
    assert!(game
        .status(chosen_far)
        .await
        .2
        .unwrap()
        .contains("within 30 m"));

    let chosen_vague = game
        .answer(CHOSEN, "default", None, Some((north(20.0), lagoon.1, 90.0)))
        .await;
    game.decide(chosen_vague).await.unwrap();
    assert_eq!(game.status(chosen_vague).await.0, "needs_review");
    let queue = queued(&game.rules, &game.tests.proof, 1).await.unwrap();
    let item = &queue.iter().find(|i| i.attempt.id == chosen_vague).unwrap().attempt;
    let gps_info = item.gps.as_ref().expect("GM review should show ChosenPoint GPS info");
    let target = gps_info.target.expect("GM review should include chosen target coordinates");
    assert!((target.lat - lagoon.0).abs() < 1e-5 && (target.lon - lagoon.1).abs() < 1e-5);
    assert_eq!(gps_info.radius_m, Some(30.0));

    sqlx::query("UPDATE submissions SET status = 'cancelled', next_attempt_at = NULL WHERE id = ?")
        .bind(chosen_vague)
        .execute(&game.pool)
        .await
        .unwrap();
    let chosen_hit = game
        .answer(CHOSEN, "default", None, Some((north(5.0), lagoon.1, 8.0)))
        .await;
    game.decide(chosen_hit).await.unwrap();
    assert_eq!(game.status(chosen_hit).await.0, "approved");
}

#[tokio::test]
async fn a_photo_far_from_the_box_goes_to_the_gamemaster_even_when_the_model_approves() {
    let game = game().await;
    let the_box = Position {
        lat: -16.9190,
        lon: 145.7781,
        accuracy_m: 10.0,
    };
    let north = |m: f64| the_box.lat + m / 111_195.0;
    let sent_from = |id: i64, metres: f64| {
        format!(
            "UPDATE submissions SET lat = {}, lon = {}, accuracy_m = 8, located_at = {NOW} WHERE id = {id}",
            north(metres),
            the_box.lon
        )
    };
    let approves = || answered(json!({ "box": noul(0.96) }));
    let photo = game.photo(BOX_PHOTO, JPEG).await;
    sqlx::raw_sql(sqlx::AssertSqlSafe(sent_from(photo, 900.0))).execute(&game.pool).await.unwrap();

    // Both fixes fresh, and the player clearly elsewhere.
    game.reply(approves());
    match game.ruling(photo, Some((the_box, NOW - 20))).await {
        Ruling::Settle {
            settle: Settle::Review { note: Some(note) },
            record: Some(_),
            ..
        } => assert_eq!(note, "The model approved it, but the player's location was more than 150 m from The Box"),
        other => panic!("{other:?}"),
    }
    // The Box's fix too old to compare: the model's word stands.
    game.reply(approves());
    assert!(matches!(
        game.ruling(photo, Some((the_box, NOW - 600))).await,
        Ruling::Settle { settle: Settle::Approve { .. }, .. }
    ));
    // Near enough.
    sqlx::raw_sql(sqlx::AssertSqlSafe(sent_from(photo, 60.0))).execute(&game.pool).await.unwrap();
    game.reply(approves());
    assert!(matches!(
        game.ruling(photo, Some((the_box, NOW - 20))).await,
        Ruling::Settle { settle: Settle::Approve { .. }, .. }
    ));
}

#[tokio::test]
async fn choices_pay_their_option_or_reject() {
    let game = game().await;
    let id = game.photo(TRANSPORT, JPEG).await;
    let choice = |option: &str| {
        json!({ "type": "choice", "choice": option, "confidence": 0.92,
                "probabilities": { "ferry": 0.92, "other": 0.08 } })
    };
    game.reply(answered(
        json!({ "team": noul(0.96), "choice": choice("ferry") }),
    ));
    game.decide(id).await.unwrap();
    let option: Option<String> =
        sqlx::query_scalar("SELECT option_id FROM submissions WHERE id = ?")
            .bind(id)
            .fetch_one(&game.pool)
            .await
            .unwrap();
    assert_eq!(option.as_deref(), Some("ferry"));
    assert_eq!(game.cash().await, 100);
    let stored: (String, String) = sqlx::query_as(
        "SELECT choice, probabilities_json FROM decision_answers WHERE question_key = 'choice'",
    )
    .fetch_one(&game.pool)
    .await
    .unwrap();
    assert_eq!(stored.0, "ferry");
    assert_eq!(
        serde_json::from_str::<Value>(&stored.1).unwrap()["other"],
        0.08
    );
}

#[tokio::test]
async fn nothing_to_ask_approves_without_a_call_and_big_clips_go_through_files() {
    let game = game().await;
    let id = game.photo(PLAIN, JPEG).await;
    game.decide(id).await.unwrap();
    assert_eq!(game.status(id).await.0, "approved");
    assert!(game.sent().is_empty());

    // Over the inline limit once encoded: upload, wait for ACTIVE, refer to
    // it by URI, then delete it.
    let big = [JPEG, &vec![7u8; 15_000_000]].concat();
    let id = game.photo(PHOTO, &big).await;
    game.reply(answered(
        json!({ "live-capture": noul(0.97), "statue": noul(0.95) }),
    ));
    game.decide(id).await.unwrap();
    // The delete runs after the ruling, on its own.
    for _ in 0..50 {
        if !game.stub.lock().unwrap().deleted.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let stub = game.stub.lock().unwrap();
    assert_eq!(stub.uploaded, big.len());
    assert_eq!(
        stub.requests[0].1["input"][0]["uri"],
        "https://files.test/clip"
    );
    assert!(stub.requests[0].1["input"][0].get("data").is_none());
    assert_eq!(stub.deleted, ["files/clip"]);
}

#[tokio::test]
async fn the_queue_shows_every_answer_and_the_gamemaster_picks_the_option() {
    let game = game().await;
    let id = game.photo(TRANSPORT, JPEG).await;
    game.reply(answered(json!({ "team": noul(0.96), "choice": {
        "type": "choice", "choice": "ferry", "confidence": 0.55,
        "probabilities": { "ferry": 0.55, "other": 0.45 } } })));
    game.decide(id).await.unwrap();
    let queue = queued(&game.rules, &game.tests.proof, 1).await.unwrap();
    let [CardReview { attempt: item, .. }] = &queue[..] else {
        panic!("{queue:?}")
    };
    assert_eq!(
        (item.id, item.team_name.as_str(), item.player_name.as_deref()),
        (id, "Red", Some("Alex"))
    );
    assert_eq!(item.why, "The Decision Model wasn't sure");
    assert_eq!(item.mime_type.as_deref(), Some("image/jpeg"));
    let [check] = &item.checks[..] else {
        panic!("{:?}", item.checks)
    };
    assert_eq!(check.question, "Is the team on board?");
    assert_eq!(
        (check.p_yes, check.outcome),
        (Some(0.96), Some(CheckOutcome::Pass))
    );
    let choice = item.choice.as_ref().unwrap();
    assert_eq!(choice.chosen, Some(("ferry".into(), 0.55)));
    assert_eq!(
        choice
            .options
            .iter()
            .map(|o| (o.id.as_str(), o.reject, o.probability))
            .collect::<Vec<_>>(),
        [("ferry", false, Some(0.55)), ("other", true, Some(0.45))]
    );

    // Approving needs a non-rejecting option, and pays it.
    let approve = |option: &str| GmRuling::Approve {
        option: Some(option.into()),
    };
    assert!(review::settle(&game.tests.proof, 1, id, approve("other"), NOW + 20)
        .await
        .is_err());
    let settled = review::settle(&game.tests.proof, 1, id, approve("ferry"), NOW + 20)
        .await
        .unwrap();
    let settled = game.tests.changed(settled);
    assert!(settled.queue && settled.scores);
    let (status, by, ..) = game.status(id).await;
    assert_eq!((status.as_str(), by.as_deref()), ("approved", Some("gm")));
    assert_eq!(game.cash().await, 100);
    assert!(queued(&game.rules, &game.tests.proof, 1).await.unwrap().is_empty());
    let again = review::settle(&game.tests.proof, 1, id, approve("ferry"), NOW + 30).await;
    assert_eq!(
        again.err().unwrap().to_string(),
        "error running server function: This attempt has already been settled"
    );
}

#[tokio::test]
async fn an_appeal_the_gamemaster_rejects_is_final() {
    let game = game().await;
    let id = game.photo(PHOTO, JPEG).await;
    game.reply(answered(
        json!({ "live-capture": noul(0.97), "statue": noul(0.02) }),
    ));
    game.decide(id).await.unwrap();
    let appealed = submissions::record_appeal(&game.tests.proof, "red", 1, 1, id, NOW + 20).await;
    assert!(appealed.is_ok());
    let queue = queued(&game.rules, &game.tests.proof, 1).await.unwrap();
    assert_eq!(queue[0].attempt.why, "The team appealed");
    assert_eq!(
        queue[0].attempt.appealed.as_deref(),
        Some("Not convinced: Is there a statue in the photo?")
    );
    // Both checks are listed, the built-in one first, with the card's vars filled in.
    assert_eq!(
        queue[0]
            .attempt
            .checks
            .iter()
            .map(|c| c.question.as_str())
            .collect::<Vec<_>>(),
        [
            "Was this photo taken directly of a real, physical scene?",
            "Is there a statue in the photo?"
        ]
    );
    // Another game's Gamemaster view can't reach it, and a pause holds it.
    assert!(review::settle(&game.tests.proof, 2, id, reject(""), NOW + 30)
        .await
        .is_err());
    game.sql("UPDATE game_sessions SET status = 'paused'").await;
    assert!(review::settle(&game.tests.proof, 1, id, reject(""), NOW + 30)
        .await
        .is_err());
    game.sql("UPDATE game_sessions SET status = 'running'").await;

    let settled = review::settle(&game.tests.proof, 1, id, reject("  "), NOW + 30)
        .await
        .unwrap();
    assert!(settled.queue);
    assert_eq!(
        game.status(id).await,
        (
            "rejected".into(),
            Some("gm".into()),
            Some("The Gamemaster didn't accept this.".into()),
            None
        )
    );
    assert!(submissions::record_appeal(&game.tests.proof, "red", 1, 1, id, NOW + 40)
        .await
        .is_err());
}

fn reject(reason: &str) -> GmRuling {
    GmRuling::Reject {
        reason: reason.into(),
    }
}
