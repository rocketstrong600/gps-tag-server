//! Which games there are, and where the signed-in player is in the active one.
use leptos::prelude::*;

use crate::model::{AdminHomeState, Game, SessionState};

#[cfg(feature = "ssr")]
use super::auth::{active_player_on, is_admin, require_admin};
#[cfg(feature = "ssr")]
use crate::{
    game_columns,
    model::GameStatus,
    server::{
        flow,
        games::{active_game_on, game_on},
    },
};

/// Get Game by ID
#[server]
pub async fn get_game(id: i64) -> Result<Option<Game>, ServerFnError> {
    let flow = flow()?;
    let mut conn = flow.pool.acquire().await?;
    match game_on(&mut *conn, id).await? {
        Some(game) => Ok(Some(flow.show(&mut conn, game).await?)),
        None => Ok(None),
    }
}

/// Get All Games
#[server]
pub async fn get_games() -> Result<Vec<Game>, ServerFnError> {
    require_admin().await?;
    let flow = flow()?;
    let mut tx = flow.pool.begin().await?;
    let select = concat!("SELECT ", game_columns!(), " FROM game_sessions ORDER BY created_at DESC");
    let found: Vec<Game> = sqlx::query_as(select).fetch_all(&mut *tx).await?;
    let mut games = Vec::with_capacity(found.len());
    for game in found {
        games.push(flow.show(&mut tx, game).await?);
    }
    Ok(games)
}

#[server]
pub async fn get_admin_home() -> Result<AdminHomeState, ServerFnError> {
    if !is_admin().await? {
        return Ok(AdminHomeState::Unauthorized);
    }

    let games = get_games().await?;
    Ok(AdminHomeState::Authorized { games })
}

/// Gets the currently activated game
#[server]
pub async fn get_active_game() -> Result<Option<Game>, ServerFnError> {
    let flow = flow()?;
    let mut conn = flow.pool.acquire().await?;
    match active_game_on(&mut *conn).await? {
        Some(game) => Ok(Some(flow.show(&mut conn, game).await?)),
        None => Ok(None),
    }
}

#[server]
pub async fn get_active_game_id() -> Result<i64, ServerFnError> {
    Ok(get_active_game()
        .await?
        .ok_or_else(|| ServerFnError::new("ActiveGameRequired"))?
        .id)
}

#[server]
pub async fn get_session_state() -> Result<SessionState, ServerFnError> {
    let flow = flow()?;
    let mut tx = flow.pool.begin().await?;
    let Some(game) = active_game_on(&mut *tx).await? else {
        return Ok(SessionState::NoActiveGame);
    };
    let game = flow.show(&mut tx, game).await?;
    let player = active_player_on(&mut *tx).await?;
    tx.commit().await?;

    Ok(match (game.status, player) {
        (GameStatus::Completed, player) => SessionState::GameCompleted { game, player },
        (_, None) => SessionState::LoggedOut { game },
        (_, Some(player)) if !player.number_confirmed => SessionState::PhoneConfirm { game, player },
        (GameStatus::Setup, Some(player)) => SessionState::GameSetup { game, player },
        (_, Some(player)) => SessionState::GameRunning { game, player },
    })
}
