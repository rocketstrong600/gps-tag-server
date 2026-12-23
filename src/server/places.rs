//! *Take-Out*: the nearest named place of a kind to the signature, from
//! OpenStreetMap. The services that search it are free and shared, and can be
//! too busy to answer. So [`keep_saved`] saves every place around The Box while
//! a game is on, and a play only asks when nothing saved covers it.
//!
//! Photon (`photon_url`) finds the nearest few places and is quick, so a play
//! asks it first. Overpass (`places_api_urls`) can list a whole area, which is
//! what saving needs, but is often busy.
//!
//! Only a position and the kind of place leave the server: The Box's to the
//! nearest kilometre for saving, or the signature's for a play. Only the
//! place's name reaches the player.

use std::time::Duration;

use card_studio::gps::{distance_m, Position};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

use super::{ai::latest_box_fix, config::ServerConfig, state::AppState, unix_now};

/// How far from the signature a place can be.
const REACH_M: f64 = 1500.0;
/// How far around The Box places are saved.
const SAVED_M: f64 = 6000.0;
/// They're saved again before The Box gets this close to the edge of what they
/// cover, which leaves room for a *Projection*.
const ROOM_M: f64 = 1500.0;
/// Restaurants come and go slowly.
const FRESH_SECS: i64 = 30 * 24 * 60 * 60;
/// How often to look for places that need saving, and the longest wait after
/// the map services fail.
const CHECK_EVERY: Duration = Duration::from_secs(30);
const LONGEST_WAIT: Duration = Duration::from_secs(10 * 60);
/// Nobody is waiting on a save, and it asks for more than a play does.
const SAVE_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Deserialize)]
struct OverpassResponse {
    #[serde(default)]
    elements: Vec<OverpassElement>,
    /// Says why when a query gave up part-way, which still counts as a 200.
    #[serde(default)]
    remark: Option<String>,
}

#[derive(Deserialize)]
struct OverpassElement {
    #[serde(default)]
    lat: Option<f64>,
    #[serde(default)]
    lon: Option<f64>,
    #[serde(default)]
    center: Option<OverpassCenter>,
    #[serde(default)]
    tags: Option<Tags>,
}

#[derive(Deserialize)]
struct OverpassCenter {
    lat: f64,
    lon: f64,
}

#[derive(Deserialize)]
struct Tags {
    #[serde(default)]
    name: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Place {
    name: String,
    lat: f64,
    lon: f64,
}

impl Place {
    fn new(name: Option<String>, lat: f64, lon: f64) -> Option<Self> {
        let name = name?.trim().to_string();
        let place = Self { name, lat, lon };
        (!place.name.is_empty() && place.position().is_valid()).then_some(place)
    }

    fn position(&self) -> Position {
        Position { lat: self.lat, lon: self.lon, accuracy_m: 0.0 }
    }
}

impl OverpassElement {
    fn place(self) -> Option<Place> {
        let (lat, lon) = match (self.lat, self.lon, self.center) {
            (Some(lat), Some(lon), _) => (lat, lon),
            (_, _, Some(c)) => (c.lat, c.lon),
            _ => return None,
        };
        Place::new(self.tags?.name, lat, lon)
    }
}

/// The OpenStreetMap tag a card's `place_type` stands for: its key, and the
/// values that will do.
fn osm_tag(place_type: &str) -> (&'static str, Vec<String>) {
    let raw = place_type.trim().to_ascii_lowercase();
    let (key, values): (_, &[&str]) = match raw.as_str() {
        // A pub or a hotel's bistro serves meals, but the map only calls it a pub.
        "restaurant" | "restaurants" => ("amenity", &["restaurant", "pub"]),
        "cafe" | "cafes" | "coffee" => ("amenity", &["cafe"]),
        "food" => ("amenity", &["restaurant", "pub", "cafe", "fast_food"]),
        "park" => ("leisure", &["park"]),
        "supermarket" | "grocery" => ("shop", &["supermarket"]),
        "bakery" => ("shop", &["bakery"]),
        "bus_stop" => ("highway", &["bus_stop"]),
        "station" | "train_station" => ("railway", &["station"]),
        other => {
            let safe: String = other
                .chars()
                .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '_')
                .collect();
            let value = if safe.is_empty() { "restaurant".to_string() } else { safe };
            return ("amenity", vec![value]);
        }
    };
    (key, values.iter().map(|v| v.to_string()).collect())
}

