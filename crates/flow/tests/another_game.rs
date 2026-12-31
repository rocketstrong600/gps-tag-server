//! Flow with a game that isn't GPS Tag. In Assassin each team is given another
//! to catch and scores a point for every catch. There's nothing to hold and no
//! cards, and points only ever come from the ledger.
#![cfg(feature = "ssr")]
#![recursion_limit = "256"]
use std::{sync::LazyLock, time::Duration};

use async_trait::async_trait;
use axum::{
    body::{to_bytes, Body},
    http::{Request, Response},
    Router as Server,
};
use flow::{
    api::auth::CreatePlayer,
    live::provide_live_events,
    model::{Game, GameStatus, LedgerAdjustment, LedgerCurrency, TeamAllocRule},
    server::{
        events::BusMessage,
        games::{self, NewGame, Own},
        invites,
        ledger::{self, Entry, Standing},
        log::game_log,
        rules::{nothing, After, Tx},
        scores::scoreboard,
        team_photos, teams,
        timers::{self, NewTimer},
        unix_now,
        view::Viewer,
        Config, EventBus, Flow, Result, Rules,
    },
    ui::{provide_screens, AdminGamePage, AdminHome, HomePage, Screens, SpectatorPage, Words},
};
use leptos::{config::LeptosOptions, prelude::*, server_fn::ServerFn};
use leptos_axum::{generate_route_list, AxumRouteListing, LeptosRoutes};
use leptos_router::{
    components::{Route, Router, Routes},
    path, SsrMode,
};
use serde_json::{json, Map, Value};
use sqlx::{sqlite::SqlitePoolOptions, SqliteConnection};
use tokio::sync::broadcast::Receiver;
use tower::ServiceExt;

/// Words that only GPS Tag has.
const GPS_TAG: [&str; 8] = ["thebox", "hunter", "hunted", "immunity", "challenge", "curse", "powerup", "gpstag"];

fn names_gps_tag(text: &str) -> bool {
    let text = text.to_lowercase().replace([' ', '_', '-'], "");
    GPS_TAG.iter().any(|word| text.contains(word))
}

const HIDING: &str = "hiding";

struct Assassin;

#[async_trait]
impl Rules for Assassin {
    /// Everyone sees what a catch is worth.
    async fn extra(&self, conn: &mut SqliteConnection, game: &Game) -> Result<Map<String, Value>> {
        let points: i64 = sqlx::query_scalar("SELECT catch_points FROM game_sessions WHERE id = ?")
            .bind(game.id)
            .fetch_one(conn)
            .await?;
        Ok(Map::from_iter([("catch_points".into(), json!(points))]))
    }

    /// Give each team the next one to catch, in a ring.
    async fn started(&self, tx: &mut Tx, game: &Game) -> Result<After> {
        teams::pick_random_team_tx(tx, game.id).await?;
        sqlx::query(
            "INSERT INTO targets (team_id, target_id)
             SELECT id, coalesce((SELECT min(n.id) FROM teams n WHERE n.game_id = t.game_id AND n.id > t.id),
                                 (SELECT min(f.id) FROM teams f WHERE f.game_id = t.game_id))
             FROM teams t WHERE game_id = ?",
        )
        .bind(game.id)
        .execute(&mut **tx)
        .await?;
        Ok(nothing())
    }

    /// A team that hides until its time is up gets a point for it.
    async fn expire(&self, tx: &mut Tx, game: i64, now: i64) -> Result<After> {
        let ended = timers::expire_due(tx, game, now).await?;
        if ended.is_empty() {
            return Ok(nothing());
        }
        for timer in ended {
            if let (HIDING, Some(team)) = (timer.effect_type.as_str(), timer.target_team_id) {
                ledger::record(tx, points(game, team, 1, "Stayed hidden")).await?;
            }
        }
        Ok(Box::new(move |flow| flow.timers_changed(game)))
    }
}

