//! What pages ask the server for: the live map, and the sectors the Gamemaster
//! draws.
use flow::gps::LonLat;
use leptos::prelude::*;
use serde::{Deserialize, Serialize};

use crate::model::{MapView, Sector};

#[cfg(feature = "ssr")]
use crate::{
    events::MapEvent,
    server::{
        map,
        sectors::{self, change, editable, name_free, restack},
    },
};
#[cfg(feature = "ssr")]
use flow::{
    api::auth::{require_admin, seat},
    server::{flow, unix_now, view::Viewer},
};

/// What the Gamemaster's map opens with.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GmSectors {
    pub sectors: Vec<Sector>,
    /// Where a map with no sectors yet opens: where the game says, or else over
    /// the last game's sectors.
    pub near: Vec<LonLat>,
}

/// The sectors of the player's game.
#[server]
pub async fn get_sectors() -> Result<Vec<Sector>, ServerFnError> {
    let seat = seat().await?;
    let mut conn = flow()?.pool.acquire().await?;
    sectors::list(&mut conn, seat.game).await
}

/// The live map for the signed-in player: the sectors, and only what their team
/// may see right now.
#[server]
pub async fn get_player_map() -> Result<MapView, ServerFnError> {
    let seat = seat().await?;
    let mut conn = flow()?.pool.acquire().await?;
    map()?.view(&mut conn, seat.game, Viewer::Player { team_id: Some(seat.team) }, unix_now()).await
}

/// The full live map, for the Gamemaster.
#[server]
pub async fn admin_get_live_map(game_id: i64) -> Result<MapView, ServerFnError> {
    require_admin().await?;
    let mut conn = flow()?.pool.acquire().await?;
    map()?.view(&mut conn, game_id, Viewer::Admin, unix_now()).await
}

/// A game's sectors, for the Gamemaster to draw on.
#[server]
pub async fn admin_get_sectors(game_id: i64) -> Result<GmSectors, ServerFnError> {
    require_admin().await?;
    // First, as the game may need a connection of its own to answer.
    let near = map()?.rules.near().await;
    let mut conn = flow()?.pool.acquire().await?;
    let sectors = sectors::list(&mut conn, game_id).await?;
    let near = match near {
        Some(at) => vec![[at.lon, at.lat]],
        None => sectors::last_mapped(&mut conn).await?.into_iter().flat_map(|s| s.outline).collect(),
    };
    Ok(GmSectors { sectors, near })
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
    let mut tx = flow()?.pool.begin_with("BEGIN IMMEDIATE").await?;
    editable(&mut tx, game_id).await?;
    name_free(&mut tx, game_id, &name, None).await?;
    // On top of the others.
    let (id, layer) = sqlx::query_as(
        "INSERT INTO game_sectors(game_id, name, outline_json, layer)
         VALUES (?, ?, ?, (SELECT coalesce(max(layer), 0) + 1 FROM game_sectors WHERE game_id = ?))
         RETURNING id, layer",
    )
    .bind(game_id)
    .bind(&name)
    .bind(serde_json::to_string(&outline)?)
    .bind(game_id)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    changed(game_id)?;
    Ok(Sector {
        id,
        name,
        outline,
        revision: 1,
        layer,
    })
}

/// Put a sector on top of the others (`front`), or under them all, and give
/// back every sector in its new order.
#[server]
pub async fn admin_restack_sector(game_id: i64, id: i64, front: bool) -> Result<Vec<Sector>, ServerFnError> {
    require_admin().await?;
    let mut tx = flow()?.pool.begin_with("BEGIN IMMEDIATE").await?;
    editable(&mut tx, game_id).await?;
    let list = restack(&mut tx, game_id, id, front).await?;
    tx.commit().await?;
    changed(game_id)?;
    Ok(list)
}

/// Rename a sector, as of `revision`.
#[server(input = leptos::server_fn::codec::Json)]
pub async fn admin_rename_sector(game_id: i64, id: i64, revision: i64, name: String) -> Result<SectorWrite, ServerFnError> {
    require_admin().await?;
    let name = sectors::check_name(&name).map_err(ServerFnError::new)?;
    let mut tx = flow()?.pool.begin_with("BEGIN IMMEDIATE").await?;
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
    changed(game_id)?;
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
    let mut tx = flow()?.pool.begin_with("BEGIN IMMEDIATE").await?;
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
    changed(game_id)?;
    Ok(write)
}

/// Remove a sector.
#[server]
pub async fn admin_delete_sector(game_id: i64, id: i64) -> Result<(), ServerFnError> {
    require_admin().await?;
    let mut tx = flow()?.pool.begin_with("BEGIN IMMEDIATE").await?;
    editable(&mut tx, game_id).await?;
    sqlx::query("DELETE FROM game_sectors WHERE id = ? AND game_id = ?")
        .bind(id)
        .bind(game_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    changed(game_id)
}

/// Tell open maps to read the sectors again.
#[cfg(feature = "ssr")]
fn changed(game_id: i64) -> Result<(), ServerFnError> {
    flow()?.events.emit_game(game_id, MapEvent::SectorsChanged { game_id });
    Ok(())
}
