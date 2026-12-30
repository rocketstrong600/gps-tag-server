//! Messages with a game that isn't GPS Tag. In Assassin each team is texted who
//! to catch, and its time to do it runs from when it knows. The office phone
//! sends the texts and can't make calls.
#![recursion_limit = "256"]
#![cfg(feature = "ssr")]
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

use async_trait::async_trait;
use axum::{
    body::{to_bytes, Body},
    http::Request,
    routing::get,
    Router,
};
use flow::{
    live::provide_live_events,
    server::{
        rules::{After, Tx},
        EventBus, Flow, Result, Rules,
    },
    ui::AdminRoster,
};
use leptos::prelude::*;
use messages::{
    events::stale,
    model::{Entry, Status},
    server::{queue_code_tx, queue_team_tx, Carrier, Messages, Outgoing, Worker},
    ui::{QueuePanel, TeamForm},
};
use sqlx::sqlite::SqlitePoolOptions;
use tower::ServiceExt;

const GAME: i64 = 1;
const RED: i64 = 1;
const KIM: i64 = 2;

#[derive(Default)]
struct Assassin {
    messages: Worker,
}

#[async_trait]
impl Rules for Assassin {
    async fn send_code(&self, tx: &mut Tx, player: i64) -> Result<After> {
        queue_code_tx(tx, player).await?;
        let messages = self.messages.clone();
        Ok(Box::new(move |flow| messages.changed(flow)))
    }
}

/// The phone at the office, and what it has sent.
#[derive(Clone, Default)]
struct OfficePhone {
    charged: Arc<AtomicBool>,
    sent: Arc<Mutex<Vec<String>>>,
}

#[async_trait]
impl Carrier for OfficePhone {
    fn ready(&self) -> bool {
        self.charged.load(Ordering::Relaxed)
    }

    async fn text(&self, to: &str, text: &str) -> std::result::Result<(), String> {
        self.sent.lock().unwrap().push(format!("{to}: {text}"));
        Ok(())
    }

    fn code_text(&self, code: &str) -> String {
        format!("Agent, your code is {code}")
    }

    async fn delivered(&self, tx: &mut Tx, _game: i64, timer: i64, now: i64) -> Result<After> {
        sqlx::query("UPDATE timed_effects SET awaiting_notice = 0, started_at = ? WHERE id = ? AND awaiting_notice")
            .bind(now)
            .bind(timer)
            .execute(&mut **tx)
            .await?;
        Ok(Box::new(|flow| flow.timers_changed(GAME)))
    }
}

/// A server for Assassin with a round being played. Red has Alex, whose phone is
/// confirmed, and Kim, whose isn't.
async fn server() -> (Flow, Worker, Messages, OfficePhone) {
    // One connection: each to `:memory:` would get a database of its own.
    let pool = SqlitePoolOptions::new().max_connections(1).connect("sqlite::memory:").await.unwrap();
    for part in [flow::server::tables(), messages::server::tables()] {
        part.run(&pool).await.unwrap();
    }
    sqlx::raw_sql(
        "INSERT INTO game_sessions (id, game_name, is_active, status, spectator_code) VALUES (1, 'Office', 1, 'running', 'A');
         INSERT INTO teams (id, game_id, team_name) VALUES (1, 1, 'Red');
         INSERT INTO players (id, game_id, team_id, player_name, phone_number, pin, number_confirmed, confirmation_code, code_expires_at)
         VALUES (1, 1, 1, 'Alex', '0400000001', '', 1, '', 0), (2, 1, 1, 'Kim', '0400000002', '', 0, '4821', unixepoch() + 900);
         INSERT INTO timed_effects (id, game_id, kind, effect_type, label, target_team_id, duration_secs, remaining_secs, awaiting_notice)
         VALUES (7, 1, 'hunt', 'hunt', 'Catch Blue', 1, 600, 600, 1);
         INSERT INTO auth_sessions (token, player_id, is_admin) VALUES ('gm', NULL, 1);",
    )
    .execute(&pool)
    .await
    .unwrap();
    let rules = Assassin::default();
    let (worker, phone) = (rules.messages.clone(), OfficePhone::default());
    let flow = Flow::new(pool, EventBus::new(), Default::default(), rules);
    let messages = Messages::new(flow.clone(), worker.clone(), phone.clone());
    messages.start();
    (flow, worker, messages, phone)
}

