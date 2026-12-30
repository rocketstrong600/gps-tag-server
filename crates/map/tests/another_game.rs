//! The map with a game that isn't GPS Tag. In Assassin each team sees where the
//! team it's after was last seen, the Gamemaster sees everyone, and the nearest
//! cafe is a safe house.
#![recursion_limit = "256"]
#![cfg(feature = "ssr")]
use async_trait::async_trait;
use axum::{
    body::{to_bytes, Body},
    http::Request,
    routing::{any, get},
    Router,
};
use flow::{
    gps::Position,
    live::provide_live_events,
    server::{unix_now, view::Viewer, EventBus, Flow, Result, Rules},
};
use leptos::{prelude::*, server_fn::ServerFn};
use map::{
    api::{AdminAddSector, AdminGetLiveMap, AdminGetSectors, GetPlayerMap, GmSectors},
    events::stale,
    model::{age, Indicator, IndicatorShape, MapView, Sector},
    server::{
        places::{self, Found, NoPlace, Services},
        Map, MapRules, Marks,
    },
    ui::{GmLiveMap, PlayerMap, SectorEditor},
};
use serde::de::DeserializeOwned;
use serde_json::json;
use sqlx::{sqlite::SqlitePoolOptions, SqliteConnection};
use tower::ServiceExt;

const GAME: i64 = 1;
const OFFICE: Position = Position { lat: -27.4698, lon: 153.0251, accuracy_m: 0.0 };
const FORM: &str = "application/x-www-form-urlencoded";
/// Someone seen longer ago than this has probably moved on.
const COLD_SECS: i64 = 300;

struct Assassin;

impl Rules for Assassin {}

#[async_trait]
impl MapRules for Assassin {
    async fn marks(&self, conn: &mut SqliteConnection, game: i64, viewer: Viewer, now: i64) -> Result<Marks> {
        let after = match viewer {
            Viewer::Admin => None,
            Viewer::Player { team_id: Some(team) } => Some(team),
            _ => return Ok(Marks::default()),
        };
        let seen: Vec<(String, f64, f64, i64)> = sqlx::query_as(
            "SELECT t.team_name, s.lat, s.lon, s.seen_at FROM sightings s JOIN teams t ON t.id = s.team_id
             WHERE t.game_id = ?1 AND (?2 IS NULL OR t.id = (SELECT target_id FROM hunts WHERE team_id = ?2))
             ORDER BY t.id",
        )
        .bind(game)
        .bind(after)
        .fetch_all(conn)
        .await?;
        let indicators = seen.into_iter().map(|(name, lat, lon, seen_at)| {
            let at = Position { lat, lon, accuracy_m: 20.0 };
            let shape = IndicatorShape::Point { at, accuracy_m: at.accuracy_m };
            Indicator {
                note: Some(age(now - seen_at)),
                stale: now - seen_at > COLD_SECS,
                ..Indicator::new(name.to_lowercase(), name, "#ef4444", shape)
            }
        });
        Ok(Marks { indicators: indicators.collect(), live: true, missing: None })
    }

    async fn near(&self) -> Option<Position> {
        Some(OFFICE)
    }

    async fn places_to_save(&self, _conn: &mut SqliteConnection) -> Result<Vec<String>> {
        Ok(vec!["cafe".into()])
    }
}

