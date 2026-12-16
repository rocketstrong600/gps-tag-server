use leptos::prelude::*;

use crate::models::{LobbyRoster, SpectatorBoxInfo, SpectatorState};

#[cfg(feature = "ssr")]
use crate::{
    api::{auth::is_admin, boxes, db},
    models::{GameSession, PublicPlayer, Team},
    server::cookies::{self, SPECTATOR_COOKIE},
};

#[cfg(feature = "ssr")]
fn normalize_code(raw: &str) -> String {
    raw.trim().to_ascii_uppercase()
}

#[cfg(feature = "ssr")]
async fn find_game_by_spectator_code(code: &str) -> Result<Option<GameSession>, ServerFnError> {
    let pool = db()?;
    let game = sqlx::query_as::<_, GameSession>(
        "SELECT id, game_name, is_active, status, team_alloc_rule, max_teams_rule,
                hunted_team_id, tag_immunity_secs, photo_tag_freeze_secs,
                points_per_minute, starting_cash
         FROM game_sessions
         WHERE spectator_code = ?
         LIMIT 1",
    )
    .bind(code)
    .fetch_optional(&pool)
    .await?;
    Ok(game)
}

/// Returns `true` if either `explicit_code` or the `spectator_session` cookie matches `game_id`.
#[cfg(feature = "ssr")]
pub(crate) async fn is_spectator_of_with_code(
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
    let pool = db()?;
    let ok: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM game_sessions WHERE id = ? AND spectator_code = ?)",
    )
    .bind(game_id)
    .bind(&code)
    .fetch_one(&pool)
    .await?;
    Ok(ok)
}

#[cfg(feature = "ssr")]
async fn load_spectator_roster(game_id: i64) -> Result<LobbyRoster, ServerFnError> {
    let pool = db()?;
    let teams: Vec<Team> = sqlx::query_as(
        "SELECT id, game_id, team_name
         FROM teams
         WHERE game_id = ?
         ORDER BY id ASC",
    )
    .bind(game_id)
    .fetch_all(&pool)
    .await?;

    let players: Vec<PublicPlayer> = sqlx::query_as(
        "SELECT id, team_id, player_name
         FROM players
         WHERE game_id = ? AND number_confirmed = 1
         ORDER BY player_name COLLATE NOCASE ASC",
    )
    .bind(game_id)
    .fetch_all(&pool)
    .await?;

    Ok(LobbyRoster { teams, players })
}

#[cfg(feature = "ssr")]
fn load_spectator_boxes(game_is_active: bool) -> Result<Vec<SpectatorBoxInfo>, ServerFnError> {
    if !game_is_active {
        return Ok(Vec::new());
    }
    let snaps = boxes()?.list_boxes();
    Ok(snaps
        .into_iter()
        .map(|s| {
            let (fix, ribbon_pulled, active_curse_ids) = match s.telemetry {
                Some(t) => (t.fix, t.ribbon_pulled, t.active_curse_ids),
                None => (None, false, Vec::new()),
            };
            // Strict allowlist for public spectator events: never expose SMS or raw NDEF contents (which contain the rolling claim URI).
            let recent_events = s
                .recent_events
                .into_iter()
                .filter_map(|mut ev| match &mut ev.event {
                    box_proto::BoxEvent::CurseArmed { .. }
                    | box_proto::BoxEvent::CurseViolation { .. }
                    | box_proto::BoxEvent::CurseFinished { .. }
                    | box_proto::BoxEvent::RibbonLockChanged { .. }
                    | box_proto::BoxEvent::RibbonViolation { .. } => Some(ev),
                    box_proto::BoxEvent::NfcWritten { summary } => {
                        summary.clear();
                        Some(ev)
                    }
                    box_proto::BoxEvent::SmsReceived { .. } => None,
                })
                .take(10)
                .collect();
            SpectatorBoxInfo {
                box_id: s.box_id,
                online: s.online,
                last_seen_unix: s.last_seen_unix,
                fix,
                ribbon_pulled,
                active_curse_ids,
                recent_events,
            }
        })
        .collect())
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

/// Fetch public teams & confirmed player names for a spectated game (driven by `roster_tick`).
#[server]
pub async fn get_spectator_roster(
    game_id: i64,
    code: Option<String>,
) -> Result<LobbyRoster, ServerFnError> {
    if !is_spectator_of_with_code(game_id, code.as_deref()).await? && !is_admin().await? {
        return Err(ServerFnError::new("Unauthorized"));
    }
    load_spectator_roster(game_id).await
}

/// Fetch sanitized live box telemetry & events for a spectated active game (driven by `box_tick`).
#[server]
pub async fn get_spectator_boxes(
    game_id: i64,
    code: Option<String>,
) -> Result<Vec<SpectatorBoxInfo>, ServerFnError> {
    if !is_spectator_of_with_code(game_id, code.as_deref()).await? && !is_admin().await? {
        return Err(ServerFnError::new("Unauthorized"));
    }
    let pool = db()?;
    let is_active: Option<bool> =
        sqlx::query_scalar("SELECT is_active FROM game_sessions WHERE id = ? LIMIT 1")
            .bind(game_id)
            .fetch_optional(&pool)
            .await?;
    load_spectator_boxes(is_active.unwrap_or(false))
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
