//! Storage guarantees for M5 submissions: what the upload, the Decision worker
//! and the review queue can rely on without rechecking.
// Test SQL is built from literals in this file.
use sqlx::{AssertSqlSafe, Connection, SqliteConnection};

/// Red holds two cards (instances 1 and 2); Blue holds one (3).
async fn database() -> SqliteConnection {
    let mut db = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    crate::server::tables::migrate(&mut db).await.unwrap();
    sqlx::raw_sql(
        "INSERT INTO game_sessions (id, game_name, spectator_code, claim_code) VALUES (1,'One','s','c');
         INSERT INTO teams (id, game_id, team_name) VALUES (1,1,'Red'), (2,1,'Blue');
         INSERT INTO players (id, game_id, team_id, player_name, phone_number, pin, number_confirmed, confirmation_code)
            VALUES (1,1,1,'Alex','1','x',1,''), (2,1,2,'Sam','2','x',1,'');
         INSERT INTO game_cards (id, game_id, pack_id, card_key, kind, category, template_key, definition_json)
            VALUES (1,1,'test','walk','challenge','Tourist','t','{}');
         INSERT INTO game_card_copies (id, game_id, game_card_id, kind, location)
            VALUES (1,1,1,'challenge','held'), (2,1,1,'challenge','held'), (3,1,1,'challenge','held');
         INSERT INTO game_card_instances (id, game_id, copy_id, team_id, acquired_via)
            VALUES (1,1,1,1,'deal'), (2,1,2,1,'deal'), (3,1,3,2,'deal');",
    )
    .execute(&mut db)
    .await
    .unwrap();
    db
}

async fn rejected(db: &mut SqliteConnection, sql: &str) {
    let error = sqlx::query(AssertSqlSafe(sql.to_owned())).execute(db).await.unwrap_err();
    let code = error.as_database_error().unwrap().code().unwrap();
    // SQLite extended result codes have SQLITE_CONSTRAINT (19) in the low byte.
    assert_eq!(code.parse::<i32>().unwrap() & 255, 19, "{error}");
}

async fn ok(db: &mut SqliteConnection, sql: &str) -> i64 {
    sqlx::query(AssertSqlSafe(sql.to_owned()))
        .execute(db)
        .await
        .unwrap_or_else(|e| panic!("{e}: {sql}"))
        .last_insert_rowid()
}

const PHOTO: &str = "INSERT INTO submissions
    (game_id, team_id, subject_id, step_id, player_id, capture, media_path, mime_type, bytes, width, height)
    VALUES (1, 1, 1, 'default', 1, 'photo', 'a.jpg', 'image/jpeg', 500000, 1600, 1200)";

async fn status(db: &mut SqliteConnection, id: i64) -> String {
    sqlx::query_scalar("SELECT status FROM submissions WHERE id = ?")
        .bind(id)
        .fetch_one(db)
        .await
        .unwrap()
}

#[tokio::test]
async fn evidence_belongs_to_a_card_the_team_holds() {
    let mut db = database().await;
    // Red can't upload against Blue's card, for tokens or submissions.
    rejected(
        &mut db,
        "INSERT INTO capture_tokens (token, game_id, team_id, subject_id, step_id, player_id, expires_at)
         VALUES ('t', 1, 1, 3, 'default', 1, unixepoch() + 900)",
    )
    .await;
    rejected(&mut db, &PHOTO.replace("(1, 1, 1, 'default'", "(1, 1, 3, 'default'")).await;
    // A token that is already expired when issued is refused.
    rejected(
        &mut db,
        "INSERT INTO capture_tokens (token, game_id, team_id, subject_id, step_id, player_id, created_at, expires_at)
         VALUES ('t', 1, 1, 1, 'default', 1, 100, 100)",
    )
    .await;
    ok(
        &mut db,
        "INSERT INTO capture_tokens (token, game_id, team_id, subject_id, step_id, player_id, expires_at)
         VALUES ('t', 1, 1, 1, 'default', 1, unixepoch() + 900)",
    )
    .await;
    ok(&mut db, PHOTO).await;
}