fn points(game: i64, team: i64, delta: i64, reason: &str) -> Entry<'_> {
    Entry { game, team, currency: LedgerCurrency::Score, delta, reason, source: "catch", source_id: None, now: unix_now() }
}

fn hide(team: i64, secs: i64) -> NewTimer<'static> {
    NewTimer {
        kind: HIDING,
        effect_type: HIDING,
        label: "Hiding",
        instructions: Some("Stay out of sight"),
        consequence: None,
        target: Some(team),
        source: None,
        secs,
    }
}

/// A server for Assassin, with its own table and column beside Flow's.
async fn server() -> Flow {
    // One connection: each to `:memory:` would get a database of its own.
    let pool = SqlitePoolOptions::new().max_connections(1).connect("sqlite::memory:").await.unwrap();
    flow::server::tables().run(&pool).await.unwrap();
    sqlx::raw_sql(
        "ALTER TABLE game_sessions ADD COLUMN catch_points INTEGER NOT NULL DEFAULT 1;
         CREATE TABLE targets (
             team_id INTEGER PRIMARY KEY REFERENCES teams(id) ON DELETE CASCADE,
             target_id INTEGER NOT NULL REFERENCES teams(id) ON DELETE CASCADE);",
    )
    .execute(&pool)
    .await
    .unwrap();
    Flow::new(pool, EventBus::new(), Config::default(), Assassin)
}

async fn new_game(flow: &Flow, name: &str) -> i64 {
    let game = NewGame {
        name,
        team_alloc_rule: TeamAllocRule::Auto,
        max_teams: Some(2),
        starting_cash: 40,
        time_zone: "Australia/Brisbane",
    };
    let mut conn = flow.pool.acquire().await.unwrap();
    games::create(&mut conn, game, &[("catch_points", Own::Int(3))]).await.unwrap()
}

async fn sign_up(flow: &Flow, game: i64, names: &[&str]) {
    for name in names {
        sqlx::query(
            "INSERT INTO players (game_id, player_name, phone_number, pin, confirmation_code, number_confirmed)
             VALUES (?, ?, ?, 'x', '', 1)",
        )
        .bind(game)
        .bind(name)
        .bind(name)
        .execute(&flow.pool)
        .await
        .unwrap();
    }
}

async fn add_timer(flow: &Flow, game: i64, timer: NewTimer<'_>) -> Result<i64> {
    let mut tx = flow.pool.begin().await?;
    let id = timers::add(&mut tx, game, timer, unix_now()).await?;
    tx.commit().await?;
    flow.timers_changed(game);
    Ok(id)
}

