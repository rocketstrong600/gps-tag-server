//! The submission service against a real SQLite file, so `BEGIN IMMEDIATE`,
//! the schema's checks and the card-close trigger behave as in a game.
use proof::capture::{CaptureMeta, CaptureProfile, GpsFix};
use serde_json::json;
use sqlx::{
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions},
    SqlitePool,
};
use std::time::Duration;

use super::{gps_tag::GpsTag, test_proof::TestProof};
use card_studio::proving::card_step;
use proof::server::{
    submissions::{self, Answer, Media, UploadMeta},
    Ask, Proof,
};

const NOW: i64 = 1_800_000_000;
const RED: i64 = 1;
const BLUE: i64 = 2;
/// Red's single-step photo challenge.
const PHOTO: i64 = 1;
/// Red's sequential challenge: a typed answer, then a 5–10 s video.
const STEPS: i64 = 2;
/// Red's GPS challenge, judged by the GPS rule.
const GPS: i64 = 3;
/// Red's photo challenge the Gamemaster reviews, which needs a location.
const GM_PHOTO: i64 = 4;
/// Blue's photo challenge.
const BLUE_PHOTO: i64 = 5;

struct Game {
    pool: SqlitePool,
    proof: Proof,
    path: std::path::PathBuf,
}

impl Drop for Game {
    fn drop(&mut self) {
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", self.path.display()));
        }
    }
}

fn challenge(id: &str, extra: serde_json::Value) -> String {
    let mut card =
        json!({ "id": id, "kind": "challenge", "template": "t", "title": id, "body": "" });
    card.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    card.to_string()
}

async fn game() -> Game {
    crate::card_packs::install_card_game();
    let path = std::env::temp_dir().join(format!("gps-submissions-{}.db", uuid::Uuid::new_v4()));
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
    sqlx::raw_sql(
        "INSERT INTO game_sessions (id, game_name, is_active, status, spectator_code, claim_code)
            VALUES (1, 'Test', 1, 'running', 's', 'c');
         INSERT INTO teams (id, game_id, team_name) VALUES (1,1,'Red'), (2,1,'Blue');
         INSERT INTO players (id, game_id, team_id, player_name, phone_number, pin, number_confirmed, confirmation_code)
            VALUES (1,1,1,'Alex','1','x',1,''), (2,1,1,'Kim','2','x',1,''), (3,1,2,'Sam','3','x',1,'');
         INSERT INTO auth_sessions (token, player_id, created_at) VALUES
            ('red', 1, 1799999000), ('red2', 2, 1799999000), ('blue', 3, 1799999000);
         INSERT INTO auth_sessions (token, is_admin, created_at) VALUES ('gm', 1, 1799999000);",
    )
    .execute(&pool)
    .await
    .unwrap();
    let cards = [
        challenge("photo", json!({ "verify": { "capture": "photo" } })),
        challenge(
            "steps",
            json!({ "checkpoint_mode": "sequential", "checkpoints": [
                { "id": "a", "label": "A", "verify": { "capture": "text" } },
                { "id": "b", "label": "B", "verify": { "capture": "video", "min_secs": 5, "max_secs": 10 } },
            ] }),
        ),
        challenge(
            "gps",
            json!({ "verify": { "capture": "gps", "reviewer": "auto_gps",
                "gps_rule": { "lat": -16.92, "lon": 145.77, "radius_m": 50.0 } } }),
        ),
        challenge(
            "gm",
            json!({ "verify": { "capture": "photo", "reviewer": "gm_only", "require_gps": true } }),
        ),
        challenge("blue", json!({ "verify": { "capture": "photo" } })),
    ];
    for (n, card) in cards.iter().enumerate() {
        let id = n as i64 + 1;
        let team = if id == BLUE_PHOTO { BLUE } else { RED };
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
            "INSERT INTO game_card_instances (id, game_id, copy_id, team_id, acquired_via)
             VALUES (?, 1, ?, ?, 'deal')",
        )
        .bind(id)
        .bind(id)
        .bind(team)
        .execute(&pool)
        .await
        .unwrap();
    }
    let proof = TestProof::new(GpsTag::offline(&pool).await, &pool, Default::default()).proof;
    Game { pool, proof, path }
}

fn photo_meta() -> UploadMeta {
    UploadMeta {
        capture: CaptureMeta {
            width: Some(1600),
            height: Some(1200),
            ..CaptureMeta::default()
        },
        ..UploadMeta::default()
    }
}

