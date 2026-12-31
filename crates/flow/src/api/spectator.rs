//! Watching a game without playing. Anyone with its spectator code can.
use leptos::prelude::*;

use crate::model::{LobbyRoster, SpectatorState};

#[cfg(feature = "ssr")]
use super::auth::{is_admin_on, require_admin};
#[cfg(feature = "ssr")]
use crate::{
    events::FlowEvent,
    game_columns,
    model::Game,
    server::{
        cookies::{self, SPECTATOR_COOKIE},
        flow,
        games::generate_spectator_code,
        teams::public_roster,
    },
};

#[cfg(feature = "ssr")]
fn normalize_code(raw: &str) -> String {
    raw.trim().to_ascii_uppercase()
}

#[cfg(feature = "ssr")]
async fn find_game_by_spectator_code(code: &str) -> Result<Option<Game>, ServerFnError> {
    let flow = flow()?;
    let mut conn = flow.pool.acquire().await?;
    let select = concat!("SELECT ", game_columns!(), " FROM game_sessions WHERE spectator_code = ?");
    match sqlx::query_as(select).bind(code).fetch_optional(&mut *conn).await? {
        Some(game) => Ok(Some(flow.show(&mut conn, game).await?)),
        None => Ok(None),
    }
}

/// Returns `true` if either `explicit_code` or the `spectator_session` cookie matches `game_id`.
#[cfg(feature = "ssr")]
pub async fn is_spectator_of_with_code<'e>(
    conn: impl sqlx::Executor<'e, Database = sqlx::Sqlite>,
    game_id: i64,
    explicit_code: Option<&str>,
) -> Result<bool, ServerFnError> {
    let raw = match explicit_code {
        Some(c) if !c.trim().is_empty() => c.to_string(),
        _ => match cookies::get_cookie(SPECTATOR_COOKIE).await? {
            Some(c) => c,
            None => return Ok(false),
        },
    };
    let code = normalize_code(&raw);
    if code.is_empty() {
        return Ok(false);
    }
    let ok: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM game_sessions WHERE id = ? AND spectator_code = ?)",
    )
    .bind(game_id)
    .bind(&code)
    .fetch_one(conn)
    .await?;
    Ok(ok)
}

#[cfg(feature = "ssr")]
pub async fn require_spectator_or_admin(
    pool: &sqlx::SqlitePool,
    game_id: i64,
    code: Option<&str>,
) -> Result<(), ServerFnError> {
    if is_spectator_of_with_code(pool, game_id, code).await? || is_admin_on(pool).await? {
        Ok(())
    } else {
        Err(ServerFnError::new("Unauthorized"))
    }
}

/// Resolve spectator session from an optional URL code or existing `spectator_session` cookie.
#[server]
pub async fn get_spectator_state(code: Option<String>) -> Result<SpectatorState, ServerFnError> {
    let url_code = code.map(|c| normalize_code(&c)).filter(|c| !c.is_empty());
    let cookie_code = cookies::get_cookie(SPECTATOR_COOKIE)
        .await?
        .map(|c| normalize_code(&c))
        .filter(|c| !c.is_empty());

    let candidate = match (&url_code, &cookie_code) {
        (Some(c), _) => c.clone(),
        (None, Some(c)) => c.clone(),
        (None, None) => return Ok(SpectatorState::NeedCode),
    };

    let Some(game) = find_game_by_spectator_code(&candidate).await? else {
        if cookie_code.is_some() {
            let _ = cookies::clear_cookie(SPECTATOR_COOKIE);
        }
        return Ok(SpectatorState::InvalidCode);
    };

    // Persist or refresh the spectator cookie so ScoreboardUI, sub-cards & SSE authorize.
    if cookie_code.as_deref() != Some(candidate.as_str()) {
        cookies::set_cookie(SPECTATOR_COOKIE, candidate.clone())?;
    }

    Ok(SpectatorState::Authorized {
        game,
        code: candidate,
    })
}

/// Fetch public teams & confirmed player names for a spectated game.
#[server]
pub async fn get_spectator_roster(
    game_id: i64,
    code: Option<String>,
) -> Result<LobbyRoster, ServerFnError> {
    let pool = flow()?.pool;
    require_spectator_or_admin(&pool, game_id, code.as_deref()).await?;
    public_roster(&pool, game_id).await
}

/// Validate a spectator code entered in the `/spectate` form and set the spectator cookie.
#[server]
pub async fn spectator_join(code: String) -> Result<String, ServerFnError> {
    let code = normalize_code(&code);
    if code.is_empty() {
        return Err(ServerFnError::new("Enter a spectator code"));
    }

    let Some(_game) = find_game_by_spectator_code(&code).await? else {
        return Err(ServerFnError::new("Invalid spectator code"));
    };

    cookies::set_cookie(SPECTATOR_COOKIE, code.clone())?;
    Ok(code)
}

/// Clear the spectator session cookie.
#[server]
pub async fn spectator_leave() -> Result<(), ServerFnError> {
    cookies::clear_cookie(SPECTATOR_COOKIE)
}

/// Rotate a game's spectator code, immediately revoking all previously shared links/cookies.
#[server]
pub async fn admin_rotate_spectator_code(game_id: i64) -> Result<String, ServerFnError> {
    require_admin().await?;
    let flow = flow()?;
    let new_code = generate_spectator_code();

    let rows = sqlx::query("UPDATE game_sessions SET spectator_code = ? WHERE id = ?")
        .bind(&new_code)
        .bind(game_id)
        .execute(&flow.pool)
        .await?
        .rows_affected();

    if rows == 0 {
        return Err(ServerFnError::new("Game not found"));
    }

    // Emit to All so revoked spectator sessions immediately refetch and lose access.
    flow.events.emit_all(FlowEvent::SpectatorCodeChanged { game_id });
    Ok(new_code)
}
