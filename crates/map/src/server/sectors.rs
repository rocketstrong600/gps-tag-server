//! The sectors: outlines the Gamemaster draws and names on the game's map. They
//! stack, newest on top unless the Gamemaster moves one, and where they overlap
//! the one on top counts.
use flow::{
    gps::{self, LonLat, Position},
    model::GameStatus,
    server::games::game_on,
};
use leptos::prelude::ServerFnError;

use crate::{
    api::SectorWrite,
    model::{Sector, MAX_SECTOR_NAME},
};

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

pub(crate) async fn restack(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    game_id: i64,
    id: i64,
    front: bool,
) -> Result<Vec<Sector>, ServerFnError> {
    let moved = sqlx::query(
        "UPDATE game_sectors SET updated_at = unixepoch(), layer = CASE WHEN ?
             THEN (SELECT coalesce(max(layer), 0) + 1 FROM game_sectors WHERE game_id = ?)
             ELSE (SELECT coalesce(min(layer), 0) - 1 FROM game_sectors WHERE game_id = ?) END
         WHERE id = ? AND game_id = ?",
    )
    .bind(front)
    .bind(game_id)
    .bind(game_id)
    .bind(id)
    .bind(game_id)
    .execute(&mut **tx)
    .await?
    .rows_affected();
    if moved == 0 {
        return Err(ServerFnError::new("That sector is gone. Reload the page."));
    }
    list(tx, game_id).await
}

/// No other sector in the game is called `name`.
pub(crate) async fn name_free(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    game_id: i64,
    name: &str,
    other_than: Option<i64>,
) -> Result<(), ServerFnError> {
    let taken: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM game_sectors WHERE game_id = ? AND name = ? COLLATE NOCASE AND id IS NOT ?)",
    )
    .bind(game_id)
    .bind(name)
    .bind(other_than)
    .fetch_one(&mut **tx)
    .await?;
    match taken {
        true => Err(ServerFnError::new(format!("Another sector is already called {name}"))),
        false => Ok(()),
    }
}

/// Run `update` with `value` if the sector is still at `revision`.
pub(crate) async fn change(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    game_id: i64,
    id: i64,
    revision: i64,
    update: &'static str,
    value: String,
) -> Result<SectorWrite, ServerFnError> {
    let updated: Option<i64> = sqlx::query_scalar(update)
        .bind(value)
        .bind(id)
        .bind(game_id)
        .bind(revision)
        .fetch_optional(&mut **tx)
        .await?;
    let now = get(tx, game_id, id)
        .await?
        .ok_or_else(|| ServerFnError::new("That sector is gone. Reload the page."))?;
    Ok(match updated {
        Some(_) => SectorWrite::Saved(now),
        None => SectorWrite::Changed(now),
    })
}

/// Sectors can change until the game is over.
pub(crate) async fn editable(tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>, game_id: i64) -> Result<(), ServerFnError> {
    let game = game_on(&mut **tx, game_id)
        .await?
        .ok_or_else(|| ServerFnError::new("Game not found"))?;
    match game.status {
        GameStatus::Completed => Err(ServerFnError::new("The game is over, so its sectors can't change")),
        _ => Ok(()),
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
    fn names_are_tidied_and_limited() {
        let outline = sector(1, "", 0.0).outline;
        assert_eq!(check_name("  Old   Town "), Ok("Old Town".to_string()));
        assert_eq!(check_name(" "), Err("Give the sector a name"));
        assert!(check_name(&"x".repeat(41)).is_err());
        assert_eq!(check_outline(&outline[..2]), Err("A sector needs at least three corners"));
    }

    async fn pool() -> sqlx::SqlitePool {
        // One connection: each to `:memory:` would get a database of its own.
        let options = sqlx::sqlite::SqlitePoolOptions::new().max_connections(1);
        let pool = options.connect("sqlite::memory:").await.unwrap();
        for schema in [flow::server::SCHEMA, crate::server::SCHEMA] {
            sqlx::raw_sql(schema).execute(&pool).await.unwrap();
        }
        pool
    }

    #[tokio::test]
    async fn a_change_from_an_older_copy_gets_the_sector_as_it_is_now() {
        let pool = pool().await;
        sqlx::raw_sql(
            "INSERT INTO game_sessions (id, game_name, is_active, spectator_code)
                VALUES (1, 'Test', 1, 'SPECTATE');
             INSERT INTO game_sectors (id, game_id, name, outline_json) VALUES (5, 1, 'Pier', '[[0,0],[1,0],[1,1]]');",
        )
        .execute(&pool)
        .await
        .unwrap();
        let rename = "UPDATE game_sectors SET name = ?, revision = revision + 1, updated_at = unixepoch()
             WHERE id = ? AND game_id = ? AND revision = ? RETURNING id";
        let mut tx = pool.begin().await.unwrap();
        let first = change(&mut tx, 1, 5, 1, rename, "Jetty".into()).await.unwrap();
        assert!(matches!(first, SectorWrite::Saved(ref s) if s.name == "Jetty" && s.revision == 2));
        // Another tab still has revision 1.
        let stale = change(&mut tx, 1, 5, 1, rename, "Wharf".into()).await.unwrap();
        assert!(matches!(stale, SectorWrite::Changed(ref s) if s.name == "Jetty" && s.revision == 2));
        let gone = change(&mut tx, 1, 6, 1, rename, "Quay".into()).await.unwrap_err();
        assert!(gone.to_string().contains("gone"));
    }

    #[tokio::test]
    async fn restacking_moves_a_sector_to_the_top_or_bottom() {
        let pool = pool().await;
        sqlx::raw_sql(
            "INSERT INTO game_sessions (id, game_name, is_active, spectator_code)
                VALUES (1, 'Test', 1, 'SPECTATE');
             INSERT INTO game_sectors (id, game_id, name, outline_json, layer) VALUES
                (1, 1, 'Pier', '[[0,0],[1,0],[1,1]]', 1), (2, 1, 'Lagoon', '[[0,0],[1,0],[1,1]]', 2),
                (3, 1, 'Jetty', '[[0,0],[1,0],[1,1]]', 3);",
        )
        .execute(&pool)
        .await
        .unwrap();
        let mut tx = pool.begin().await.unwrap();
        let names = |list: Vec<Sector>| list.into_iter().map(|s| s.name).collect::<Vec<_>>();
        assert_eq!(names(restack(&mut tx, 1, 1, true).await.unwrap()), ["Lagoon", "Jetty", "Pier"]);
        assert_eq!(names(restack(&mut tx, 1, 3, false).await.unwrap()), ["Jetty", "Lagoon", "Pier"]);
        assert!(restack(&mut tx, 1, 9, true).await.is_err());
    }
}