fn photo(meta: UploadMeta) -> Media {
    Media {
        path: format!("1/{}.jpg", uuid::Uuid::new_v4().simple()),
        mime: "image/jpeg",
        bytes: 600_000,
        meta,
        sent_at: NOW,
    }
}

const FIX: GpsFix = GpsFix {
    lat: -16.92,
    lon: 145.77,
    accuracy_m: 8.0,
    age_ms: 4_000,
};

fn message(e: leptos::prelude::ServerFnError) -> String {
    match e {
        leptos::prelude::ServerFnError::ServerError(m) => m,
        other => other.to_string(),
    }
}

impl Game {
    async fn ticket(
        &self,
        session: &str,
        team: i64,
        instance: i64,
        step: &str,
    ) -> Result<String, String> {
        let ask = Ask { game: 1, team, subject: card_step(instance, step) };
        submissions::issue_token(&self.proof, session, &ask, NOW)
            .await
            .map(|t| t.token)
            .map_err(message)
    }

    async fn upload(&self, session: &str, token: &str, media: &Media) -> Result<i64, String> {
        submissions::claim(&self.proof, session, token, &media.meta, NOW)
            .await
            .map_err(message)?;
        submissions::record_upload(&self.proof, session, token, media, NOW + 5)
            .await
            .map(|r| r.id)
            .map_err(message)
    }

    async fn answer(&self, instance: i64, step: &str, answer: Answer) -> Result<i64, String> {
        let ask = Ask { game: 1, team: RED, subject: card_step(instance, step) };
        submissions::record_answer(&self.proof, "red", &ask, answer, NOW)
            .await
            .map(|r| r.id)
            .map_err(message)
    }

