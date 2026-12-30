//! The nearest named place of a kind to somewhere, such as a restaurant, from
//! Google Maps when there's a key for it ([`google`]), or else from
//! OpenStreetMap.
//!
//! The services that search OpenStreetMap are free and shared, and can be too
//! busy to answer. So [`keep_saved`] saves every place around the game while
//! it's on, and [`nearest`] only asks when nothing saved covers it.
//!
//! Photon finds the nearest few places and is quick, so it's asked first.
//! Overpass can list a whole area, which is what saving needs, but is often
//! busy.
//!
//! Only a position and the kind of place leave the server: where the game is
//! to the nearest kilometre for saving, or `origin` for a look-up.

use std::time::Duration;

use flow::{
    gps::{distance_m, Position},
    server::unix_now,
};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

use super::Map;
use crate::model::GooglePlace;

pub mod google;

/// How far away [`nearest`] looks.
pub const REACH_M: f64 = 1500.0;
/// How far around the game places are saved.
const SAVED_M: f64 = 6000.0;
/// They're saved again before the game gets this close to the edge of what
/// they cover, so it can ask about somewhere a little way off.
const ROOM_M: f64 = 1500.0;
/// Restaurants come and go slowly.
const FRESH_SECS: i64 = 30 * 24 * 60 * 60;
/// How often to look for places that need saving, and the longest wait after
/// the map services fail.
const CHECK_EVERY: Duration = Duration::from_secs(30);
const LONGEST_WAIT: Duration = Duration::from_secs(10 * 60);
/// Nobody is waiting on a save, and it asks for more than a look-up does.
const SAVE_TIMEOUT: Duration = Duration::from_secs(30);

/// The map services to ask. The app fills this in from its own settings.
#[derive(Clone, Default)]
pub struct Services {
    /// Google Maps Platform key for the Places API (New), which is asked first.
    /// Without one it's all OpenStreetMap.
    pub google_key: Option<String>,
    /// Base URL of the Places API.
    pub google_base: String,
    /// The Photon server to ask for the nearest place on OpenStreetMap.
    pub photon_url: String,
    /// Overpass servers to save places from, and to ask if Photon doesn't
    /// answer, tried in order.
    pub overpass_urls: Vec<String>,
    /// How long each may take to answer while someone waits.
    pub patience: Duration,
    /// What the app calls itself to them.
    pub user_agent: String,
}

/// Why [`nearest`] has no place to give, for the game to put in its own words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoPlace {
    /// `origin` isn't anywhere.
    NoOrigin,
    /// No service answered, so it's worth trying again.
    Busy,
    /// There isn't one within [`REACH_M`].
    NoneNear,
}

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

/// The place [`nearest`] found.
#[derive(Clone, Debug, PartialEq)]
pub enum Found {
    /// From OpenStreetMap, which lets the game keep the name.
    Osm(String),
    /// From Google Maps, which only lets it keep the ID.
    Google { id: String, place: GooglePlace },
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

/// The OpenStreetMap tag a game's `place_type` stands for: its key, and the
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

/// The nearest `place_type` within [`REACH_M`] of `origin`.
pub async fn nearest(pool: &SqlitePool, services: &Services, origin: Position, place_type: &str) -> Result<Found, NoPlace> {
    if !origin.is_valid() {
        return Err(NoPlace::NoOrigin);
    }
    if let Some(key) = &services.google_key {
        match google::nearby(services, key, origin, place_type).await {
            Ok(places) => return closest(origin, places),
            Err(e) => eprintln!("Google Maps place lookup failed, so asking OpenStreetMap: {e}"),
        }
    }
    let places = match saved(pool, origin, REACH_M, place_type, 0).await {
        Ok(Some(places)) => places,
        found => {
            if let Err(e) = found {
                eprintln!("Couldn't read the saved places: {e}");
            }
            look_up(services, origin, place_type).await.map_err(|e| {
                eprintln!("Place lookup failed: {e}");
                NoPlace::Busy
            })?
        }
    };
    let places = places.into_iter().map(|place| (place.position(), Found::Osm(place.name)));
    closest(origin, places)
}

/// Whichever of `places` is nearest `origin`, if any is in reach.
fn closest(origin: Position, places: impl IntoIterator<Item = (Position, Found)>) -> Result<Found, NoPlace> {
    places
        .into_iter()
        .map(|(at, found)| (distance_m(origin, at), found))
        .filter(|(away, _)| *away <= REACH_M)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, found)| found)
        .ok_or(NoPlace::NoneNear)
}

