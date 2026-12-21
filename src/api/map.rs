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

/// Add a sector (no `id`), or rename or redraw one.
#[server(input = leptos::server_fn::codec::Json)]
pub async fn admin_save_sector(
    game_id: i64,
    id: Option<i64>,
    name: String,
    outline: Vec<LonLat>,
) -> Result<Sector, ServerFnError> {
    require_admin().await?;
    let (name, outline) = sectors::check(&name, &outline).map_err(ServerFnError::new)?;
    let mut tx = db()?.begin_with("BEGIN IMMEDIATE").await?;
    editable(&mut tx, game_id).await?;
    let taken: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM game_sectors WHERE game_id = ? AND name = ? COLLATE NOCASE AND id IS NOT ?)",
    )
    .bind(game_id)
    .bind(&name)
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;
    if taken {
        return Err(ServerFnError::new(format!("Another sector is already called {name}")));
    }
    let json = serde_json::to_string(&outline)?;
    let id = match id {
        Some(id) => sqlx::query_scalar(
            "UPDATE game_sectors SET name = ?, outline_json = ?, updated_at = unixepoch()
             WHERE id = ? AND game_id = ? RETURNING id",
        )
        .bind(&name)
        .bind(&json)
        .bind(id)
        .bind(game_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| ServerFnError::new("That sector is gone. Reload the page."))?,
        None => sqlx::query_scalar("INSERT INTO game_sectors(game_id, name, outline_json) VALUES (?, ?, ?) RETURNING id")
            .bind(game_id)
            .bind(&name)
            .bind(&json)
            .fetch_one(&mut *tx)
            .await?,
    };
    tx.commit().await?;
    Ok(Sector { id, name, outline })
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