    async fn row(&self, id: i64) -> (String, Option<i64>, Option<i64>) {
        sqlx::query_as("SELECT status, next_attempt_at, located_at FROM submissions WHERE id = ?")
            .bind(id)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    async fn sql(&self, sql: &'static str) {
        sqlx::raw_sql(sql).execute(&self.pool).await.unwrap();
    }
}

#[tokio::test]
async fn a_photo_goes_from_token_to_the_decision_queue() {
    let game = game().await;
    let ask = Ask { game: 1, team: RED, subject: card_step(PHOTO, "default") };
    let ticket = submissions::issue_token(&game.proof, "red", &ask, NOW)
        .await
        .unwrap();
    assert!(matches!(ticket.profile, CaptureProfile::Photo { .. }));
    assert_eq!(ticket.expires_at, NOW + submissions::TOKEN_TTL_SECS);

    let media = photo(photo_meta());
    let id = game.upload("red", &ticket.token, &media).await.unwrap();
    assert_eq!(game.row(id).await, ("pending".into(), Some(NOW + 5), None));
    let stored: (String, String, i64, i64) = sqlx::query_as(
        "SELECT media_path, mime_type, bytes, player_id FROM submissions WHERE id = ?",
    )
    .bind(id)
    .fetch_one(&game.pool)
    .await
    .unwrap();
    assert_eq!(
        stored,
        (media.path.clone(), "image/jpeg".into(), 600_000, 1)
    );

    // The token is spent, and the checkpoint has an attempt in flight.
    let again = game
        .upload("red", &ticket.token, &photo(photo_meta()))
        .await;
    assert_eq!(
        again.unwrap_err(),
        "This capture has expired. Open the camera again."
    );
    let reopen = game.ticket("red2", RED, PHOTO, "default").await;
    assert_eq!(
        reopen.unwrap_err(),
        "This checkpoint is already waiting for a decision"
    );
}

#[tokio::test]
async fn tokens_belong_to_one_player_one_team_and_one_open_step() {
    let game = game().await;
    // Blue can't sit at Red's table, nor reach Red's card from its own.
    assert_eq!(
        game.ticket("blue", RED, PHOTO, "default")
            .await
            .unwrap_err(),
        "Unauthorized"
    );
    assert_eq!(
        game.ticket("blue", BLUE, PHOTO, "default")
            .await
            .unwrap_err(),
        "Card not found in this hand"
    );
    // A teammate can't spend another player's token.
    let token = game.ticket("red", RED, PHOTO, "default").await.unwrap();
    assert_eq!(
        game.upload("red2", &token, &photo(photo_meta()))
            .await
            .unwrap_err(),
        "Unauthorized"
    );
    // Opening the camera again replaces the earlier token.
    let newer = game.ticket("red", RED, PHOTO, "default").await.unwrap();
    assert!(game
        .upload("red", &token, &photo(photo_meta()))
        .await
        .is_err());
    assert!(game
        .upload("red", &newer, &photo(photo_meta()))
        .await
        .is_ok());
    // Steps are checked: unknown, recorded elsewhere, or waiting on an earlier one.
    assert_eq!(
        game.ticket("red", RED, PHOTO, "nope").await.unwrap_err(),
        "This card has no such checkpoint"
    );
    assert_eq!(
        game.ticket("red", RED, STEPS, "a").await.unwrap_err(),
        "This checkpoint takes no recording"
    );
    assert_eq!(
        game.ticket("red", RED, STEPS, "b").await.unwrap_err(),
        "Finish the earlier checkpoint first"
    );
    game.sql("INSERT INTO checkpoint_approvals (instance_id, checkpoint_id, approved_by) VALUES (2, 'a', 'gm')")
        .await;
    assert!(game.ticket("red", RED, STEPS, "b").await.is_ok());
    assert_eq!(
        game.ticket("red", RED, STEPS, "a").await.unwrap_err(),
        "This checkpoint is already approved"
    );
}

#[tokio::test]
async fn clips_must_fit_the_cards_length() {
    let game = game().await;
    game.sql("INSERT INTO checkpoint_approvals (instance_id, checkpoint_id, approved_by) VALUES (2, 'a', 'gm')")
        .await;
    let token = game.ticket("red", RED, STEPS, "b").await.unwrap();
    let clip = |duration_ms| Media {
        path: format!("1/{}.webm", uuid::Uuid::new_v4().simple()),
        mime: "video/webm",
        bytes: 1_000_000,
        meta: UploadMeta {
            capture: CaptureMeta {
                width: Some(1280),
                height: Some(720),
                duration_ms,
                frame_rate: Some(30.0),
            },
            gps: None,
            label: None,
        },
        sent_at: NOW,
    };
    let (game, token) = (&game, &token);
    let upload = |media| async move { game.upload("red", token, &media).await };
    assert_eq!(
        upload(clip(None)).await.unwrap_err(),
        "The recording's length is missing"
    );
    assert_eq!(
        upload(clip(Some(2_000))).await.unwrap_err(),
        "Record at least 5 seconds"
    );
    assert_eq!(
        upload(clip(Some(12_000))).await.unwrap_err(),
        "Record at most 10 seconds"
    );
    assert!(upload(clip(Some(9_800))).await.is_ok());
}

#[tokio::test]
async fn nothing_lands_while_paused_or_after_the_card_leaves() {
    let game = game().await;
    let token = game.ticket("red", RED, PHOTO, "default").await.unwrap();
    game.sql("UPDATE game_sessions SET status = 'paused'").await;
    assert_eq!(
        game.ticket("red", RED, GM_PHOTO, "default")
            .await
            .unwrap_err(),
        "The game is paused. Send it once the game resumes."
    );
    assert_eq!(
        game.upload("red", &token, &photo(photo_meta()))
            .await
            .unwrap_err(),
        "The game is paused. Send it once the game resumes."
    );
    // The token survives the pause, but not the card being thrown away.
    game.sql("UPDATE game_sessions SET status = 'running'")
        .await;
    game.sql("UPDATE game_card_instances SET closed_at = unixepoch(), closed_reason = 'discarded' WHERE id = 1;
              UPDATE game_card_copies SET location = 'discard' WHERE id = 1")
        .await;
    assert_eq!(
        game.upload("red", &token, &photo(photo_meta()))
            .await
            .unwrap_err(),
        "This capture has expired. Open the camera again."
    );
}

#[tokio::test]
async fn an_upload_that_began_in_time_lands_after_a_pause_or_its_token() {
    let game = game().await;
    let token = game.ticket("red", RED, PHOTO, "default").await.unwrap();
    let media = photo(photo_meta());
    submissions::claim(&game.proof, "red", &token, &media.meta, NOW)
        .await
        .unwrap();
    // The game pauses and the token runs out while it's still uploading.
    game.sql("UPDATE game_sessions SET status = 'paused'").await;
    let finished = NOW + submissions::TOKEN_TTL_SECS + 60;
    let id = submissions::record_upload(&game.proof, "red", &token, &media, finished)
        .await
        .unwrap()
        .id;
    assert_eq!(game.row(id).await.0, "pending");
    let sent: i64 = sqlx::query_scalar("SELECT created_at FROM submissions WHERE id = ?")
        .bind(id)
        .fetch_one(&game.pool)
        .await
        .unwrap();
    assert_eq!(sent, NOW);
    // A token is still spent once.
    assert_eq!(
        message(
            submissions::record_upload(&game.proof, "red", &token, &media, finished)
                .await
                .err()
                .unwrap()
        ),
        "This capture has expired. Open the camera again."
    );
}

#[tokio::test]
async fn answers_and_locations_skip_the_camera() {
    let game = game().await;
    let text = |t: &str| Answer {
        text: Some(t.into()),
        gps: None,
    };
    assert_eq!(
        game.answer(STEPS, "a", text("  ")).await.unwrap_err(),
        "Type an answer first"
    );
    assert_eq!(
        game.answer(PHOTO, "default", text("hi")).await.unwrap_err(),
        "Send this checkpoint's evidence with the camera"
    );
    let id = game
        .answer(STEPS, "a", text(" The Esplanade "))
        .await
        .unwrap();
    let typed: String = sqlx::query_scalar("SELECT text_answer FROM submissions WHERE id = ?")
        .bind(id)
        .fetch_one(&game.pool)
        .await
        .unwrap();
    assert_eq!(typed, "The Esplanade");

    let none = Answer::default();
    assert_eq!(
        game.answer(GPS, "default", none).await.unwrap_err(),
        "This checkpoint needs your location. Allow location access and send again."
    );
    let stale = Answer {
        text: None,
        gps: Some(GpsFix {
            age_ms: 300_000,
            ..FIX
        }),
    };
    assert!(game.answer(GPS, "default", stale).await.is_err());
    let fix = Answer {
        text: None,
        gps: Some(FIX),
    };
    let id = game.answer(GPS, "default", fix).await.unwrap();
    assert_eq!(
        game.row(id).await,
        ("pending".into(), Some(NOW), Some(NOW - 4))
    );
}

#[tokio::test]
async fn gm_reviewed_cards_skip_the_worker_and_need_their_fix() {
    let game = game().await;
    let token = game.ticket("red", RED, GM_PHOTO, "default").await.unwrap();
    assert_eq!(
        game.upload("red", &token, &photo(photo_meta()))
            .await
            .unwrap_err(),
        "This checkpoint needs your location. Allow location access and send again."
    );
    let meta = UploadMeta {
        gps: Some(FIX),
        ..photo_meta()
    };
    // Recorded at NOW + 5, but the fix is dated from when its details arrived
    // (NOW), before the file streamed in.
    let id = game.upload("red", &token, &photo(meta)).await.unwrap();
    assert_eq!(
        game.row(id).await,
        ("needs_review".into(), None, Some(NOW - 4))
    );
}

#[tokio::test]
async fn a_label_prompt_card_needs_and_keeps_the_teams_label() {
    let game = game().await;
    game.sql(
        "UPDATE game_cards SET definition_json =
            json_set(definition_json, '$.verify.label_prompt', 'What did you draw?') WHERE id = 1",
    )
    .await;
    let token = game.ticket("red", RED, PHOTO, "default").await.unwrap();
    assert_eq!(
        game.upload("red", &token, &photo(photo_meta())).await.unwrap_err(),
        "Answer \"What did you draw?\" first"
    );
    let labelled = UploadMeta {
        label: Some("  A pelican ".into()),
        ..photo_meta()
    };
    let id = game.upload("red", &token, &photo(labelled)).await.unwrap();
    let label: Option<String> = sqlx::query_scalar("SELECT label FROM submissions WHERE id = ?")
        .bind(id)
        .fetch_one(&game.pool)
        .await
        .unwrap();
    assert_eq!(label.as_deref(), Some("A pelican"));
}

#[tokio::test]
async fn media_is_for_the_team_and_gamemasters() {
    let game = game().await;
    let token = game.ticket("red", RED, PHOTO, "default").await.unwrap();
    let media = photo(photo_meta());
    let id = game.upload("red", &token, &media).await.unwrap();
    let find = |admin: Option<&'static str>, player: Option<&'static str>| {
        let proof = game.proof.clone();
        async move {
            submissions::media_for(&proof, admin, player, id, NOW)
                .await
                .unwrap()
                .map(|(path, _)| path)
        }
    };
    assert_eq!(find(None, Some("red2")).await, Some(media.path.clone()));
    assert_eq!(find(Some("gm"), None).await, Some(media.path.clone()));
    assert_eq!(find(None, Some("blue")).await, None);
    assert_eq!(find(Some("red"), None).await, None);
    assert_eq!(find(None, None).await, None);
    // A player who leaves the team loses access with it.
    game.sql("UPDATE players SET team_id = 2 WHERE id = 2")
        .await;
    assert_eq!(find(None, Some("red2")).await, None);
}