/// The places nearest `origin` on OpenStreetMap, asked for there and then.
async fn look_up(services: &Services, origin: Position, place_type: &str) -> Result<Vec<Place>, String> {
    let photon = match nearby(services, origin, place_type).await {
        Ok(places) => return Ok(places),
        Err(e) => e,
    };
    fetch(services, services.patience, origin, REACH_M, place_type)
        .await
        .map_err(|e| format!("{}: {photon}; {e}", services.photon_url))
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

/// Keep the places the game may ask for saved
/// ([`MapRules::places_to_save`](super::MapRules::places_to_save)), as it moves
/// around. Call once, after the state is built.
pub fn keep_saved(map: Map, services: Services) {
    tokio::spawn(async move {
        let mut wait = CHECK_EVERY;
        loop {
            tokio::time::sleep(wait).await;
            let Some(at) = map.rules.near().await else { continue };
            wait = match save_wanted(&map, &services, at).await {
                Ok(()) => CHECK_EVERY,
                Err(e) => {
                    let next = (wait * 2).min(LONGEST_WAIT);
                    eprintln!("Couldn't save places, trying again in {} s: {e}", next.as_secs());
                    next
                }
            };
        }
    });
}

/// To the nearest hundredth of a degree, about a kilometre.
pub fn hundredth(deg: f64) -> f64 {
    (deg * 100.0).round() / 100.0
}

/// Save what the game may ask for around `at`.
async fn save_wanted(map: &Map, services: &Services, at: Position) -> Result<(), String> {
    let pool = &map.flow.pool;
    let mut conn = pool.acquire().await.map_err(|e| e.to_string())?;
    let kinds = map.rules.places_to_save(&mut conn).await.map_err(|e| e.to_string())?;
    drop(conn);
    save_around(pool, services, &kinds, at, unix_now()).await
}

/// Save every one of `kinds` around `at`, unless it's saved already.
async fn save_around(pool: &SqlitePool, services: &Services, kinds: &[String], at: Position, now: i64) -> Result<(), String> {
    let centre = Position { lat: hundredth(at.lat), lon: hundredth(at.lon), accuracy_m: 0.0 };
    // One kind that can't be saved doesn't hold up the others.
    let mut failed = Vec::new();
    for kind in kinds {
        let fresh = saved(pool, at, REACH_M + ROOM_M, kind, now - FRESH_SECS).await.map_err(|e| e.to_string())?;
        if fresh.is_some() {
            continue;
        }
        let places = match fetch(services, SAVE_TIMEOUT, centre, SAVED_M, kind).await {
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
            .bind(kind)
            .bind(centre.lat)
            .bind(centre.lon)
            .bind(SAVED_M)
            .bind(json)
            .bind(now)
            .execute(pool)
            .await
            .map_err(|e| e.to_string())?;
        println!("Saved {} places ({kind})", places.len());
    }
    match failed.is_empty() {
        true => Ok(()),
        false => Err(failed.join("; ")),
    }
}

/// Asks a map service, for an app called `user_agent`.
pub fn client(user_agent: &str, patience: Duration) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(patience)
        .user_agent(user_agent)
        .build()
        .map_err(|e| format!("couldn't build the HTTP client: {e}"))
}

/// `sent`'s answer as JSON. Errors leave out the address, which holds a
/// position. One can also come as a web page with a 200.
pub async fn answer<T: serde::de::DeserializeOwned>(sent: Result<reqwest::Response, reqwest::Error>) -> Result<T, String> {
    let resp = sent.map_err(|e| e.without_url().to_string())?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status()));
    }
    resp.json().await.map_err(|e| e.without_url().to_string())
}

