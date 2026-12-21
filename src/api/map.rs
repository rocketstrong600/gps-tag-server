//! The game's map: the sectors *Echo* names. The Gamemaster draws them;
//! players see them, never where The Box is.
use card_studio::gps::LonLat;
use leptos::prelude::*;
use serde::{Deserialize, Serialize};

use crate::models::Sector;

#[cfg(feature = "ssr")]
use crate::{
    api::{app_state, auth::require_admin, db, games::game_on, hand::seat},
    models::GameStatus,
    server::{ai::latest_box_fix, sectors},
};

/// What the Gamemaster's map opens with.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GmSectors {
    pub sectors: Vec<Sector>,
    /// Where The Box last reported, to centre a map with no sectors yet.
    pub box_at: Option<LonLat>,
}

/// The sectors of the player's game.
#[server]
pub async fn get_sectors() -> Result<Vec<Sector>, ServerFnError> {
    let seat = seat().await?;
    let mut conn = db()?.acquire().await?;
    sectors::list(&mut conn, seat.game).await
}

/// A game's sectors, for the Gamemaster to draw on.
#[server]
pub async fn admin_get_sectors(game_id: i64) -> Result<GmSectors, ServerFnError> {
    require_admin().await?;
    let mut conn = db()?.acquire().await?;
    let sectors = sectors::list(&mut conn, game_id).await?;
    let box_at = latest_box_fix(&app_state()?).map(|(fix, _)| [fix.lon, fix.lat]);
    Ok(GmSectors { sectors, box_at })
}

/// What became of a change to a sector.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum SectorWrite {
    Saved(Sector),
    /// Someone changed it first, from another tab: this is how it is now.
    Changed(Sector),
}

/// Add a sector.
#[server(input = leptos::server_fn::codec::Json)]
pub async fn admin_add_sector(game_id: i64, name: String, outline: Vec<LonLat>) -> Result<Sector, ServerFnError> {
    require_admin().await?;
    let name = sectors::check_name(&name).map_err(ServerFnError::new)?;
    let outline = sectors::check_outline(&outline).map_err(ServerFnError::new)?;
    let mut tx = db()?.begin_with("BEGIN IMMEDIATE").await?;
    editable(&mut tx, game_id).await?;
    name_free(&mut tx, game_id, &name, None).await?;
    let id = sqlx::query_scalar("INSERT INTO game_sectors(game_id, name, outline_json) VALUES (?, ?, ?) RETURNING id")
        .bind(game_id)
        .bind(&name)
        .bind(serde_json::to_string(&outline)?)
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Sector {
        id,
        name,
        outline,
        revision: 1,
    })
}

/// Rename a sector, as of `revision`.
#[server(input = leptos::server_fn::codec::Json)]
pub async fn admin_rename_sector(game_id: i64, id: i64, revision: i64, name: String) -> Result<SectorWrite, ServerFnError> {
    require_admin().await?;
    let name = sectors::check_name(&name).map_err(ServerFnError::new)?;
    let mut tx = db()?.begin_with("BEGIN IMMEDIATE").await?;
    editable(&mut tx, game_id).await?;
    name_free(&mut tx, game_id, &name, Some(id)).await?;
    let write = change(
        &mut tx,
        game_id,
        id,
        revision,
        "UPDATE game_sectors SET name = ?, revision = revision + 1, updated_at = unixepoch()
         WHERE id = ? AND game_id = ? AND revision = ? RETURNING id",
        name,
    )
    .await?;
    tx.commit().await?;
    Ok(write)
}

/// Redraw a sector's outline, as of `revision`.
#[server(input = leptos::server_fn::codec::Json)]
pub async fn admin_reshape_sector(
    game_id: i64,
    id: i64,
    revision: i64,
    outline: Vec<LonLat>,
) -> Result<SectorWrite, ServerFnError> {
    require_admin().await?;
    let outline = sectors::check_outline(&outline).map_err(ServerFnError::new)?;
    let mut tx = db()?.begin_with("BEGIN IMMEDIATE").await?;
    editable(&mut tx, game_id).await?;
    let write = change(
        &mut tx,
        game_id,
        id,
        revision,
        "UPDATE game_sectors SET outline_json = ?, revision = revision + 1, updated_at = unixepoch()
         WHERE id = ? AND game_id = ? AND revision = ? RETURNING id",
        serde_json::to_string(&outline)?,
    )
    .await?;
    tx.commit().await?;
    Ok(write)
}

/// No other sector in the game is called `name`.
#[cfg(feature = "ssr")]
async fn name_free(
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
#[cfg(feature = "ssr")]
async fn change(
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
    let now = sectors::get(tx, game_id, id)
        .await?
        .ok_or_else(|| ServerFnError::new("That sector is gone. Reload the page."))?;
    Ok(match updated {
        Some(_) => SectorWrite::Saved(now),
        None => SectorWrite::Changed(now),
    })
}

/// Remove a sector. *Echo* answers already given keep it.
#[server]
pub async fn admin_delete_sector(game_id: i64, id: i64) -> Result<(), ServerFnError> {
    require_admin().await?;
    let mut tx = db()?.begin_with("BEGIN IMMEDIATE").await?;
    editable(&mut tx, game_id).await?;
    sqlx::query("DELETE FROM game_sectors WHERE id = ? AND game_id = ?")
        .bind(id)
        .bind(game_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

/// Sectors can change until the game is over.
#[cfg(feature = "ssr")]
async fn editable(tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>, game_id: i64) -> Result<(), ServerFnError> {
    let game = game_on(&mut **tx, game_id)
        .await?
        .ok_or_else(|| ServerFnError::new("Game not found"))?;
    match game.status {
        GameStatus::Completed => Err(ServerFnError::new("The game is over, so its sectors can't change")),
        _ => Ok(()),
    }
}

#[cfg(all(test, feature = "ssr"))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_change_from_an_older_copy_gets_the_sector_as_it_is_now() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::migrate!().run(&pool).await.unwrap();
        sqlx::raw_sql(
            "INSERT INTO game_sessions (id, game_name, is_active, spectator_code, claim_code)
                VALUES (1, 'Test', 1, 'SPECTATE', 'CLAIM');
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
}
