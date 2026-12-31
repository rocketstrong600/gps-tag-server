//! Which games there are, and where the signed-in player is in the active one.
use leptos::prelude::*;

use crate::model::{AdminGameState, AdminHomeState, Game, SessionState};

#[cfg(feature = "ssr")]
use super::auth::{active_player_on, is_admin, is_admin_on, require_admin};
#[cfg(feature = "ssr")]
use crate::{
    events::FlowEvent,
    game_columns,
    model::GameStatus,
    server::{
        cookies::{self, INVITE_COOKIE},
        flow,
        games::{active_game_on, game_on},
        invites::{self, generate_invite_code},
    },
};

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

/// A game with what only the Gamemaster may see of it.
#[server]
pub async fn get_admin_game(id: i64) -> Result<AdminGameState, ServerFnError> {
    let flow = flow()?;
    let mut tx = flow.pool.begin().await?;
    if !is_admin_on(&mut *tx).await? {
        return Ok(AdminGameState::Unauthorized);
    }
    let Some(game) = game_on(&mut *tx, id).await? else {
        return Ok(AdminGameState::NotFound);
    };
    let game = flow.show(&mut tx, game).await?;
    let private = flow.rules.private(&mut tx, &game).await?;
    let (invite_code, spectator_code) = sqlx::query_as("SELECT invite_code, spectator_code FROM game_sessions WHERE id = ?")
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(AdminGameState::Authorized { game: Box::new(game), invite_code, spectator_code, private })
}

/// The active game. For the server's own use: strangers aren't told which it is.
#[cfg(feature = "ssr")]
pub async fn get_active_game() -> Result<Option<Game>, ServerFnError> {
    let flow = flow()?;
    let mut conn = flow.pool.acquire().await?;
    match active_game_on(&mut *conn).await? {
        Some(game) => Ok(Some(flow.show(&mut conn, game).await?)),
        None => Ok(None),
    }
}

#[cfg(feature = "ssr")]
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
    let invite = cookies::get_cookie(INVITE_COOKIE).await?;
    let invited = match &invite {
        Some(code) => invites::is_to(&mut *tx, game.id, code).await?,
        None => false,
    };
    tx.commit().await?;

    Ok(match (game.status, player) {
        (GameStatus::Completed, player) => SessionState::GameCompleted { game, player },
        (status, None) => SessionState::LoggedOut {
            game: invited.then_some(game),
            open: status == GameStatus::Setup,
            wrong_invite: invite.is_some() && !invited,
        },
        (_, Some(player)) if !player.number_confirmed => SessionState::PhoneConfirm { game, player },
        (GameStatus::Setup, Some(player)) => SessionState::GameSetup { game, player },
        (_, Some(player)) => SessionState::GameRunning { game, player },
    })
}

/// Use an invite by its code, for someone who was told it. A link does the same.
#[server]
pub async fn enter_invite(code: String) -> Result<(), ServerFnError> {
    let code = invites::tidy(&code);
    let mut conn = flow()?.pool.acquire().await?;
    let right = match active_game_on(&mut *conn).await? {
        Some(game) => invites::is_to(&mut *conn, game.id, &code).await?,
        None => false,
    };
    if !right {
        return Err(ServerFnError::new("That isn’t this game’s invite code. Check it with the Gamemaster."));
    }
    cookies::set_cookie(INVITE_COOKIE, code)
}

/// `link` as a QR code for a phone's camera, in SVG.
#[server]
pub async fn admin_draw_qr(link: String) -> Result<String, ServerFnError> {
    require_admin().await?;
    let code = qrcode::QrCode::new(link).map_err(|e| ServerFnError::new(format!("Couldn’t draw the QR code: {e}")))?;
    let svg = code.render::<qrcode::render::svg::Color>().build();
    // It starts as a file of its own would, which a page can't have in it.
    Ok(svg.split_once("?>").map_or(svg.clone(), |(_, svg)| svg.to_string()))
}

/// Give a game another invite. The old one stops working, for those who haven't
/// signed up yet.
#[server]
pub async fn admin_rotate_invite_code(game_id: i64) -> Result<(), ServerFnError> {
    require_admin().await?;
    let flow = flow()?;
    let changed = sqlx::query("UPDATE game_sessions SET invite_code = ? WHERE id = ?")
        .bind(generate_invite_code())
        .bind(game_id)
        .execute(&flow.pool)
        .await?;
    if changed.rows_affected() == 0 {
        return Err(ServerFnError::new("Game not found"));
    }
    // To everyone, so a page with the old invite asks for the new one.
    flow.events.emit_all(FlowEvent::GameChanged { game_id });
    Ok(())
}

/// Make a game the active one, or none. A different one still running is paused.
#[server]
pub async fn set_active_game(game_id: Option<i64>) -> Result<(), ServerFnError> {
    require_admin().await?;
    flow()?.activate(game_id).await
}

/// What isn't ready for the game to start, each a sentence. A start with
/// problems still goes ahead: the Gamemaster decides.
#[server]
pub async fn admin_start_check(game_id: i64) -> Result<Vec<String>, ServerFnError> {
    require_admin().await?;
    flow()?.problems(game_id).await
}

/// Start a game (`Setup` -> `Running`).
#[server]
pub async fn admin_start_game(game_id: i64) -> Result<Game, ServerFnError> {
    require_admin().await?;
    flow()?.start_game(game_id).await
}

/// Pause a running game (`Running` -> `Paused`).
#[server]
pub async fn admin_pause_game(game_id: i64) -> Result<Game, ServerFnError> {
    require_admin().await?;
    flow()?.pause_game(game_id).await
}

/// Resume a paused game (`Paused` -> `Running`).
#[server]
pub async fn admin_resume_game(game_id: i64) -> Result<Game, ServerFnError> {
    require_admin().await?;
    flow()?.resume_game(game_id).await
}

/// Complete a game (`Running` | `Paused` -> `Completed`).
#[server]
pub async fn admin_complete_game(game_id: i64) -> Result<Game, ServerFnError> {
    require_admin().await?;
    flow()?.complete_game(game_id).await
}

/// Delete a game with everything in it.
#[server]
pub async fn delete_game(id: i64) -> Result<(), ServerFnError> {
    require_admin().await?;
    flow()?.delete_game(id).await
}