/// The name of the nearest `place_type` within 1.5 km of `origin`, or why not
/// in words for the player.
pub async fn nearest(pool: &SqlitePool, config: &ServerConfig, origin: Position, place_type: &str) -> Result<String, String> {
    if !origin.is_valid() {
        return Err("The Box hasn't said where it is yet.".to_string());
    }
    let places = match saved(pool, origin, REACH_M, place_type, 0).await {
        Ok(Some(places)) => places,
        found => {
            if let Err(e) = found {
                eprintln!("Couldn't read the saved places: {e}");
            }
            look_up(config, origin, place_type).await.map_err(|e| {
                eprintln!("Place lookup failed: {e}");
                "The map service is too busy to answer. Your card is still in your hand, so try again in a few minutes."
                    .to_string()
            })?
        }
    };
    places
        .into_iter()
        .map(|place| (distance_m(origin, place.position()), place.name))
        .filter(|(away, _)| *away <= REACH_M)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, name)| name)
        .ok_or_else(|| format!("There's no {} within 1.5 km of The Box.", place_type.replace('_', " ")))
}

/// The places nearest `origin`, asked for there and then.
async fn look_up(config: &ServerConfig, origin: Position, place_type: &str) -> Result<Vec<Place>, String> {
    let patience = Duration::from_secs(config.places_timeout_secs.max(1));
    let photon = match nearby(&config.photon_url, patience, origin, place_type).await {
        Ok(places) => return Ok(places),
        Err(e) => e,
    };
    fetch(&config.places_api_urls, patience, origin, REACH_M, place_type)
        .await
        .map_err(|e| format!("{}: {photon}; {e}", config.photon_url))
}

/// Saved places that take in everything within `reach_m` of `at`, if any were
/// saved since `since`.
async fn saved(pool: &SqlitePool, at: Position, reach_m: f64, place_type: &str, since: i64) -> Result<Option<Vec<Place>>, sqlx::Error> {
    let areas: Vec<(i64, f64, f64, f64)> = sqlx::query_as(
        "SELECT id, lat, lon, radius_m FROM saved_places WHERE place_type = ? AND saved_at >= ? ORDER BY saved_at DESC, id DESC",
    )
    .bind(place_type)
    .bind(since)
    .fetch_all(pool)
    .await?;
    let covering = areas
        .into_iter()
        .find(|&(_, lat, lon, radius_m)| distance_m(at, Position { lat, lon, accuracy_m: 0.0 }) + reach_m <= radius_m);
    let Some((id, ..)) = covering else { return Ok(None) };
    let json: String = sqlx::query_scalar("SELECT places_json FROM saved_places WHERE id = ?")
        .bind(id)
        .fetch_one(pool)
        .await?;
    Ok(serde_json::from_str(&json).ok())
}

/// Keep the places the active game's cards may ask for saved, as The Box moves
/// around. Call once, after the state is built.
pub fn keep_saved(state: AppState) {
    tokio::spawn(async move {
        let mut wait = CHECK_EVERY;
        loop {
            tokio::time::sleep(wait).await;
            let Some((at, _)) = latest_box_fix(&state) else { continue };
            wait = match save_around(&state.pool, &state.server_config.places_api_urls, at, unix_now()).await {
                Ok(()) => CHECK_EVERY,
                Err(e) => {
                    let next = (wait * 2).min(LONGEST_WAIT);
                    eprintln!("Couldn't save places for Take-Out, trying again in {} s: {e}", next.as_secs());
                    next
                }
            };
        }
    });
}