/// A round being played: Red is after Blue, seen just now, and Blue is after
/// Red, seen ten minutes ago.
async fn server() -> Map {
    // One connection: each to `:memory:` would get a database of its own.
    let pool = SqlitePoolOptions::new().max_connections(1).connect("sqlite::memory:").await.unwrap();
    for schema in [
        flow::server::SCHEMA,
        map::server::SCHEMA,
        "CREATE TABLE hunts (team_id INTEGER PRIMARY KEY, target_id INTEGER NOT NULL);
         CREATE TABLE sightings (team_id INTEGER PRIMARY KEY, lat REAL NOT NULL, lon REAL NOT NULL, seen_at INTEGER NOT NULL);
         INSERT INTO game_sessions (id, game_name, is_active, status, spectator_code) VALUES (1, 'Office', 1, 'running', 'A');
         INSERT INTO teams (id, game_id, team_name) VALUES (1, 1, 'Red'), (2, 1, 'Blue');
         INSERT INTO players (id, game_id, team_id, player_name, phone_number, pin, number_confirmed, confirmation_code, code_expires_at)
         VALUES (1, 1, 1, 'Alex', '0400000001', '', 1, '', 0);
         INSERT INTO auth_sessions (token, player_id, is_admin) VALUES ('alex', 1, 0), ('gm', NULL, 1);
         INSERT INTO hunts VALUES (1, 2), (2, 1);
         INSERT INTO sightings VALUES (1, -27.4701, 153.0251, unixepoch() - 600), (2, -27.4695, 153.0255, unixepoch());",
    ] {
        sqlx::raw_sql(schema).execute(&pool).await.unwrap();
    }
    Map::new(Flow::new(pool, EventBus::new(), Default::default(), Assassin), Assassin)
}

/// This crate's three maps, on one page.
#[component]
fn Maps() -> impl IntoView {
    provide_live_events(stale);
    view! {
        <PlayerMap game_id=GAME />
        <GmLiveMap game_id=GAME open=true />
        <SectorEditor game_id=GAME open=true locked=false />
    }
}

fn site(map: &Map) -> Router {
    let map = map.clone();
    let given = move || {
        provide_context(map.flow.clone());
        provide_context(map.clone());
    };
    let functions = given.clone();
    let call = move |request| leptos_axum::handle_server_fns_with_context(functions.clone(), request);
    Router::new()
        .route("/", get(leptos_axum::render_app_async_with_context(given, Maps)))
        .route("/api/{*function}", any(call))
}

/// Call the server function `F` as `who` is signed in.
async fn call<F: ServerFn>(map: &Map, who: &str, kind: &str, body: String) -> std::result::Result<String, String> {
    // Leptos's own router does this for a whole site.
    let _ = any_spawner::Executor::init_tokio();
    let request = Request::post(F::PATH).header("cookie", who).header("content-type", kind).body(Body::from(body));
    let answer = site(map).oneshot(request.unwrap()).await.unwrap();
    let ok = answer.status().is_success();
    let said = String::from_utf8(to_bytes(answer.into_body(), usize::MAX).await.unwrap().into()).unwrap();
    if ok { Ok(said) } else { Err(said) }
}

fn read<T: DeserializeOwned>(answer: std::result::Result<String, String>) -> T {
    serde_json::from_str(&answer.unwrap()).unwrap()
}

/// Each mark's label, what its button adds, and whether it's old.
fn marks(view: &MapView) -> Vec<(&str, &str, bool)> {
    view.indicators.iter().map(|i| (i.label.as_str(), i.note.as_deref().unwrap(), i.stale)).collect()
}

#[tokio::test]
async fn each_team_sees_only_who_it_is_after() {
    let map = server().await;
    let red: MapView = read(call::<GetPlayerMap>(&map, "player_session=alex", FORM, String::new()).await);
    assert_eq!(marks(&red), [("Blue", "just now", false)]);
    let gm: MapView = read(call::<AdminGetLiveMap>(&map, "admin_session=gm", FORM, "game_id=1".into()).await);
    assert_eq!(marks(&gm), [("Red", "10m ago", true), ("Blue", "just now", false)]);

    assert!(call::<AdminGetLiveMap>(&map, "player_session=alex", FORM, "game_id=1".into()).await.is_err());
    assert!(call::<GetPlayerMap>(&map, "", FORM, String::new()).await.is_err());
    let mut conn = map.flow.pool.acquire().await.unwrap();
    let watching = map.view(&mut conn, GAME, Viewer::Spectator, unix_now()).await.unwrap();
    assert!(watching.indicators.is_empty(), "{watching:?}");
}