/// A timer's status, and the time it had left when it last started or stopped.
async fn timer(flow: &Flow, id: i64) -> (String, i64) {
    sqlx::query_as("SELECT status, remaining_secs FROM timed_effects WHERE id = ?")
        .bind(id)
        .fetch_one(&flow.pool)
        .await
        .unwrap()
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
async fn another_game_runs_from_start_to_end() {
    let flow = server().await;
    let mut bus = flow.events.subscribe();
    let game = new_game(&flow, "Office").await;

    // Nothing starts before it's the active game with somebody in it.
    assert!(refused(flow.start_game(game).await).contains("Activate this game"));
    flow.activate(Some(game)).await.unwrap();
    assert!(refused(flow.start_game(game).await).contains("at least one team"));
    assert_eq!(sent(&mut bus), ["active_game_changed"]);

    // The teams are drawn at the start. The rules hand out targets in the same change.
    sign_up(&flow, game, &["Alex", "Kim", "Robin", "Sam"]).await;
    let started = flow.start_game(game).await.unwrap();
    assert_eq!((started.status, &started.extra["catch_points"]), (GameStatus::Running, &json!(3)));
    assert_eq!(sent(&mut bus), ["game_changed"]);
    let targets: Vec<(i64, i64)> =
        sqlx::query_as("SELECT team_id, target_id FROM targets ORDER BY team_id").fetch_all(&flow.pool).await.unwrap();
    let [(red, _), (blue, _)] = targets[..] else { panic!("two teams were drawn: {targets:?}") };
    assert_eq!(targets, [(red, blue), (blue, red)]);

    // A catch is points in the ledger. A penalty takes no more than there is.
    let mut conn = flow.pool.acquire().await.unwrap();
    ledger::record(&mut conn, points(game, red, 3, "Caught Blue")).await.unwrap();
    let score = flow.score(&mut conn, game, red, unix_now()).await.unwrap();
    let fine = points(game, red, -5, "Out of bounds");
    let fined = ledger::record_score(&mut conn, fine, score, |asked, took| flow.rules.capped(asked, took)).await.unwrap();
    assert_eq!(fined, LedgerAdjustment { currency: LedgerCurrency::Score, requested: -5, applied: -3 });
    let reason: String =
        sqlx::query_scalar("SELECT reason FROM team_ledger ORDER BY id DESC").fetch_one(&mut *conn).await.unwrap();
    assert_eq!(reason, "Out of bounds (-5 capped to -3: the team's whole score)");
    drop(conn);

    // A timer waits out a pause, with every other clock in the game.
    let long = add_timer(&flow, game, hide(blue, 600)).await.unwrap();
    sent(&mut bus);
    flow.pause_game(game).await.unwrap();
    assert!(refused(flow.pause_game(game).await).contains("Only a running game"));
    let (status, left) = timer(&flow, long).await;
    assert!(status == "active" && (598..=600).contains(&left));
    assert_eq!(timers::next_due(&flow.pool).await.unwrap(), None);
    flow.resume_game(game).await.unwrap();
    assert!(timers::next_due(&flow.pool).await.unwrap().is_some());

    // The scheduler runs a short one out by itself, and the rules pay for it.
    flow.start();
    let short = add_timer(&flow, game, hide(blue, 1)).await.unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while timer(&flow, short).await.0 == "active" {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the scheduler ends it");

    // The end calls off what's left, and the scores stay.
    sent(&mut bus);
    assert_eq!(flow.complete_game(game).await.unwrap().status, GameStatus::Completed);
    assert_eq!(sent(&mut bus).last().unwrap(), "game_changed");
    assert_eq!(timer(&flow, long).await.0, "cancelled");
    let standings = ledger::standings(&mut flow.pool.acquire().await.unwrap(), game).await.unwrap();
    let standing = |score| Standing { cash: 40, score };
    assert_eq!(standings.into_iter().collect::<Vec<_>>(), [(red, standing(0)), (blue, standing(1))]);
    let mut conn = flow.pool.acquire().await.unwrap();
    let over = games::game_on(&mut *conn, game).await.unwrap().unwrap();
    let blues = Viewer::Player { team_id: Some(blue) };
    let board = scoreboard(&*flow.rules, &mut conn, &over, blues, unix_now()).await.unwrap();
    let lines: Vec<_> = board.teams.iter().map(|t| (t.team_id, t.total(board.server_now), t.cash)).collect();
    assert_eq!(lines, [(blue, 1, Some(40)), (red, 0, None)]);
    // The log is in the game's own words, without what the others have to spend.
    let log = game_log(&*flow.rules, &mut conn, &over, blues, 60, unix_now()).await.unwrap();
    assert!(log.active_effects.is_empty());
    let mut said: Vec<_> = log.entries.iter().map(|e| [&*e.badge, &*e.title, &*e.detail].join(" | ")).collect();
    said.sort();
    let name = |id| board.teams.iter().find(|t| t.team_id == id).unwrap().team_name.clone();
    let (red, blue_id, blue) = (name(red), blue, name(blue));
    assert_eq!(said, [
        format!("Catch | {red} +3 points | Caught Blue"),
        format!("Catch | {red} -3 points | Out of bounds (-5 capped to -3: the team's whole score)"),
        format!("Catch | {blue} +1 point | Stayed hidden"),
        format!("Hiding | Hiding on {blue} | 1 s"),
        format!("Hiding | Hiding on {blue} | 10 min"),
        format!("Start | {blue} +$40 | Starting cash"),
        format!("cancelled | Hiding cancelled ({blue}) | Ended (cancelled)"),
        format!("expired | Hiding expired ({blue}) | Ended (expired)"),
    ]);
    drop(conn);
    assert!(refused(add_timer(&flow, game, hide(blue_id, 5)).await).contains("running or paused"));

    // Nothing of a deleted game stays, in the game's own tables either.
    flow.delete_game(game).await.unwrap();
    let left: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM teams) + (SELECT count(*) FROM team_ledger)
              + (SELECT count(*) FROM timed_effects) + (SELECT count(*) FROM targets)",
    )
    .fetch_one(&flow.pool)
    .await
    .unwrap();
    assert_eq!(left, 0);
}

