//! The game's map: the sectors *Echo* names. The Gamemaster draws them;
//! players see them, never where The Box is.
use flow::gps::LonLat;
use leptos::prelude::*;
use serde::{Deserialize, Serialize};

use crate::models::{MapView, Sector};

#[cfg(feature = "ssr")]
use crate::{
    api::{app_state, auth::{require_admin, seat}, db, events},
    models::{GameStatus, ServerEvent},
    server::{games::game_on, gps_tag::{latest_box_fix, BoxFix}, map_indicators, sectors, unix_now},
};

/// What the Gamemaster's map opens with.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GmSectors {
    pub sectors: Vec<Sector>,
    /// Where a map with no sectors yet opens: where The Box last reported,
    /// or else over the last game's sectors.
    pub near: Vec<LonLat>,
}

/// The sectors of the player's game.
#[server]
pub async fn get_sectors() -> Result<Vec<Sector>, ServerFnError> {
    let seat = seat().await?;
    let mut conn = db()?.acquire().await?;
    sectors::list(&mut conn, seat.game).await
}

/// The live map for the signed-in player: sectors plus only the indicators
/// their team is allowed to see right now.
#[server]
pub async fn get_player_map() -> Result<MapView, ServerFnError> {
    let seat = seat().await?;
    let state = app_state()?;
    let box_fix = latest_box_fix(&state.boxes).map(|(position, fixed_at)| BoxFix { position, fixed_at });
    let mut conn = state.flow.pool.acquire().await?;
    let (sectors, now) = (sectors::list(&mut conn, seat.game).await?, unix_now());
    let seen = map_indicators::for_player(&mut conn, seat.game, seat.team, box_fix, now).await?;
    Ok(seen.view(sectors, now))
}

/// The full live map for the Gamemaster: sectors, The Box, active spoofs, and
/// every team's map indicators.
#[server]
pub async fn admin_get_live_map(game_id: i64) -> Result<MapView, ServerFnError> {
    require_admin().await?;
    let state = app_state()?;
    let box_fix = latest_box_fix(&state.boxes).map(|(position, fixed_at)| BoxFix { position, fixed_at });
    let mut conn = state.flow.pool.acquire().await?;
    let (sectors, now) = (sectors::list(&mut conn, game_id).await?, unix_now());
    Ok(map_indicators::for_admin(&mut conn, game_id, box_fix, now).await?.view(sectors, now))
}

/// A game's sectors, for the Gamemaster to draw on.
#[server]
pub async fn admin_get_sectors(game_id: i64) -> Result<GmSectors, ServerFnError> {
    require_admin().await?;
    let mut conn = db()?.acquire().await?;
    let sectors = sectors::list(&mut conn, game_id).await?;
    let near = match latest_box_fix(&app_state()?.boxes) {
        Some((fix, _)) => vec![[fix.lon, fix.lat]],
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
    let mut tx = db()?.begin_with("BEGIN IMMEDIATE").await?;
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
/// back every sector in its new order. Where sectors overlap, *Echo* names the
/// one on top.
#[server]
pub async fn admin_restack_sector(game_id: i64, id: i64, front: bool) -> Result<Vec<Sector>, ServerFnError> {
    require_admin().await?;
    let mut tx = db()?.begin_with("BEGIN IMMEDIATE").await?;
    editable(&mut tx, game_id).await?;
    let list = restack(&mut tx, game_id, id, front).await?;
    tx.commit().await?;
    changed(game_id)?;
    Ok(list)
}

#[cfg(feature = "ssr")]
async fn restack(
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
    sectors::list(tx, game_id).await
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
    changed(game_id)?;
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
    changed(game_id)
}

/// Tell open maps to read the sectors again.
#[cfg(feature = "ssr")]
fn changed(game_id: i64) -> Result<(), ServerFnError> {
    events()?.emit_game(game_id, ServerEvent::SectorsChanged { game_id });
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
        let pool = crate::server::test_pool().await;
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

    #[tokio::test]
    async fn restacking_moves_a_sector_to_the_top_or_bottom() {
        let pool = crate::server::test_pool().await;
        sqlx::raw_sql(
            "INSERT INTO game_sessions (id, game_name, is_active, spectator_code, claim_code)
                VALUES (1, 'Test', 1, 'SPECTATE', 'CLAIM');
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
