//! Proof with a game that isn't GPS Tag and has no cards. In Assassin each team
//! is given another to catch, and proves a catch with a photo of them, or by
//! tailing the courier. A catch is a point, and the next team to go after.
#![cfg(feature = "ssr")]
use std::time::Duration;

use async_trait::async_trait;
use flow::{
    events::FlowEvent,
    gps::Position,
    model::{Game, LedgerCurrency},
    server::{
        events::BusMessage,
        ledger::{self, Entry},
        rules::{nothing, After, Tx},
        unix_now, EventBus, Flow, Result, Rules,
    },
};
use leptos::prelude::ServerFnError;
use proof::{
    capture::{CaptureMeta, CaptureProfile, GpsFix},
    model::{GmRuling, Subject},
    server::{
        review,
        submissions::{self, Answer, Media, UploadMeta},
        Ask, Asker, Config, Decision, Outcome, Proof, To, Verdict, Worker,
    },
    spec::{CaptureMode, Check, Near, Place, ReviewerMode},
    Spec,
};
use sqlx::{sqlite::SqlitePoolOptions, SqliteConnection};
use tokio::sync::broadcast::Receiver;

const RED: i64 = 1;
const BLUE: i64 = 2;
const GREEN: i64 = 3;
const COURIER: Position = Position { lat: -16.92, lon: 145.77, accuracy_m: 5.0 };

struct Assassin {
    worker: Worker,
}

#[async_trait]
impl Rules for Assassin {
    /// Give each team the next one to catch, in a ring.
    async fn started(&self, tx: &mut Tx, _game: &Game) -> Result<After> {
        for (team, target) in [(RED, BLUE), (BLUE, GREEN), (GREEN, RED)] {
            hunt(tx, team, target).await?;
        }
        Ok(nothing())
    }

    async fn paused(&self, tx: &mut Tx, game: i64, now: i64) -> Result<After> {
        sqlx::query("UPDATE game_sessions SET paused_at = ? WHERE id = ?").bind(now).bind(game).execute(&mut **tx).await?;
        Ok(nothing())
    }

    async fn resumed(&self, tx: &mut Tx, game: i64, now: i64) -> Result<After> {
        let paused: i64 = sqlx::query_scalar("SELECT paused_at FROM game_sessions WHERE id = ?")
            .bind(game)
            .fetch_one(&mut **tx)
            .await?;
        proof::server::resumed(tx, game, paused, now).await?;
        let worker = self.worker.clone();
        Ok(Box::new(move |_| worker.notify()))
    }
}

async fn hunt(conn: &mut SqliteConnection, team: i64, target: i64) -> Result<()> {
    sqlx::query("INSERT INTO hunts (team_id, target_id) VALUES (?, ?)").bind(team).bind(target).execute(conn).await?;
    Ok(())
}

/// Asks for proof of catches. A subject's number is a hunt, and its step is how
/// the catch is proved.
struct Catches;

fn asks(step: &str) -> Result<Spec> {
    match step {
        "photo" => Ok(Spec {
            noun: "catch".into(),
            task: "Take a photo of the team you're hunting".into(),
            checks: vec![Check {
                id: "caught".into(),
                question: "Is there a team in the photo?".into(),
                yes_means: None,
                no_means: None,
                required: true,
                pass_confidence: None,
                fail_confidence: None,
            }],
            ..Spec::default()
        }),
        "tail" => Ok(Spec {
            noun: "catch".into(),
            capture: CaptureMode::Gps,
            reviewer: ReviewerMode::AutoGps,
            near: Some(Near { place: Place::Moving("the courier".into()), radius_m: 50.0 }),
            ..Spec::default()
        }),
        _ => Err(ServerFnError::new("There's no such way to catch a team")),
    }
}

#[async_trait]
impl Asker for Catches {
    async fn open(&self, conn: &mut SqliteConnection, ask: &Ask, _to: To) -> Result<Spec> {
        let caught: Option<bool> = sqlx::query_scalar("SELECT caught FROM hunts WHERE id = ? AND team_id = ?")
            .bind(ask.subject.id)
            .bind(ask.team)
            .fetch_optional(conn)
            .await?;
        match caught {
            None => Err(ServerFnError::new("That isn't your hunt")),
            Some(true) => Err(ServerFnError::new("You've caught them already")),
            Some(false) => asks(&ask.subject.step),
        }
    }

    async fn asked(&self, _conn: &mut SqliteConnection, ask: &Ask, _sent_at: i64) -> Result<Spec> {
        asks(&ask.subject.step)
    }