#[tokio::test]
async fn switching_games_pauses_the_one_being_played() {
    let flow = server().await;
    let (first, second) = (new_game(&flow, "First").await, new_game(&flow, "Second").await);
    flow.activate(Some(first)).await.unwrap();
    sign_up(&flow, first, &["Alex", "Kim"]).await;
    flow.start_game(first).await.unwrap();
    let mut bus = flow.events.subscribe();

    assert!(refused(flow.activate(Some(99)).await).contains("not found"));
    // Picking the same game again leaves it running.
    flow.activate(Some(first)).await.unwrap();
    assert!(sent(&mut bus).is_empty());
    flow.activate(Some(second)).await.unwrap();
    assert_eq!(sent(&mut bus), ["active_game_changed"]);
    let mut conn = flow.pool.acquire().await.unwrap();
    let old = games::game_on(&mut *conn, first).await.unwrap().unwrap();
    assert_eq!((old.status, old.is_active), (GameStatus::Paused, false));
    assert_eq!(games::active_game_on(&mut *conn).await.unwrap().unwrap().id, second);
    drop(conn);
    assert!(refused(flow.resume_game(first).await).contains("Activate this game"));
}

struct AssassinScreens;

impl Screens for AssassinScreens {
    fn words(&self) -> Words {
        Words { game: "Assassin", scores: "Catches", score: "catches" }
    }

    fn new_game(&self) -> AnyView {
        view! { <button>"Make a round of Assassin"</button> }.into_any()
    }
}

/// Assassin's whole site: Flow's pages and nothing else.
#[component]
fn Site() -> impl IntoView {
    provide_live_events(|_| Vec::new());
    provide_screens(AssassinScreens);
    view! {
        <Router>
            <Routes fallback=|| "Not found">
                <Route path=path!("/") view=HomePage ssr=SsrMode::Async />
                <Route path=path!("/spectate/:code") view=SpectatorPage ssr=SsrMode::Async />
                <Route path=path!("/admin") view=AdminHome ssr=SsrMode::Async />
                <Route path=path!("/admin/game/:id") view=AdminGamePage ssr=SsrMode::Async />
            </Routes>
        </Router>
    }
}

/// Listing the routes stops every page in the process from loading its data, so
/// it's done once, before the first page opens.
static ROUTES: LazyLock<Vec<AxumRouteListing>> = LazyLock::new(|| generate_route_list(Site));

/// What the web server answers to `request`.
async fn ask(flow: &Flow, request: Request<Body>) -> Response<Body> {
    let options = LeptosOptions::builder().output_name("assassin").build();
    let given = flow.clone();
    Server::new()
        .leptos_routes_with_context(&options, ROUTES.clone(), move || provide_context(given.clone()), Site)
        .with_state(options)
        .merge(invites::routes().with_state(flow.clone()))
        .oneshot(request)
        .await
        .unwrap()
}

async fn text(answer: Response<Body>) -> String {
    String::from_utf8(to_bytes(answer.into_body(), usize::MAX).await.unwrap().into()).unwrap()
}

