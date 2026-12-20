//! *Take-Out*: the nearest named place of a kind to the signature, from an
//! Overpass-compatible API (`places_api_url`). Only the signature's position
//! and the place kind leave the server, and only the place's name comes back
//! to the player.

use std::time::Duration;

use card_studio::gps::{distance_m, Position};
use serde::Deserialize;

#[derive(Deserialize)]
struct OverpassResponse {
    #[serde(default)]
    elements: Vec<OverpassElement>,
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
    tags: Option<OverpassTags>,
}

#[derive(Deserialize)]
struct OverpassCenter {
    lat: f64,
    lon: f64,
}

#[derive(Deserialize)]
struct OverpassTags {
    #[serde(default)]
    name: Option<String>,
}

fn overpass_filter(place_type: &str) -> String {
    let raw = place_type.trim().to_ascii_lowercase();
    match raw.as_str() {
        "restaurant" | "restaurants" => r#"["amenity"="restaurant"]"#.to_string(),
        "cafe" | "cafes" | "coffee" => r#"["amenity"="cafe"]"#.to_string(),
        "fast_food" => r#"["amenity"="fast_food"]"#.to_string(),
        "bar" => r#"["amenity"="bar"]"#.to_string(),
        "pub" => r#"["amenity"="pub"]"#.to_string(),
        "food" => r#"["amenity"~"restaurant|cafe|fast_food"]"#.to_string(),
        "park" => r#"["leisure"="park"]"#.to_string(),
        "supermarket" | "grocery" => r#"["shop"="supermarket"]"#.to_string(),
        "bakery" => r#"["shop"="bakery"]"#.to_string(),
        "pharmacy" => r#"["amenity"="pharmacy"]"#.to_string(),
        "bus_stop" => r#"["highway"="bus_stop"]"#.to_string(),
        "station" | "train_station" => r#"["railway"="station"]"#.to_string(),
        other => {
            let safe: String = other
                .chars()
                .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '_')
                .collect();
            let key = if safe.is_empty() { "restaurant" } else { &safe };
            format!(r#"["amenity"="{key}"]"#)
        }
    }
}

/// Find the name of the nearest `place_type` within 1.5 km of `origin`.
/// Returns only the place name (never coordinates or distance).
pub async fn find_nearest_place(
    api_url: &str,
    timeout_secs: u64,
    origin: Position,
    place_type: &str,
) -> Result<String, String> {
    if !origin.is_valid() {
        return Err("Invalid Box coordinates for nearest-place lookup".to_string());
    }
    let filter = overpass_filter(place_type);
    let query = format!(
        "[out:json][timeout:6];(node{filter}(around:1500,{lat},{lon});way{filter}(around:1500,{lat},{lon}););out center tags;",
        lat = origin.lat,
        lon = origin.lon,
    );

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(timeout_secs.max(1)))
        .user_agent("gps-tag-server/0.1")
        .build()
        .map_err(|e| format!("Failed to build HTTP client: {e}"))?;

    let resp = client
        .post(api_url)
        .form(&[("data", query)])
        .send()
        .await
        .map_err(|e| format!("Place lookup failed: {e}"))?;

    if !resp.status().is_success() {
        return Err(format!("Place lookup returned HTTP {}", resp.status()));
    }

    let body: OverpassResponse = resp
        .json()
        .await
        .map_err(|e| format!("Invalid response from place lookup: {e}"))?;

    let mut best: Option<(f64, String)> = None;
    for elem in body.elements {
        let Some(name) = elem
            .tags
            .and_then(|t| t.name)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let point = match (elem.lat, elem.lon, elem.center) {
            (Some(lat), Some(lon), _) => Position { lat, lon, accuracy_m: 0.0 },
            (_, _, Some(c)) => Position {
                lat: c.lat,
                lon: c.lon,
                accuracy_m: 0.0,
            },
            _ => continue,
        };
        if !point.is_valid() {
            continue;
        }
        let dist = distance_m(origin, point);
        if best.as_ref().is_none_or(|(d, _)| dist < *d) {
            best = Some((dist, name));
        }
    }

    best.map(|(_, name)| name)
        .ok_or_else(|| format!("No named {place_type} found within 1.5 km"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    async fn spawn_stub(status: &str, body: &str) -> String {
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

    #[tokio::test]
    async fn selects_nearest_named_element_and_skips_unnamed() {
        let json = r#"{
            "elements": [
                { "lat": -16.9186, "lon": 145.7782, "tags": {} },
                { "lat": -16.9210, "lon": 145.7781, "tags": { "name": "Far Cafe" } },
                { "center": { "lat": -16.9189, "lon": 145.7781 }, "tags": { "name": "Close Bistro" } }
            ]
        }"#;
        let url = spawn_stub("200 OK", json).await;
        let origin = Position {
            lat: -16.9186,
            lon: 145.7781,
            accuracy_m: 0.0,
        };
        let found = find_nearest_place(&url, 3, origin, "restaurant")
            .await
            .unwrap();
        assert_eq!(found, "Close Bistro");
    }

    #[tokio::test]
    async fn reports_error_on_http_failure_or_empty_results() {
        let err_url = spawn_stub("503 Service Unavailable", "{}").await;
        let origin = Position {
            lat: -16.9186,
            lon: 145.7781,
            accuracy_m: 0.0,
        };
        assert!(find_nearest_place(&err_url, 3, origin, "restaurant")
            .await
            .unwrap_err()
            .contains("503"));

        let empty_url = spawn_stub("200 OK", r#"{"elements":[]}"#).await;
        assert!(find_nearest_place(&empty_url, 3, origin, "bakery")
            .await
            .unwrap_err()
            .contains("bakery"));
    }
}