/// The few places nearest `at` from the Photon server's `/reverse`.
async fn nearby(services: &Services, at: Position, place_type: &str) -> Result<Vec<Place>, String> {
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
    let sent = client(&services.user_agent, services.patience)?
        .get(&services.photon_url)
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
/// Overpass servers to answer.
async fn fetch(services: &Services, patience: Duration, at: Position, reach_m: f64, place_type: &str) -> Result<Vec<Place>, String> {
    let client = client(&services.user_agent, patience)?;
    let mut failures = Vec::new();
    for url in &services.overpass_urls {
        match fetch_from(&client, url, patience, at, reach_m, place_type).await {
            Ok(places) => return Ok(places),
            Err(e) => failures.push(format!("{url}: {e}")),
        }
    }
    Err(match failures.is_empty() {
        true => "no Overpass servers are set".to_string(),
        false => failures.join("; "),
    })
}

async fn fetch_from(
    client: &reqwest::Client,
    url: &str,
    patience: Duration,
    at: Position,
    reach_m: f64,
    place_type: &str,
) -> Result<Vec<Place>, String> {
    let (key, values) = osm_tag(place_type);
    let filter = format!(r#"["{key}"~"^({})$"](around:{reach_m:.0},{},{})"#, values.join("|"), at.lat, at.lon);
    let query = format!("[out:json][timeout:{}];(node{filter};way{filter};);out center tags;", patience.as_secs().max(1));
    let sent = client.post(url).form(&[("data", query)]).send().await;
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

    const HERE: Position = Position { lat: -16.9186, lon: 145.7781, accuracy_m: 0.0 };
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
        for schema in [flow::server::SCHEMA, crate::server::SCHEMA] {
            sqlx::raw_sql(schema).execute(&pool).await.unwrap();
        }
        pool
    }

    /// With Photon down, so the Overpass servers `urls` are asked.
    fn asking(urls: &[&str]) -> Services {
        Services {
            photon_url: DOWN.to_string(),
            overpass_urls: urls.iter().map(|u| u.to_string()).collect(),
            patience: Duration::from_secs(3),
            ..Services::default()
        }
    }

    #[tokio::test]
    async fn the_nearest_named_place_answers_from_the_first_service_that_does() {
        let pool = pool().await;
        let busy = answering("502 Bad Gateway", "busy").await;
        let page = answering("200 OK", "<html>runtime error</html>").await;
        let gave_up = answering("200 OK", r#"{"elements": [], "remark": "runtime error: Query timed out"}"#).await;
        let good = answering("200 OK", TWO_PLACES).await;
        let services = asking(&[&busy, &page, &gave_up, &good]);
        assert_eq!(nearest(&pool, &services, HERE, "restaurant").await.unwrap(), Found::Osm("Close Bistro".into()));
    }

    #[tokio::test]
    async fn photon_is_asked_first() {
        let photon = answering("200 OK", r#"{"type": "FeatureCollection", "features": [
            {"type": "Feature", "properties": {"osm_value": "cafe"}, "geometry": {"type": "Point", "coordinates": [145.7781, -16.9186]}},
            {"type": "Feature", "properties": {"name": "Photon Pizza"}, "geometry": {"type": "Point", "coordinates": [145.7781, -16.9190]}}
        ]}"#).await;
        let services = Services { photon_url: photon, ..asking(&[DOWN]) };
        assert_eq!(nearest(&pool().await, &services, HERE, "restaurant").await.unwrap(), Found::Osm("Photon Pizza".into()));
    }

    /// With a Google key, and Photon to fall back on.
    fn with_google(google: String, photon: String) -> Services {
        Services {
            google_key: Some("test-key".into()),
            google_base: google.trim_end_matches("/api/interpreter").to_string(),
            photon_url: photon,
            ..asking(&[DOWN])
        }
    }

    #[tokio::test]
    async fn google_is_asked_before_openstreetmap() {
        let pool = pool().await;
        let google = answering("200 OK", r#"{"places": [
            {"id": "shut", "displayName": {"text": "Long Gone"}, "location": {"latitude": -16.9186, "longitude": 145.7781},
             "primaryType": "restaurant", "businessStatus": "CLOSED_PERMANENTLY"},
            {"id": "shop", "displayName": {"text": "Corner Supermarket"}, "location": {"latitude": -16.9187, "longitude": 145.7781},
             "primaryType": "supermarket", "businessStatus": "OPERATIONAL"},
            {"id": "far", "displayName": {"text": "Far Thai"}, "location": {"latitude": -16.9210, "longitude": 145.7781},
             "primaryType": "thai_restaurant", "businessStatus": "OPERATIONAL"},
            {"id": "near", "displayName": {"text": "Reef Hotel", "languageCode": "en"}, "primaryType": "bar",
             "location": {"latitude": -16.9189, "longitude": 145.7781}, "attributions": [{"provider": "Reef Guide"}]}
        ]}"#).await;
        let place = GooglePlace { name: "Reef Hotel".into(), providers: vec!["Reef Guide".into()] };
        let found = nearest(&pool, &with_google(google, DOWN.into()), HERE, "restaurant").await.unwrap();
        assert_eq!(found, Found::Google { id: "near".into(), place });

        // Nothing there is an answer too: OpenStreetMap isn't asked for another.
        let none = with_google(answering("200 OK", "{}").await, DOWN.into());
        assert_eq!(nearest(&pool, &none, HERE, "restaurant").await, Err(NoPlace::NoneNear));
    }

    #[tokio::test]
    async fn openstreetmap_answers_when_google_doesnt() {
        let refused = answering("403 Forbidden", r#"{"error": {"code": 403, "message": "Not allowed."}}"#).await;
        let photon = answering("200 OK", r#"{"features": [
            {"properties": {"name": "Photon Pizza"}, "geometry": {"coordinates": [145.7781, -16.9190]}}
        ]}"#).await;
        let services = with_google(refused, photon);
        assert_eq!(nearest(&pool().await, &services, HERE, "restaurant").await.unwrap(), Found::Osm("Photon Pizza".into()));
    }

    #[tokio::test]
    async fn a_kept_id_gets_its_name_again() {
        let ask = |body: &'static str, status: &'static str| async move {
            google::place(&with_google(answering(status, body).await, DOWN.into()), "near").await
        };
        let place = ask(r#"{"displayName": {"text": "Reef Grill"}}"#, "200 OK").await.unwrap();
        assert_eq!(place, GooglePlace { name: "Reef Grill".into(), providers: vec![] });
        let gone = ask(r#"{"error": {"code": 404, "message": "No such place."}}"#, "404 Not Found").await;
        assert_eq!(gone.unwrap_err(), "HTTP 404 Not Found: No such place.");
        assert!(ask("{}", "200 OK").await.is_err());
    }

    #[tokio::test]
    async fn busy_is_told_from_nothing_near() {
        let pool = pool().await;
        assert_eq!(nearest(&pool, &asking(&[DOWN]), HERE, "restaurant").await, Err(NoPlace::Busy));
        let empty = answering("200 OK", r#"{"elements": []}"#).await;
        assert_eq!(nearest(&pool, &asking(&[&empty]), HERE, "fast_food").await, Err(NoPlace::NoneNear));
    }

    #[tokio::test]
    async fn saved_places_answer_while_the_services_are_down() {
        let pool = pool().await;
        let save = |url: String, now: i64| {
            let pool = pool.clone();
            async move { save_around(&pool, &asking(&[&url]), &["restaurant".into()], HERE, now).await }
        };
        save_around(&pool, &asking(&[DOWN]), &[], HERE, NOW).await.unwrap();
        assert!(save(DOWN.into(), NOW).await.is_err());
        // An empty answer isn't saved: it may be a service without its map.
        assert!(save(answering("200 OK", r#"{"elements": []}"#).await, NOW).await.is_err());
        save(answering("200 OK", TWO_PLACES).await, NOW).await.unwrap();

        // From here on nothing answers, and nothing needs to.
        let down = asking(&[DOWN]);
        save(DOWN.into(), NOW + 60).await.unwrap();
        assert_eq!(nearest(&pool, &down, HERE, "restaurant").await.unwrap(), Found::Osm("Close Bistro".into()));
        let south = Position { lat: -16.9211, ..HERE };
        assert_eq!(nearest(&pool, &down, south, "restaurant").await.unwrap(), Found::Osm("Far Cafe".into()));
        // Covered, but with nothing in reach.
        let away = Position { lat: -16.9520, ..HERE };
        assert_eq!(nearest(&pool, &down, away, "restaurant").await, Err(NoPlace::NoneNear));
        // Past the edge it has to ask.
        let beyond = Position { lat: -17.0, ..HERE };
        assert_eq!(nearest(&pool, &down, beyond, "restaurant").await, Err(NoPlace::Busy));
        // A month on they're due again, but still answer until then.
        assert!(save(DOWN.into(), NOW + FRESH_SECS + 1).await.is_err());
        assert_eq!(nearest(&pool, &down, HERE, "restaurant").await.unwrap(), Found::Osm("Close Bistro".into()));
    }
}