/// The page at `address`, for whoever has `cookie`.
async fn page(flow: &Flow, address: &str, cookie: &str) -> String {
    let answer = ask(flow, Request::get(address).header("cookie", cookie).body(Body::empty()).unwrap()).await;
    assert_eq!(answer.status(), 200, "{address}");
    text(answer).await
}

#[tokio::test]
async fn another_game_has_every_page() {
    let flow = server().await;
    let game = new_game(&flow, "Office").await;
    let gm_page = format!("/admin/game/{game}");
    flow.activate(Some(game)).await.unwrap();
    sign_up(&flow, game, &["Alex", "Kim"]).await;
    sqlx::query("INSERT INTO auth_sessions (token, player_id, is_admin) VALUES ('alex', 1, 0), ('gm', NULL, 1)")
        .execute(&flow.pool)
        .await
        .unwrap();
    let code: String =
        sqlx::query_scalar("SELECT spectator_code FROM game_sessions").fetch_one(&flow.pool).await.unwrap();
    let (alex, gm) = ("player_session=alex", "admin_session=gm");
    let mut pages = Vec::new();
    let mut open = async |address: &str, cookie: &str, says: &[&str]| {
        let page = page(&flow, address, cookie).await;
        for words in says {
            assert!(page.contains(words), "{address} should say {words:?}:\n{page}");
        }
        pages.push(page);
    };

    open("/", "", &["Assassin", "Invite code"]).await;
    open("/", alex, &["Office", "Alex"]).await;
    open(&gm_page, "", &["password"]).await;
    open("/admin", gm, &["Office", "Make a round of Assassin"]).await;
    open(&gm_page, gm, &["Office", "Setup", "Random teams", "Invite players"]).await;

    flow.start_game(game).await.unwrap();
    let caught = points(game, 1, 3, "Caught Blue");
    ledger::record(&mut flow.pool.acquire().await.unwrap(), caught).await.unwrap();
    open("/", alex, &["Office", "Catches", "Caught Blue"]).await;
    open(&format!("/spectate/{code}"), "", &["Office", "Catches", "Caught Blue"]).await;
    open(&format!("{gm_page}?tab=live"), gm, &["Office", "Catches", "Live", "Log"]).await;

    flow.complete_game(game).await.unwrap();
    open("/", alex, &["Catches", "Caught Blue"]).await;

    let leaks: Vec<_> = pages.iter().flat_map(|page| page.split('<')).filter(|text| names_gps_tag(text)).collect();
    assert!(leaks.is_empty(), "{leaks:#?}");
}

/// Everyone playing can see who's on each team. Nobody else can.
#[tokio::test]
async fn only_players_see_team_photos() {
    let flow = server().await;
    let (game, other) = (new_game(&flow, "Office").await, new_game(&flow, "Other").await);
    sign_up(&flow, game, &["Alex", "New"]).await;
    sign_up(&flow, other, &["Kim"]).await;
    sqlx::raw_sql(
        "INSERT INTO teams (id, game_id, team_name, photo_version, photo_jpeg, photo_bubble) VALUES (1, 1, 'Red', 3, 'full', 'small');
         UPDATE players SET number_confirmed = 0 WHERE player_name = 'New';
         INSERT INTO auth_sessions (token, player_id, is_admin) VALUES ('alex', 1, 0), ('new', 2, 0), ('kim', 3, 0), ('gm', NULL, 1);
         INSERT INTO auth_sessions (token, player_id, created_at) VALUES ('old', 1, 0);",
    )
    .execute(&flow.pool)
    .await
    .unwrap();
    let get = async |address: &str, cookie: &str| {
        let photos = team_photos::routes().with_state(flow.clone());
        let request = Request::get(address).header("cookie", cookie).body(Body::empty()).unwrap();
        let answer = photos.oneshot(request).await.unwrap();
        (answer.status().as_u16(), text(answer).await)
    };
    for (address, photo) in [("/api/team-photo/1/1/3", "full"), ("/api/team-photo/1/1/3/small", "small")] {
        for cookie in ["player_session=alex", "admin_session=gm", "admin_session=x; player_session=alex"] {
            assert_eq!(get(address, cookie).await, (200, photo.into()), "{cookie}");
        }
        for cookie in ["", "player_session=new", "player_session=kim", "player_session=old", "player_session=gm"] {
            assert_eq!(get(address, cookie).await.0, 404, "{cookie}");
        }
    }
    assert_eq!(get("/api/team-photo/1/1/2", "player_session=alex").await.0, 404);
}