/// Save what the active game's cards may ask for around `at`, unless it's
/// saved already.
async fn save_around(pool: &SqlitePool, urls: &[String], at: Position, now: i64) -> Result<(), String> {
    let kinds: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT json_extract(e.value, '$.place_type')
         FROM game_sessions g JOIN game_cards c ON c.game_id = g.id, json_each(c.definition_json, '$.effects') e
         WHERE g.is_active = 1 AND g.status <> 'completed' AND json_extract(e.value, '$.type') = 'nearest_place'",
    )
    .fetch_all(pool)
    .await
    .map_err(|e| e.to_string())?;
    // To the nearest hundredth of a degree, about a kilometre.
    let hundredth = |deg: f64| (deg * 100.0).round() / 100.0;
    let centre = Position { lat: hundredth(at.lat), lon: hundredth(at.lon), accuracy_m: 0.0 };
    // One kind that can't be saved doesn't hold up the others.
    let mut failed = Vec::new();
    for kind in kinds {
        let fresh = saved(pool, at, REACH_M + ROOM_M, &kind, now - FRESH_SECS).await.map_err(|e| e.to_string())?;
        if fresh.is_some() {
            continue;
        }
        let places = match fetch(urls, SAVE_TIMEOUT, centre, SAVED_M, &kind).await {
            Ok(places) if !places.is_empty() => places,
            // A service missing its map says there's nothing there, and saving
            // that would hide the real ones for a month.
            Ok(_) => {
                failed.push(format!("no named {kind} within {:.0} km", SAVED_M / 1000.0));
                continue;
            }
            Err(e) => {
                failed.push(e);
                continue;
            }
        };
        let json = serde_json::to_string(&places).map_err(|e| e.to_string())?;
        sqlx::query("INSERT INTO saved_places(place_type, lat, lon, radius_m, places_json, saved_at) VALUES (?, ?, ?, ?, ?, ?)")
            .bind(&kind)
            .bind(centre.lat)
            .bind(centre.lon)
            .bind(SAVED_M)
            .bind(json)
            .bind(now)
            .execute(pool)
            .await
            .map_err(|e| e.to_string())?;
        println!("Saved {} places ({kind}) for Take-Out", places.len());
    }
    match failed.is_empty() {
        true => Ok(()),
        false => Err(failed.join("; ")),
    }
}

fn client(patience: Duration) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(patience)
        .user_agent("gps-tag-server/0.1")
        .build()
        .map_err(|e| format!("couldn't build the HTTP client: {e}"))
}

/// `sent`'s answer as JSON. Errors leave out the address, which holds a
/// position. One can also come as a web page with a 200.
async fn answer<T: serde::de::DeserializeOwned>(sent: Result<reqwest::Response, reqwest::Error>) -> Result<T, String> {
    let resp = sent.map_err(|e| e.without_url().to_string())?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status()));
    }
    resp.json().await.map_err(|e| e.without_url().to_string())
}

/// The few places nearest `at` from a Photon server's `/reverse`.
async fn nearby(url: &str, patience: Duration, at: Position, place_type: &str) -> Result<Vec<Place>, String> {
    #[derive(Deserialize)]
    struct Found {
        features: Vec<Feature>,
    }
    #[derive(Deserialize)]
    struct Feature {
        geometry: Geometry,
        properties: Tags,
    }
    #[derive(Deserialize)]
    struct Geometry {
        coordinates: [f64; 2],
    }
    let (key, values) = osm_tag(place_type);
    let include = values.iter().map(|v| format!("osm.{key}.{v}")).collect::<Vec<_>>().join(",");
    let sent = client(patience)?
        .get(url)
        .query(&[
            ("lat", at.lat.to_string()),
            ("lon", at.lon.to_string()),
            ("radius", (REACH_M / 1000.0).to_string()),
            ("include", include),
            // The nearest may have no name.
            ("limit", "20".to_string()),
        ])
        .send()
        .await;
    let found: Found = answer(sent).await?;
    Ok(found
        .features
        .into_iter()
        .filter_map(|f| {
            let [lon, lat] = f.geometry.coordinates;
            Place::new(f.properties.name, lat, lon)
        })
        .collect())
}