#[tokio::test]
async fn each_capture_carries_its_own_evidence() {
    let mut db = database().await;
    // A photo needs its file, and the file's type and size travel together.
    rejected(&mut db, "INSERT INTO submissions (game_id, team_id, subject_id, step_id, capture)
                       VALUES (1,1,1,'default','photo')").await;
    rejected(&mut db, "INSERT INTO submissions (game_id, team_id, subject_id, step_id, capture, media_path, bytes)
                       VALUES (1,1,1,'default','video','a.webm',10)").await;
    // A text answer needs its text; a GPS check needs a whole fix.
    rejected(&mut db, "INSERT INTO submissions (game_id, team_id, subject_id, step_id, capture)
                       VALUES (1,1,1,'default','text')").await;
    rejected(&mut db, "INSERT INTO submissions (game_id, team_id, subject_id, step_id, capture, lat, lon)
                       VALUES (1,1,1,'default','gps',-16.9,145.7)").await;
    ok(&mut db, "INSERT INTO submissions (game_id, team_id, subject_id, step_id, capture, lat, lon, located_at)
                 VALUES (1,1,1,'default','gps',-16.9,145.7,unixepoch())").await;
    ok(&mut db, "INSERT INTO submissions (game_id, team_id, subject_id, step_id, capture, text_answer)
                 VALUES (1,1,2,'default','text','Esplanade')").await;
}

#[tokio::test]
async fn a_checkpoint_has_one_attempt_in_flight_and_one_approval() {
    let mut db = database().await;
    let first = ok(&mut db, PHOTO).await;
    rejected(&mut db, &PHOTO.replace("a.jpg", "b.jpg")).await;
    // Another checkpoint of the same card is free.
    ok(&mut db, &PHOTO.replace("'default'", "'second'").replace("a.jpg", "c.jpg")).await;
    // So is the same number when it isn't a card that asks.
    ok(&mut db, &PHOTO.replace("(game_id,", "(asked_by, game_id,").replace("VALUES (", "VALUES ('catch', ").replace("a.jpg", "e.jpg")).await;

    // A rejection frees the checkpoint for a retry.
    ok(&mut db, &format!("UPDATE submissions SET status = 'rejected', decided_by = 'ai', decided_at = unixepoch() WHERE id = {first}")).await;
    let retry = ok(&mut db, &PHOTO.replace("a.jpg", "b.jpg")).await;
    // An appeal goes back into the queue, so it competes with the retry.
    rejected(&mut db, &format!("UPDATE submissions SET status = 'appealed', decided_by = NULL, decided_at = NULL, appealed_at = unixepoch() WHERE id = {first}")).await;

    ok(&mut db, &format!("UPDATE submissions SET status = 'approved', decided_by = 'ai', decided_at = unixepoch() WHERE id = {retry}")).await;
    let again = ok(&mut db, &PHOTO.replace("a.jpg", "d.jpg")).await;
    rejected(&mut db, &format!("UPDATE submissions SET status = 'approved', decided_by = 'gm', decided_at = unixepoch() WHERE id = {again}")).await;
}

#[tokio::test]
async fn a_decision_names_who_made_it() {
    let mut db = database().await;
    let id = ok(&mut db, PHOTO).await;
    rejected(&mut db, &format!("UPDATE submissions SET status = 'approved' WHERE id = {id}")).await;
    rejected(&mut db, &format!("UPDATE submissions SET status = 'approved', decided_by = 'robot', decided_at = unixepoch() WHERE id = {id}")).await;
    rejected(&mut db, &format!("UPDATE submissions SET status = 'appealed' WHERE id = {id}")).await;
    rejected(&mut db, &format!("UPDATE submissions SET decided_by = 'ai', decided_at = unixepoch() WHERE id = {id}")).await;
    ok(&mut db, &format!("UPDATE submissions SET status = 'needs_review', last_error = 'HTTP 503' WHERE id = {id}")).await;
}

#[tokio::test]
async fn answers_keep_the_limits_they_were_judged_by() {
    let mut db = database().await;
    let id = ok(&mut db, PHOTO).await;
    let noul = |key: &str, p_yes: &str, outcome: &str| {
        format!(
            "INSERT INTO decision_answers (submission_id, question_key, kind, p_yes, pass_confidence, fail_confidence, confidence, outcome)
             VALUES ({id}, '{key}', 'noul', {p_yes}, 0.85, 0.9, 0.9, '{outcome}')"
        )
    };
    ok(&mut db, &noul("live-capture", "0.97", "pass")).await;
    rejected(&mut db, &noul("live-capture", "0.97", "pass")).await;
    rejected(&mut db, &noul("pelican", "1.2", "pass")).await;
    rejected(&mut db, &noul("pelican", "NULL", "unsure")).await;
    // A choice can't fail, only be confident enough or not.
    let choice = |outcome: &str| {
        format!(
            "INSERT INTO decision_answers (submission_id, question_key, kind, choice, probabilities_json, min_confidence, confidence, outcome)
             VALUES ({id}, 'choice', 'choice', 'ferry', '{{\"ferry\":0.8,\"tram\":0.2}}', 0.7, 0.8, '{outcome}')"
        )
    };
    rejected(&mut db, &choice("fail")).await;
    ok(&mut db, &choice("pass")).await;
    // Removing the submission takes its answers with it.
    ok(&mut db, &format!("DELETE FROM submissions WHERE id = {id}")).await;
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM decision_answers")
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert_eq!(left, 0);
}

#[tokio::test]
async fn closing_a_card_cancels_what_is_still_open() {
    let mut db = database().await;
    let open = ok(&mut db, PHOTO).await;
    let done = ok(&mut db, &PHOTO.replace("'default'", "'second'").replace("a.jpg", "b.jpg")).await;
    ok(&mut db, &format!("UPDATE submissions SET status = 'approved', decided_by = 'ai', decided_at = unixepoch() WHERE id = {done}")).await;
    let other = ok(&mut db, &PHOTO.replace("(1, 1, 1,", "(1, 1, 2,").replace("a.jpg", "c.jpg")).await;
    ok(
        &mut db,
        "INSERT INTO capture_tokens (token, game_id, team_id, subject_id, step_id, player_id, expires_at)
         VALUES ('unused', 1, 1, 1, 'default', 1, unixepoch() + 900),
                ('spent', 1, 1, 1, 'default', 1, unixepoch() + 900),
                ('kept', 1, 1, 2, 'default', 1, unixepoch() + 900)",
    )
    .await;
    ok(&mut db, "UPDATE capture_tokens SET used_at = unixepoch() WHERE token = 'spent'").await;

    ok(&mut db, "UPDATE game_card_instances SET closed_at = unixepoch(), closed_reason = 'discarded' WHERE id = 1").await;
    assert_eq!(status(&mut db, open).await, "cancelled");
    assert_eq!(status(&mut db, done).await, "approved");
    assert_eq!(status(&mut db, other).await, "pending");
    let tokens: Vec<String> = sqlx::query_scalar("SELECT token FROM capture_tokens ORDER BY token")
        .fetch_all(&mut db)
        .await
        .unwrap();
    assert_eq!(tokens, ["kept", "spent"]);
}

#[tokio::test]
async fn approvals_remember_the_submission_that_earned_them() {
    let mut db = database().await;
    let id = ok(&mut db, PHOTO).await;
    ok(&mut db, &format!("INSERT INTO checkpoint_approvals (instance_id, checkpoint_id, approved_by, submission_id)
                          VALUES (1, 'default', 'ai', {id})")).await;
    // Mark complete has no submission.
    ok(&mut db, "INSERT INTO checkpoint_approvals (instance_id, checkpoint_id, approved_by) VALUES (2, 'default', 'gm')").await;
    rejected(&mut db, "INSERT INTO checkpoint_approvals (instance_id, checkpoint_id, approved_by, submission_id)
                       VALUES (3, 'default', 'ai', 999)").await;
}