/// Someone who only finds the address learns nothing of the game, can't sign up
/// and can't have a code sent to anyone.
#[tokio::test]
async fn nobody_signs_up_without_an_invite() {
    let flow = server().await;
    let game = new_game(&flow, "Office").await;
    flow.activate(Some(game)).await.unwrap();
    let invite = "SELECT invite_code FROM game_sessions";
    let code: String = sqlx::query_scalar(invite).fetch_one(&flow.pool).await.unwrap();
    let sign_up = async |name: &str, cookie: &str| {
        let form = format!("game_id={game}&player_name={name}&phone_contact=0400000001&pin=1234");
        let request = Request::post(CreatePlayer::PATH)
            .header("content-type", "application/x-www-form-urlencoded")
            .header("accept", "application/json")
            .header("cookie", cookie)
            .body(Body::from(form))
            .unwrap();
        text(ask(&flow, request).await).await
    };

    for (cookie, says) in [("", "New players need an invite"), ("game_invite=WRONG", "Your invite doesn’t work")] {
        let page = page(&flow, "/", cookie).await;
        assert!(page.contains(says) && !page.contains("Office"), "{page}");
        assert!(sign_up("Alex", cookie).await.contains("invite to sign up"));
    }
    // A game nobody made an invite for can't be joined by having none.
    sqlx::query("UPDATE game_sessions SET invite_code = ''").execute(&flow.pool).await.unwrap();
    assert!(sign_up("Alex", "game_invite=").await.contains("invite to sign up"));
    sqlx::query("UPDATE game_sessions SET invite_code = ?").bind(&code).execute(&flow.pool).await.unwrap();

    // The link hands over the code, however it was typed.
    let link = format!("/join/{}", code.to_lowercase());
    let answer = ask(&flow, Request::get(link).body(Body::empty()).unwrap()).await;
    assert_eq!((answer.status().as_u16(), &answer.headers()["location"]), (303, &"/".parse().unwrap()));
    let cookie = answer.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_string();
    assert_eq!(cookie, format!("game_invite={code}"));
    let page = page(&flow, "/", &cookie).await;
    assert!(page.contains("Office") && page.contains("Join game"), "{page}");
    assert!(sign_up("Alex", &cookie).await.contains("\"player_name\":\"Alex\""));
    let players: Vec<String> = sqlx::query_scalar("SELECT player_name FROM players").fetch_all(&flow.pool).await.unwrap();
    assert_eq!(players, ["Alex"]);
}

/// Flow asks the game for its rules, so its code never names what's in one, and
/// nor does the UI kit's.
#[test]
fn flow_names_nothing_of_a_game() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let paths = ["src", "style", "migrations", "../ui-kit/src", "../ui-kit/style"];
    let (mut named, mut paths) = (Vec::new(), paths.map(|path| root.join(path)).to_vec());
    while let Some(path) = paths.pop() {
        if path.is_dir() {
            paths.extend(std::fs::read_dir(path).unwrap().map(|entry| entry.unwrap().path()));
            continue;
        }
        let comment = if path.extension().is_some_and(|e| e == "sql") { "--" } else { "//" };
        for (at, line) in std::fs::read_to_string(&path).unwrap().lines().enumerate() {
            if names_gps_tag(line.split(comment).next().unwrap()) {
                named.push(format!("{}:{}: {}", path.display(), at + 1, line.trim()));
            }
        }
    }
    assert!(named.is_empty(), "ask the rules instead:\n{}", named.join("\n"));
}
