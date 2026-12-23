//! Google Maps' places, through the Places API (New). It knows a city better
//! than OpenStreetMap does, but its rules only let the game keep a place's ID.
//! So a report keeps that, and the name is asked for again each time a player
//! opens it. Google Maps is credited wherever the name shows.
use std::time::Duration;

use card_studio::gps::Position;
use serde::Deserialize;

use super::{client, Found, REACH_M};
use crate::{models::GooglePlace, server::config::ServerConfig};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Place {
    #[serde(default)]
    id: String,
    display_name: Option<Text>,
    location: Option<LatLng>,
    #[serde(default)]
    primary_type: String,
    #[serde(default)]
    business_status: String,
    #[serde(default)]
    attributions: Vec<Attribution>,
}

#[derive(Deserialize)]
struct Text {
    #[serde(default)]
    text: String,
}

#[derive(Clone, Copy, Deserialize)]
struct LatLng {
    #[serde(default)]
    latitude: f64,
    #[serde(default)]
    longitude: f64,
}

/// Someone whose data Google used, to be credited beside it.
#[derive(Deserialize)]
struct Attribution {
    #[serde(default)]
    provider: String,
}

impl Place {
    fn named(self) -> Option<GooglePlace> {
        let name = self.display_name?.text.trim().to_string();
        let providers = self.attributions.into_iter().map(|a| a.provider).filter(|p| !p.trim().is_empty()).collect();
        (!name.is_empty()).then_some(GooglePlace { name, providers })
    }
}

/// What Google calls a restaurant, besides a `thai_restaurant` and the like.
/// Some pubs are only down as a bar.
const RESTAURANTS: [&str; 12] = [
    "restaurant", "bistro", "diner", "steak_house", "noodle_shop", "pub", "irish_pub", "gastropub", "brewpub", "bar",
    "bar_and_grill", "sports_bar",
];

/// The Google types a card's `place_type` stands for.
fn types(place_type: &str) -> Vec<&str> {
    match place_type {
        "restaurant" | "restaurants" => RESTAURANTS.to_vec(),
        "cafe" | "cafes" | "coffee" => vec!["cafe", "coffee_shop"],
        "food" => [&RESTAURANTS[..], &["cafe", "coffee_shop", "fast_food_restaurant", "meal_takeaway"]].concat(),
        "fast_food" => vec!["fast_food_restaurant"],
        "grocery" => vec!["supermarket"],
        "station" => vec!["train_station"],
        other => vec![other],
    }
}

/// Whether a place that's mainly a `main_type` is a `place_type`. Google also
/// calls a supermarket or a café a restaurant if it sells meals.
fn counts(place_type: &str, main_type: &str) -> bool {
    match place_type {
        "restaurant" | "restaurants" => {
            RESTAURANTS.contains(&main_type) || (main_type.ends_with("_restaurant") && main_type != "fast_food_restaurant")
        }
        _ => true,
    }
}

/// The nearest few places to `at`, and where they are.
pub(super) async fn nearby(config: &ServerConfig, key: &str, at: Position, place_type: &str) -> Result<Vec<(Position, Found)>, String> {
    #[derive(Deserialize)]
    struct Nearby {
        #[serde(default)]
        places: Vec<Place>,
    }
    let place_type = place_type.trim().to_ascii_lowercase();
    let body = serde_json::json!({
        "includedTypes": types(&place_type),
        // The most there can be, since the nearest may not count.
        "maxResultCount": 20,
        "rankPreference": "DISTANCE",
        "locationRestriction": {"circle": {"center": {"latitude": at.lat, "longitude": at.lon}, "radius": REACH_M}},
    });
    let request = client(patience(config))?
        .post(format!("{}/v1/places:searchNearby", base(config)))
        .json(&body);
    let mask = "places.id,places.displayName,places.location,places.primaryType,places.businessStatus,places.attributions";
    let found: Nearby = ask(request, key, mask).await?;
    Ok(found
        .places
        .into_iter()
        .filter(|place| !place.id.is_empty() && place.business_status != "CLOSED_PERMANENTLY")
        .filter(|place| counts(&place_type, &place.primary_type))
        .filter_map(|place| {
            let LatLng { latitude: lat, longitude: lon } = place.location?;
            let at = Position { lat, lon, accuracy_m: 0.0 };
            let id = place.id.clone();
            let place = place.named()?;
            at.is_valid().then_some((at, Found::Google { id, place }))
        })
        .collect())
}

/// What Google Maps calls the place `id` now.
pub async fn place(config: &ServerConfig, id: &str) -> Result<GooglePlace, String> {
    let key = config.google_places_key().ok_or("no google_places_key is set")?;
    let request = client(patience(config))?.get(format!("{}/v1/places/{id}", base(config)));
    let place: Place = ask(request, key, "displayName,attributions").await?;
    place.named().ok_or_else(|| "the place has no name".to_string())
}

fn base(config: &ServerConfig) -> &str {
    config.google_places_base.trim_end_matches('/')
}

fn patience(config: &ServerConfig) -> Duration {
    Duration::from_secs(config.places_timeout_secs.max(1))
}

/// Google's answer to `request`, with only the fields in `mask`, which also
/// set its price. An error says why in Google's words, such as a key that
/// isn't allowed to ask.
async fn ask<T: serde::de::DeserializeOwned>(request: reqwest::RequestBuilder, key: &str, mask: &str) -> Result<T, String> {
    #[derive(Deserialize)]
    struct Failure {
        error: Reason,
    }
    #[derive(Deserialize)]
    struct Reason {
        message: String,
    }
    let sent = request.header("X-Goog-Api-Key", key).header("X-Goog-FieldMask", mask).send().await;
    let resp = sent.map_err(|e| e.without_url().to_string())?;
    let status = resp.status();
    if !status.is_success() {
        let why = resp.json::<Failure>().await.map(|f| format!(": {}", f.error.message)).unwrap_or_default();
        return Err(format!("HTTP {status}{why}"));
    }
    resp.json().await.map_err(|e| e.without_url().to_string())
}