/// Wait until the queue has nothing left to send.
async fn drained(messages: &Messages) -> Vec<Entry> {
    let waiting = |status| matches!(status, Status::Pending | Status::Sending);
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let list = messages.list_recent(25).await.unwrap();
            if !list.iter().any(|entry| waiting(entry.item.status)) {
                return list;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the queue is sent")
}

#[tokio::test]
async fn a_text_goes_once_something_can_send_it_and_starts_its_timer() {
    let (flow, worker, messages, phone) = server().await;
    let started = || async {
        let timer = "SELECT started_at IS NOT NULL FROM timed_effects WHERE id = 7";
        sqlx::query_scalar::<_, bool>(timer).fetch_one(&flow.pool).await.unwrap()
    };

    let mut tx = flow.pool.begin().await.unwrap();
    let texted = queue_team_tx(&mut tx, GAME, RED, "target", Outgoing::Sms("Catch Blue"), Some(7)).await.unwrap();
    assert_eq!(texted, 1, "Kim's number may be mistyped");
    let after = flow.rules.send_code(&mut tx, KIM).await.unwrap();
    tx.commit().await.unwrap();
    after(&flow);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(phone.sent.lock().unwrap().is_empty() && !started().await, "the phone is flat");

    phone.charged.store(true, Ordering::Relaxed);
    worker.changed(&flow);
    let list = drained(&messages).await;
    assert_eq!(*phone.sent.lock().unwrap(), ["0400000001: Catch Blue", "0400000002: Agent, your code is 4821"]);
    assert!(started().await);
    assert!(!list.iter().any(|entry| entry.item.body.contains("4821")), "the list never shows a code");
}

#[tokio::test]
async fn a_game_without_calls_sends_the_text_instead() {
    let (_, _, messages, phone) = server().await;
    phone.charged.store(true, Ordering::Relaxed);
    messages.enqueue_call(Some(GAME), "0400000001", "briefing.wav", Some("Read your briefing")).await.unwrap();
    let list = drained(&messages).await;
    let said: Vec<_> = list.iter().map(|e| (e.item.status, e.item.last_error.as_deref())).collect();
    assert_eq!(said, [(Status::Sent, None), (Status::Failed, Some("This game can't make calls"))]);
    assert_eq!(*phone.sent.lock().unwrap(), ["0400000001: Read your briefing"]);
}

/// Both of this crate's panels, on the Gamemaster's page.
#[component]
fn Panels() -> impl IntoView {
    provide_live_events(stale);
    let roster: AdminRoster = LocalResource::new(|| flow::api::teams::get_admin_roster(GAME));
    provide_context(roster);
    view! {
        <QueuePanel from="the office phone" />
        <TeamForm game_id=GAME team_id=RED from="the office phone" />
    }
}

#[tokio::test]
async fn the_gamemaster_sees_what_was_sent() {
    let (flow, _, messages, phone) = server().await;
    phone.charged.store(true, Ordering::Relaxed);
    messages.enqueue_team_sms(GAME, RED, "Gamemaster: Lunch at noon").await.unwrap();
    drained(&messages).await;
    // Leptos's own router does this for a whole site.
    let _ = any_spawner::Executor::init_tokio();
    let given = move || {
        provide_context(flow.clone());
        provide_context(messages.clone());
    };
    let page = Router::<()>::new().route("/", get(leptos_axum::render_app_async_with_context(given, Panels)));
    let request = Request::get("/").header("cookie", "admin_session=gm").body(Body::empty()).unwrap();
    let answer = page.oneshot(request).await.unwrap();
    let page = String::from_utf8(to_bytes(answer.into_body(), usize::MAX).await.unwrap().into()).unwrap();
    for shown in ["Sent from the office phone.", "Red · 0400000001", "Gamemaster: Lunch at noon", "Alex · sent"] {
        assert!(page.contains(shown), "no {shown:?} in {page}");
    }
}

/// The game says what it sends and what with, so this code never names what's
/// in one.
#[test]
fn messages_names_nothing_of_a_game() {
    const WORDS: [&str; 9] =
        ["thebox", "hunter", "hunted", "immunity", "challenge", "curse", "powerup", "gpstag", "card"];
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let (mut named, mut paths) = (Vec::new(), ["src", "migrations"].map(|path| root.join(path)).to_vec());
    while let Some(path) = paths.pop() {
        if path.is_dir() {
            paths.extend(std::fs::read_dir(path).unwrap().map(|entry| entry.unwrap().path()));
            continue;
        }
        let comment = if path.extension().is_some_and(|e| e == "sql") { "--" } else { "//" };
        for (at, line) in std::fs::read_to_string(&path).unwrap().lines().enumerate() {
            // `card` is also the UI kit's class for a panel.
            let code = line.split(comment).next().unwrap().replace("class=\"card ", "");
            let code = code.to_lowercase().replace([' ', '_', '-'], "");
            if WORDS.iter().any(|word| code.contains(word)) {
                named.push(format!("{}:{}: {}", path.display(), at + 1, line.trim()));
            }
        }
    }
    assert!(named.is_empty(), "ask the game instead:\n{}", named.join("\n"));
}