/// Every named `place_type` within `reach_m` of `at`, from the first of the
/// Overpass servers `urls` to answer.
async fn fetch(urls: &[String], patience: Duration, at: Position, reach_m: f64, place_type: &str) -> Result<Vec<Place>, String> {
    let mut failures = Vec::new();
    for url in urls {
        match fetch_from(url, patience, at, reach_m, place_type).await {
            Ok(places) => return Ok(places),
            Err(e) => failures.push(format!("{url}: {e}")),
        }
    }
    Err(match failures.is_empty() {
        true => "no places_api_urls are set".to_string(),
        false => failures.join("; "),
    })
}

async fn fetch_from(url: &str, patience: Duration, at: Position, reach_m: f64, place_type: &str) -> Result<Vec<Place>, String> {
    let (key, values) = osm_tag(place_type);
    let filter = format!(r#"["{key}"~"^({})$"](around:{reach_m:.0},{},{})"#, values.join("|"), at.lat, at.lon);
    let query = format!("[out:json][timeout:{}];(node{filter};way{filter};);out center tags;", patience.as_secs().max(1));
    let sent = client(patience)?.post(url).form(&[("data", query)]).send().await;
    let body: OverpassResponse = answer(sent).await?;
    if let Some(remark) = body.remark.filter(|r| r.contains("error")) {
        return Err(remark);
    }
    Ok(body.elements.into_iter().filter_map(OverpassElement::place).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    const BOX: Position = Position { lat: -16.9186, lon: 145.7781, accuracy_m: 0.0 };
    const NOW: i64 = 1_800_000_000;
    /// Refuses every connection.
    const DOWN: &str = "http://127.0.0.1:9/api/interpreter";
    const TWO_PLACES: &str = r#"{"elements": [
        { "lat": -16.9186, "lon": 145.7782, "tags": {} },
        { "lat": -16.9210, "lon": 145.7781, "tags": { "name": "Far Cafe" } },
        { "center": { "lat": -16.9189, "lon": 145.7781 }, "tags": { "name": "Close Bistro" } }
    ]}"#;

    /// A map service that gives `body` to the first request, and then stops.
    async fn answering(status: &str, body: &str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let resp = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        tokio::spawn(async move {
            if let Ok((mut stream, _)) = listener.accept().await {
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf).await;
                let _ = stream.write_all(resp.as_bytes()).await;
            }
        });
        format!("http://{addr}/api/interpreter")
    }

    async fn pool() -> SqlitePool {
        let pool = sqlx::sqlite::SqlitePoolOptions::new().max_connections(1).connect("sqlite::memory:").await.unwrap();
        sqlx::migrate!().run(&pool).await.unwrap();
        pool
    }

    /// With Photon down, so the Overpass servers `urls` are asked.
    fn asking(urls: &[&str]) -> ServerConfig {
        ServerConfig {
            photon_url: DOWN.to_string(),
            places_api_urls: urls.iter().map(|u| u.to_string()).collect(),
            places_timeout_secs: 3,
            ..ServerConfig::default()
        }
    }

    #[tokio::test]
    async fn the_nearest_named_place_answers_from_the_first_service_that_does() {
        let pool = pool().await;
        let busy = answering("502 Bad Gateway", "busy").await;
        let page = answering("200 OK", "<html>runtime error</html>").await;
        let gave_up = answering("200 OK", r#"{"elements": [], "remark": "runtime error: Query timed out"}"#).await;
        let good = answering("200 OK", TWO_PLACES).await;
        let config = asking(&[&busy, &page, &gave_up, &good]);
        assert_eq!(nearest(&pool, &config, BOX, "restaurant").await.unwrap(), "Close Bistro");
    }

    #[tokio::test]
    async fn photon_is_asked_first() {
        let photon = answering("200 OK", r#"{"type": "FeatureCollection", "features": [
            {"type": "Feature", "properties": {"osm_value": "cafe"}, "geometry": {"type": "Point", "coordinates": [145.7781, -16.9186]}},
            {"type": "Feature", "properties": {"name": "Photon Pizza"}, "geometry": {"type": "Point", "coordinates": [145.7781, -16.9190]}}
        ]}"#).await;
        let config = ServerConfig { photon_url: photon, ..asking(&[DOWN]) };
        assert_eq!(nearest(&pool().await, &config, BOX, "restaurant").await.unwrap(), "Photon Pizza");
    }

    #[tokio::test]
    async fn a_player_hears_that_its_busy_or_that_theres_nothing_near() {
        let pool = pool().await;
        let busy = nearest(&pool, &asking(&[DOWN]), BOX, "restaurant").await.unwrap_err();
        assert!(busy.contains("too busy") && busy.contains("still in your hand"), "{busy}");
        let empty = answering("200 OK", r#"{"elements": []}"#).await;
        let none = nearest(&pool, &asking(&[&empty]), BOX, "fast_food").await.unwrap_err();
        assert_eq!(none, "There's no fast food within 1.5 km of The Box.");
    }

    #[tokio::test]
    async fn saved_places_answer_while_the_services_are_down() {
        let pool = pool().await;
        let save = |url: String, now: i64| {
            let pool = pool.clone();
            async move { save_around(&pool, &[url], BOX, now).await }
        };
        // Nothing to save until a game is on with a card that asks.
        save(DOWN.into(), NOW).await.unwrap();
        for sql in [
            "INSERT INTO game_sessions(id, game_name, is_active, status, spectator_code, claim_code)
             VALUES (1, 'Test', 1, 'running', 's', 'c')",
            r#"INSERT INTO game_cards(game_id, pack_id, card_key, kind, category, template_key, definition_json)
               VALUES (1, 'p', 'take-out', 'powerup', 'Hunter', 'powerup',
                       '{"effects": [{"type": "nearest_place", "place_type": "restaurant"}]}')"#,
        ] {
            sqlx::raw_sql(sql).execute(&pool).await.unwrap();
        }
        assert!(save(DOWN.into(), NOW).await.is_err());
        // An empty answer isn't saved: it may be a service without its map.
        assert!(save(answering("200 OK", r#"{"elements": []}"#).await, NOW).await.is_err());
        save(answering("200 OK", TWO_PLACES).await, NOW).await.unwrap();

        // From here on nothing answers, and nothing needs to.
        let down = asking(&[DOWN]);
        save(DOWN.into(), NOW + 60).await.unwrap();
        assert_eq!(nearest(&pool, &down, BOX, "restaurant").await.unwrap(), "Close Bistro");
        let south = Position { lat: -16.9211, ..BOX };
        assert_eq!(nearest(&pool, &down, south, "restaurant").await.unwrap(), "Far Cafe");
        // Covered, but with nothing in reach.
        let away = Position { lat: -16.9520, ..BOX };
        assert_eq!(nearest(&pool, &down, away, "restaurant").await.unwrap_err(), "There's no restaurant within 1.5 km of The Box.");
        // Past the edge it has to ask.
        let beyond = Position { lat: -17.0, ..BOX };
        assert!(nearest(&pool, &down, beyond, "restaurant").await.unwrap_err().contains("too busy"));
        // A month on they're due again, but still answer until then.
        assert!(save(DOWN.into(), NOW + FRESH_SECS + 1).await.is_err());
        assert_eq!(nearest(&pool, &down, BOX, "restaurant").await.unwrap(), "Close Bistro");
    }
}
