//! The sectors *Echo* names: outlines the Gamemaster draws and names on the
//! game's map. Hunters see the sectors, never where The Box is: the server
//! works out which sector holds the signature.
use card_studio::gps::{self, LonLat, Position};
use leptos::prelude::ServerFnError;

use crate::models::{Sector, MAX_SECTOR_NAME};

/// The game's sectors, oldest first.
pub async fn list(conn: &mut sqlx::SqliteConnection, game: i64) -> Result<Vec<Sector>, ServerFnError> {
    let rows: Vec<(i64, String, String, i64)> =
        sqlx::query_as("SELECT id, name, outline_json, revision FROM game_sectors WHERE game_id = ? ORDER BY id")
            .bind(game)
            .fetch_all(&mut *conn)
            .await?;
    rows.into_iter().map(sector).collect()
}

/// One of the game's sectors, if it's still there.
pub async fn get(conn: &mut sqlx::SqliteConnection, game: i64, id: i64) -> Result<Option<Sector>, ServerFnError> {
    let row: Option<(i64, String, String, i64)> =
        sqlx::query_as("SELECT id, name, outline_json, revision FROM game_sectors WHERE game_id = ? AND id = ?")
            .bind(game)
            .bind(id)
            .fetch_optional(&mut *conn)
            .await?;
    row.map(sector).transpose()
}

fn sector((id, name, outline, revision): (i64, String, String, i64)) -> Result<Sector, ServerFnError> {
    Ok(Sector {
        id,
        name,
        outline: serde_json::from_str(&outline)?,
        revision,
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

/// The sectors that hold `at`.
pub fn holding(sectors: &[Sector], at: Position) -> Vec<&Sector> {
    sectors.iter().filter(|s| gps::outline_contains(&s.outline, at)).collect()
}

/// *Echo*'s answer, in words for the Hunters.
pub fn answer(holding: &[&Sector]) -> String {
    match holding {
        [] => "The Box is outside every sector.".to_string(),
        [one] => format!("The Box is in {}.", one.name),
        [rest @ .., last] => {
            let rest: Vec<&str> = rest.iter().map(|s| s.name.as_str()).collect();
            format!("The Box is where {} and {} overlap.", rest.join(", "), last.name)
        }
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
        }
    }

    #[test]
    fn echo_names_every_sector_holding_the_signature() {
        let sectors = [sector(1, "Esplanade", 0.0), sector(2, "Lagoon", 0.001), sector(3, "Pier", 0.0015)];
        let at = |lon: f64| Position { lat: 0.0005, lon, accuracy_m: 5.0 };
        assert_eq!(answer(&holding(&sectors, at(0.0005))), "The Box is in Esplanade.");
        assert_eq!(answer(&holding(&sectors, at(0.0012))), "The Box is where Esplanade and Lagoon overlap.");
        assert_eq!(answer(&holding(&sectors, at(0.0018))), "The Box is where Esplanade, Lagoon and Pier overlap.");
        assert_eq!(answer(&holding(&sectors, at(0.01))), "The Box is outside every sector.");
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
