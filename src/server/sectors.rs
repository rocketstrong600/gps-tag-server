//! The sectors *Echo* names: outlines the Gamemaster draws and names on the
//! game's map. Hunters see the sectors, never where The Box is: the server
//! works out which sector holds the signature. Sectors stack, newest on top
//! unless the Gamemaster moves one, and where they overlap the one on top
//! holds it.
use card_studio::gps::{self, LonLat, Position};
use leptos::prelude::ServerFnError;

use crate::models::{Sector, MAX_SECTOR_NAME};

/// The game's sectors, bottom of the stack first.
pub async fn list(conn: &mut sqlx::SqliteConnection, game: i64) -> Result<Vec<Sector>, ServerFnError> {
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT id, name, outline_json, revision, layer FROM game_sectors WHERE game_id = ? ORDER BY layer, id",
    )
            .bind(game)
            .fetch_all(&mut *conn)
            .await?;
    rows.into_iter().map(sector).collect()
}

/// The sectors of the newest game that has any, which is likely the same town.
pub async fn last_mapped(conn: &mut sqlx::SqliteConnection) -> Result<Vec<Sector>, ServerFnError> {
    let game: Option<i64> = sqlx::query_scalar("SELECT max(game_id) FROM game_sectors").fetch_one(&mut *conn).await?;
    match game {
        Some(game) => list(conn, game).await,
        None => Ok(Vec::new()),
    }
}

/// One of the game's sectors, if it's still there.
pub async fn get(conn: &mut sqlx::SqliteConnection, game: i64, id: i64) -> Result<Option<Sector>, ServerFnError> {
    let row: Option<Row> =
        sqlx::query_as("SELECT id, name, outline_json, revision, layer FROM game_sectors WHERE game_id = ? AND id = ?")
            .bind(game)
            .bind(id)
            .fetch_optional(&mut *conn)
            .await?;
    row.map(sector).transpose()
}

type Row = (i64, String, String, i64, i64);

fn sector((id, name, outline, revision, layer): Row) -> Result<Sector, ServerFnError> {
    Ok(Sector {
        id,
        name,
        outline: serde_json::from_str(&outline)?,
        revision,
        layer,
    })
}

/// A sector's name, tidied for saving, or why it can't be saved.
pub fn check_name(name: &str) -> Result<String, &'static str> {
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() {
        return Err("Give the sector a name");
    }
    if name.chars().count() > MAX_SECTOR_NAME {
        return Err("A sector's name can be at most 40 characters");
    }
    Ok(name)
}

/// A sector's outline, tidied for saving, or why it can't be saved.
pub fn check_outline(outline: &[LonLat]) -> Result<Vec<LonLat>, &'static str> {
    gps::tidy_outline(outline)
}

/// The sector on top at `at`, if any holds it.
pub fn on_top(sectors: &[Sector], at: Position) -> Option<&Sector> {
    sectors
        .iter()
        .filter(|s| gps::outline_contains(&s.outline, at))
        .max_by_key(|s| (s.layer, s.id))
}

/// *Echo*'s answer, in words for the Hunters.
pub fn answer(on_top: Option<&Sector>) -> String {
    match on_top {
        Some(sector) => format!("The Box is in {}.", sector.name),
        None => "The Box is outside every sector.".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sector(id: i64, name: &str, west: f64) -> Sector {
        let d = 0.001;
        Sector {
            id,
            name: name.to_string(),
            outline: vec![[west, 0.0], [west + 2.0 * d, 0.0], [west + 2.0 * d, d], [west, d]],
            revision: 1,
            layer: 0,
        }
    }

    #[test]
    fn where_sectors_overlap_echo_names_the_one_on_top() {
        let mut sectors = vec![sector(1, "Esplanade", 0.0), sector(2, "Lagoon", 0.001), sector(3, "Pier", 0.0015)];
        let at = |lon: f64| Position { lat: 0.0005, lon, accuracy_m: 5.0 };
        let named = |sectors: &[Sector], lon| answer(on_top(sectors, at(lon)));
        assert_eq!(named(&sectors, 0.0005), "The Box is in Esplanade.");
        // Level, the newer sector is on top.
        assert_eq!(named(&sectors, 0.0012), "The Box is in Lagoon.");
        assert_eq!(named(&sectors, 0.0018), "The Box is in Pier.");
        assert_eq!(named(&sectors, 0.01), "The Box is outside every sector.");
        // Brought to the front, Esplanade covers the others where they overlap.
        sectors[0].layer = 1;
        assert_eq!(named(&sectors, 0.0018), "The Box is in Esplanade.");
        // Outside Esplanade, the order is as it was.
        assert_eq!(named(&sectors, 0.0025), "The Box is in Pier.");
    }

    #[test]
    fn names_are_tidied_and_limited() {
        let outline = sector(1, "", 0.0).outline;
        assert_eq!(check_name("  Old   Town "), Ok("Old Town".to_string()));
        assert_eq!(check_name(" "), Err("Give the sector a name"));
        assert!(check_name(&"x".repeat(41)).is_err());
        assert_eq!(check_outline(&outline[..2]), Err("A sector needs at least three corners"));
    }
}