    /// Score the catch, and go after whoever that team was hunting.
    async fn decided(&self, tx: &mut Tx, ask: &Ask, decision: Decision) -> Result<Outcome> {
        let &Ask { game, team, ref subject } = ask;
        if decision.verdict == Verdict::Rejected {
            return Ok(Outcome { note: None, after: nothing() });
        }
        let caught: i64 = sqlx::query_scalar("UPDATE hunts SET caught = 1 WHERE id = ? RETURNING target_id")
            .bind(subject.id)
            .fetch_one(&mut **tx)
            .await?;
        let (next, name): (i64, String) = sqlx::query_as(
            "SELECT t.id, t.team_name FROM hunts h JOIN teams t ON t.id = h.target_id
             WHERE h.team_id = ? AND NOT h.caught",
        )
        .bind(caught)
        .fetch_one(&mut **tx)
        .await?;
        hunt(tx, team, next).await?;
        let catch = Entry {
            game,
            team,
            currency: LedgerCurrency::Score,
            delta: 1,
            reason: "Catch",
            source: "catch",
            source_id: Some(decision.submission),
            now: decision.now,
        };
        ledger::record(tx, catch).await?;
        let after: After = Box::new(move |flow| flow.events.emit_game(game, FlowEvent::ScoresChanged { game_id: game }));
        Ok(Outcome { note: Some(format!("Next, catch {name}")), after })
    }

    async fn locate(&self, _flow: &Flow, name: &str) -> Option<(Position, i64)> {
        (name == "the courier").then(|| (COURIER, unix_now()))
    }

    /// A caught team sees the photo that caught it.
    async fn shown_to(&self, conn: &mut SqliteConnection, submission: i64, team: i64) -> Result<bool> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM submissions s JOIN hunts h ON h.id = s.subject_id
             WHERE s.id = ? AND s.status = 'approved' AND h.target_id = ?)",
        )
        .bind(submission)
        .bind(team)
        .fetch_one(conn)
        .await?)
    }
}

/// Assassin under way with three teams, whose one player each is signed in as
/// `red`, `blue` and `green`.
async fn playing() -> Proof {
    // One connection: each to `:memory:` would get a database of its own.
    let pool = SqlitePoolOptions::new().max_connections(1).connect("sqlite::memory:").await.unwrap();
    sqlx::raw_sql(flow::server::SCHEMA).execute(&pool).await.unwrap();
    sqlx::raw_sql(proof::server::SCHEMA).execute(&pool).await.unwrap();
    sqlx::raw_sql(
        "ALTER TABLE game_sessions ADD COLUMN paused_at INTEGER;
         CREATE TABLE hunts (
             id INTEGER PRIMARY KEY,
             team_id INTEGER NOT NULL REFERENCES teams(id) ON DELETE CASCADE,
             target_id INTEGER NOT NULL REFERENCES teams(id) ON DELETE CASCADE,
             caught BOOLEAN NOT NULL DEFAULT 0);
         INSERT INTO game_sessions (id, game_name, spectator_code) VALUES (1, 'Office', 's');
         INSERT INTO teams (id, game_id, team_name) VALUES (1, 1, 'Red'), (2, 1, 'Blue'), (3, 1, 'Green');
         INSERT INTO players (id, game_id, team_id, player_name, phone_number, pin, number_confirmed, confirmation_code)
            VALUES (1, 1, 1, 'Alex', '1', 'x', 1, ''), (2, 1, 2, 'Kim', '2', 'x', 1, ''), (3, 1, 3, 'Sam', '3', 'x', 1, '');
         INSERT INTO auth_sessions (token, player_id) VALUES ('red', 1), ('blue', 2), ('green', 3);
         INSERT INTO auth_sessions (token, is_admin) VALUES ('gm', 1);",
    )
    .execute(&pool)
    .await
    .unwrap();
    let worker = Worker::default();
    let flow = Flow::new(pool, EventBus::new(), Default::default(), Assassin { worker: worker.clone() });
    flow.activate(Some(1)).await.unwrap();
    flow.start_game(1).await.unwrap();
    // Without a key for the Decision Model, its photos go to the Gamemaster.
    let proof = Proof::new(flow, Config::default(), worker).asked_by("catch", Catches);
    proof.start().await.unwrap();
    proof
}

/// What `team` is hunting, to prove by `step`.
async fn hunting(proof: &Proof, team: i64, step: &str) -> Ask {
    let id = sqlx::query_scalar("SELECT id FROM hunts WHERE team_id = ? AND NOT caught")
        .bind(team)
        .fetch_one(&proof.flow.pool)
        .await
        .unwrap();
    Ask { game: 1, team, subject: Subject { asked_by: "catch".into(), id, step: step.into() } }
}