#[tokio::test]
async fn the_gamemaster_draws_a_sector_that_players_see() {
    let map = server().await;
    let before: GmSectors = read(call::<AdminGetSectors>(&map, "admin_session=gm", FORM, "game_id=1".into()).await);
    assert_eq!(before, GmSectors { sectors: vec![], near: vec![[OFFICE.lon, OFFICE.lat]] });

    let mut bus = map.flow.events.subscribe();
    let kitchen = json!({
        "game_id": GAME,
        "name": " Kitchen ",
        "outline": [[153.025, -27.470], [153.026, -27.470], [153.026, -27.469]],
    });
    let refused = call::<AdminAddSector>(&map, "player_session=alex", "application/json", kitchen.to_string()).await;
    assert!(refused.is_err());
    let drawn: Sector = read(call::<AdminAddSector>(&map, "admin_session=gm", "application/json", kitchen.to_string()).await);
    assert_eq!(drawn.name, "Kitchen");
    assert_eq!(stale(&bus.try_recv().unwrap().event), [map::events::MapFeed::Sectors(GAME).into()]);
    let red: MapView = read(call::<GetPlayerMap>(&map, "player_session=alex", FORM, String::new()).await);
    assert_eq!(red.sectors, [drawn]);
}

#[tokio::test]
async fn the_nearest_cafe_is_a_safe_house() {
    let map = server().await;
    let pool = &map.flow.pool;
    let nearest = |at| async move { places::nearest(pool, &Services::default(), at, "cafe").await };
    assert_eq!(nearest(OFFICE).await, Err(NoPlace::Busy), "nothing is saved, and there's nothing to ask");
    sqlx::raw_sql(
        r#"INSERT INTO saved_places(place_type, lat, lon, radius_m, places_json, saved_at) VALUES ('cafe', -27.47, 153.03, 6000,
           '[{"name": "Bean There", "lat": -27.4700, "lon": 153.0260}, {"name": "Far Brew", "lat": -27.4750, "lon": 153.0251}]', 0)"#,
    )
    .execute(pool)
    .await
    .unwrap();
    assert_eq!(nearest(OFFICE).await, Ok(Found::Osm("Bean There".into())));
    let suburbs = Position { lat: -27.45, ..OFFICE };
    assert_eq!(nearest(suburbs).await, Err(NoPlace::NoneNear));
}

#[tokio::test]
async fn the_maps_open_on_a_page_of_their_own() {
    let map = server().await;
    let _ = any_spawner::Executor::init_tokio();
    let request = Request::get("/").header("cookie", "admin_session=gm").body(Body::empty()).unwrap();
    let answer = site(&map).oneshot(request).await.unwrap();
    let page = String::from_utf8(to_bytes(answer.into_body(), usize::MAX).await.unwrap().into()).unwrap();
    for shown in ["class=\"hud-map\"", "Live map", "The parts of the map that players see and choose spots in."] {
        assert!(page.contains(shown), "no {shown:?} in {page}");
    }
}

/// The game says what's on its map, so this code never names what's in one.
#[test]
fn map_names_nothing_of_a_game() {
    const WORDS: [&str; 12] = [
        "thebox", "hunter", "hunted", "immunity", "challenge", "curse", "powerup", "gpstag", "card", "echo", "decoy",
        "signature",
    ];
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let (mut named, mut paths) = (Vec::new(), ["src", "style", "schema.sql"].map(|path| root.join(path)).to_vec());
    while let Some(path) = paths.pop() {
        if path.is_dir() {
            paths.extend(std::fs::read_dir(path).unwrap().map(|entry| entry.unwrap().path()));
            continue;
        }
        let comment = match path.extension().and_then(|e| e.to_str()) {
            Some("sql") => "--",
            Some("css") => "/*",
            _ => "//",
        };
        for (at, line) in std::fs::read_to_string(&path).unwrap().lines().enumerate() {
            // `card` is also the UI kit's class for a panel.
            let code = line.split(comment).next().unwrap().replace("class=\"card ", "").replace("gm-live-map-card", "");
            let code = code.to_lowercase().replace("discard", "").replace([' ', '_', '-'], "");
            if WORDS.iter().any(|word| code.contains(word)) {
                named.push(format!("{}:{}: {}", path.display(), at + 1, line.trim()));
            }
        }
    }
    assert!(named.is_empty(), "ask the game instead:\n{}", named.join("\n"));
}