/// Send a photo for `ask`, as the player signed in with `session`.
async fn snap(proof: &Proof, session: &str, ask: &Ask) -> i64 {
    let now = unix_now();
    let ticket = submissions::issue_token(proof, session, ask, now).await.unwrap();
    assert!(matches!(ticket.profile, CaptureProfile::Photo { .. }));
    let meta = UploadMeta {
        capture: CaptureMeta { width: Some(1600), height: Some(1200), ..CaptureMeta::default() },
        ..UploadMeta::default()
    };
    submissions::claim(proof, session, &ticket.token, &meta, now).await.unwrap();
    let media = Media { path: format!("1/{}.jpg", ticket.token), mime: "image/jpeg", bytes: 600_000, meta, sent_at: now };
    let recorded = submissions::record_upload(proof, session, &ticket.token, &media, now).await;
    let recorded = recorded.unwrap_or_else(|e| panic!("{e}"));
    let id = recorded.id;
    proof.announce(recorded);
    id
}

/// Send where the player is, `north` degrees up from the courier.
async fn tail(proof: &Proof, ask: &Ask, north: f64) -> i64 {
    let gps = Some(GpsFix { lat: COURIER.lat + north, lon: COURIER.lon, accuracy_m: 5.0, age_ms: 0 });
    let recorded = submissions::record_answer(proof, "red", ask, Answer { text: None, gps }, unix_now()).await;
    let recorded = recorded.unwrap_or_else(|e| panic!("{e}"));
    let id = recorded.id;
    proof.announce(recorded);
    id
}

/// Wait for `submission` to leave `pending`: its status, and what the team reads.
async fn judged(proof: &Proof, submission: i64) -> (String, Option<String>) {
    let judged = async {
        loop {
            let (status, reason): (String, Option<String>) =
                sqlx::query_as("SELECT status, reason FROM submissions WHERE id = ?")
                    .bind(submission)
                    .fetch_one(&proof.flow.pool)
                    .await
                    .unwrap();
            if status != "pending" {
                return (status, reason);
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), judged).await.expect("the worker judges it")
}

async fn rule(proof: &Proof, submission: i64, ruling: GmRuling) {
    let settled = review::settle(proof, 1, submission, ruling, unix_now()).await;
    proof.publish(settled.unwrap_or_else(|e| panic!("{e}")));
}

/// The names of the messages sent since last asked.
fn sent(bus: &mut Receiver<BusMessage>) -> Vec<String> {
    std::iter::from_fn(|| bus.try_recv().ok()).map(|message| message.event.name().to_string()).collect()
}

fn refused<T>(result: Result<T>) -> String {
    match result {
        Ok(_) => panic!("it should have been refused"),
        Err(e) => e.to_string(),
    }
}

#[tokio::test]
async fn a_photo_scores_and_gives_the_next_team_to_catch() {
    let proof = playing().await;
    let red = hunting(&proof, RED, "photo").await;
    let now = unix_now();

    // The game says who may send what.
    let as_blue = Ask { team: BLUE, ..red.clone() };
    assert!(refused(submissions::issue_token(&proof, "blue", &as_blue, now).await).contains("isn't your hunt"));
    let mut wrong = red.clone();
    wrong.subject.step = "net".into();
    assert!(refused(submissions::issue_token(&proof, "red", &wrong, now).await).contains("no such way"));
    wrong.subject.asked_by = "ransom".into();
    assert!(refused(submissions::issue_token(&proof, "red", &wrong, now).await).contains("asks for proof as \"ransom\""));

    let mut bus = proof.flow.events.subscribe();
    let photo = snap(&proof, "red", &red).await;
    assert_eq!(judged(&proof, photo).await, ("needs_review".into(), None));
    assert!(refused(submissions::issue_token(&proof, "red", &red, now).await).contains("already waiting"));
    let mut conn = proof.flow.pool.acquire().await.unwrap();
    let queue = review::queue(&proof, &mut conn, 1).await.unwrap();
    drop(conn);
    let [item] = &queue[..] else { panic!("one waits: {queue:?}") };
    assert_eq!((item.id, &item.subject, item.team_name.as_str()), (photo, &red.subject, "Red"));
    assert_eq!(item.why, "No Decision Model is configured");
    assert_eq!(item.checks.last().unwrap().question, "Is there a team in the photo?");

    // Only the team that sent it sees it, until it has caught someone.
    let seen_by = |session: &'static str| {
        let proof = proof.clone();
        async move { submissions::media_for(&proof, None, Some(session), photo, now).await.unwrap().is_some() }
    };
    assert!(seen_by("red").await && !seen_by("blue").await);
    rule(&proof, photo, GmRuling::Approve { option: None }).await;
    assert!(seen_by("blue").await && !seen_by("green").await);
    assert_eq!(judged(&proof, photo).await, ("approved".into(), Some("Next, catch Green".into())));
    let messages = sent(&mut bus);
    assert_eq!(messages.iter().filter(|name| *name == "review_queue_changed").count(), 2, "{messages:?}");
    assert!(messages.contains(&"scores_changed".into()));

    let mut conn = proof.flow.pool.acquire().await.unwrap();
    assert_eq!(proof.flow.score(&mut conn, 1, RED, now).await.unwrap(), 1);
    drop(conn);
    assert!(refused(submissions::issue_token(&proof, "red", &red, now).await).contains("caught them already"));
    // The next hunt starts afresh.
    let next = hunting(&proof, RED, "photo").await;
    assert_ne!(next.subject.id, red.subject.id);
    let photo = snap(&proof, "red", &next).await;
    judged(&proof, photo).await;

    // The game can stop wanting it at any time.
    let mut conn = proof.flow.pool.acquire().await.unwrap();
    assert!(submissions::withdraw(&mut conn, &next).await.unwrap(), "it was in the queue");
    drop(conn);
    assert_eq!(judged(&proof, photo).await.0, "cancelled");
}

#[tokio::test]
async fn a_place_that_moves_is_judged_where_the_game_says_it_is() {
    let proof = playing().await;
    let red = hunting(&proof, RED, "tail").await;
    let far = tail(&proof, &red, 0.01).await;
    let (status, reason) = judged(&proof, far).await;
    assert_eq!((status.as_str(), reason.as_deref()), ("rejected", Some("You weren't within 50 m of the courier.")));

    // A pause takes nothing from the time to appeal.
    let until = || async {
        sqlx::query_scalar::<_, Option<i64>>("SELECT appeal_until FROM submissions WHERE id = ?")
            .bind(far)
            .fetch_one(&proof.flow.pool)
            .await
            .unwrap()
            .unwrap()
    };
    let before = until().await;
    proof.flow.pause_game(1).await.unwrap();
    assert!(refused(submissions::record_appeal(&proof, "red", 1, RED, far, unix_now()).await).contains("running"));
    sqlx::query("UPDATE game_sessions SET paused_at = paused_at - 60").execute(&proof.flow.pool).await.unwrap();
    proof.flow.resume_game(1).await.unwrap();
    assert!((60..65).contains(&(until().await - before)));

    // The Gamemaster has the last word.
    let appealed = submissions::record_appeal(&proof, "red", 1, RED, far, unix_now()).await;
    proof.announce(appealed.unwrap_or_else(|e| panic!("{e}")));
    rule(&proof, far, GmRuling::Reject { reason: "Not even close".into() }).await;
    assert_eq!(judged(&proof, far).await, ("rejected".into(), Some("Not even close".into())));
    let again = submissions::record_appeal(&proof, "red", 1, RED, far, unix_now()).await;
    assert!(refused(again).contains("Only an automatic rejection"));

    let near = tail(&proof, &red, 0.0).await;
    assert_eq!(judged(&proof, near).await, ("approved".into(), Some("Next, catch Green".into())));
}

/// Proof asks whoever wants it, so its code never names what's in a game.
#[test]
fn proof_names_nothing_of_a_game() {
    const WORDS: [&str; 9] =
        ["thebox", "hunter", "hunted", "immunity", "challenge", "curse", "powerup", "gpstag", "card"];
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let (mut named, mut paths) = (Vec::new(), ["src", "style", "schema.sql"].map(|path| root.join(path)).to_vec());
    while let Some(path) = paths.pop() {
        if path.is_dir() {
            paths.extend(std::fs::read_dir(path).unwrap().map(|entry| entry.unwrap().path()));
            continue;
        }
        let comment = if path.extension().is_some_and(|e| e == "sql") { "--" } else { "//" };
        for (at, line) in std::fs::read_to_string(&path).unwrap().lines().enumerate() {
            // `card` is also the UI kit's class for a panel.
            let code = line.split(comment).next().unwrap().replace("class=\"card ", "");
            let code = code.to_lowercase().replace([' ', '_', '-'], "").replace("discard", "");
            if WORDS.iter().any(|word| code.contains(word)) {
                named.push(format!("{}:{}: {}", path.display(), at + 1, line.trim()));
            }
        }
    }
    assert!(named.is_empty(), "ask whoever wants the proof instead:\n{}", named.join("\n"));
}
