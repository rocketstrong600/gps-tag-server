use leptos::prelude::*;

use crate::models::{LobbyRoster, SpectatorBoxInfo, SpectatorState};

#[cfg(feature = "ssr")]
use crate::{
    api::{auth::is_admin_on, boxes, db, teams::public_roster},
    models::GameSession,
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
                starting_cash, challenge_hand_limit, curse_hand_limit,
                powerup_hand_limit, time_zone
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
pub(crate) async fn is_spectator_of_with_code<'e>(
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
async fn require_spectator_or_admin(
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

#[cfg(feature = "ssr")]
fn project_spectator_boxes(
    snaps: Vec<box_proto::BoxSnapshot>,
    live_since: i64,
    now: i64,
    mask_curse_details: bool,
) -> Vec<SpectatorBoxInfo> {
    // Timestamps have second precision. Exclude the boundary second itself because
    // a packet from just before the switch can carry the same timestamp.
    let in_window = |time: i64| time > live_since && time <= now;
    snaps
        .into_iter()
        .map(|s| {
            let telemetry = s.telemetry.filter(|t| in_window(t.ts_unix));
            let (fix, ribbon_pulled, active_curse_ids) = match telemetry {
                Some(t) => {
                    // A fresh packet can still contain a previous game's last known position.
                    let fix = t
                        .fix
                        .filter(|f| f.utc_ms.is_some_and(|ms| in_window((ms / 1_000) as i64)));
                    (fix, t.ribbon_pulled, t.active_curse_ids)
                }
                None => (None, false, Vec::new()),
            };
            // Strict allowlist for public spectator events: never expose SMS or raw NDEF contents,
            // and mask curse violation details while anonymous curses are active (S2).
            let recent_events = s
                .recent_events
                .into_iter()
                .filter(|ev| in_window(ev.occurred_at_unix))
                .filter_map(|mut ev| match &mut ev.event {
                    box_proto::BoxEvent::CurseViolation {
                        accel_mg,
                        gyro_dps,
                        speed_mps,
                        ..
                    } => {
                        if mask_curse_details {
                            *accel_mg = None;
                            *gyro_dps = None;
                            *speed_mps = None;
                        }
                        Some(ev)
                    }
                    box_proto::BoxEvent::CurseArmed { .. }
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
        .collect()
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
    let pool = db()?;
    require_spectator_or_admin(&pool, game_id, code.as_deref()).await?;
    public_roster(&pool, game_id).await
}

/// Fetch sanitized live box telemetry & events for a spectated active game (driven by `box_tick`).
/// Only active `Running` / `Paused` games expose live box GPS (stops on `Completed`) (S2).
#[server]
pub async fn get_spectator_boxes(
    game_id: i64,
    code: Option<String>,
) -> Result<Vec<SpectatorBoxInfo>, ServerFnError> {
    let pool = db()?;
    let manager = boxes()?;
    require_spectator_or_admin(&pool, game_id, code.as_deref()).await?;
    // Capture before the final database check. An old game cannot authorize a
    // cache read performed after a different game became active.
    let snaps = manager.list_boxes();
    let window: Option<(i64, i64, bool)> = sqlx::query_as(
        "SELECT spectator_live_since, unixepoch(), EXISTS(
             SELECT 1 FROM timed_effects WHERE game_id = g.id AND kind = 'curse' AND status = 'active'
         )
         FROM game_sessions g WHERE id = ? AND is_active = 1
           AND status IN ('running', 'paused') AND spectator_live_since IS NOT NULL",
    )
    .bind(game_id)
    .fetch_optional(&pool)
    .await?;
    let Some((since, now, mask)) = window else {
        return Ok(Vec::new());
    };
    Ok(project_spectator_boxes(snaps, since, now, mask))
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

#[cfg(all(test, feature = "ssr"))]
mod tests {
    use super::*;
    use box_proto::{BoxEvent, BoxEventEnvelope, BoxGnssFix, BoxSnapshot, BoxTelemetry};

    #[test]
    fn spectator_window_filters_delayed_events_and_republished_fixes() {
        let snapshot = BoxSnapshot {
            box_id: "box".into(),
            online: true,
            last_seen_unix: 110,
            status: None,
            telemetry: Some(BoxTelemetry {
                ts_unix: 109,
                fix: Some(BoxGnssFix {
                    latitude: 1.0,
                    longitude: 2.0,
                    accuracy_m: None,
                    altitude_m: None,
                    speed_mps: None,
                    heading_deg: None,
                    satellites_used: None,
                    utc_ms: Some(99000),
                }),
                ..Default::default()
            }),
            recent_events: [98, 100, 103, 111]
                .into_iter()
                .map(|ts| BoxEventEnvelope {
                    occurred_at_unix: ts,
                    event_id: ts.to_string(),
                    event: BoxEvent::NfcWritten {
                        summary: "private".into(),
                    },
                })
                .collect(),
        };
        let mut current = snapshot.clone();
        current
            .telemetry
            .as_mut()
            .unwrap()
            .fix
            .as_mut()
            .unwrap()
            .utc_ms = Some(108000);
        let mut undated = snapshot.clone();
        undated
            .telemetry
            .as_mut()
            .unwrap()
            .fix
            .as_mut()
            .unwrap()
            .utc_ms = None;
        let result = project_spectator_boxes(vec![snapshot, current, undated], 100, 110, false);
        assert!(result[0].fix.is_none());
        assert!(result[1].fix.is_some());
        assert!(result[2].fix.is_none());
        let events = &result[0].recent_events;
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].occurred_at_unix, 103);
        assert_eq!(
            events[0].event,
            BoxEvent::NfcWritten {
                summary: String::new()
            }
        );
    }

    #[tokio::test]
    async fn pause_preserves_the_window_but_reactivation_opens_a_new_one() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::migrate!().run(&pool).await.unwrap();
        sqlx::raw_sql(
            "INSERT INTO game_sessions (id, game_name, is_active, spectator_code, claim_code)
             VALUES (1, 'Test', 1, 'SPEC', 'CLAIM');
             UPDATE game_sessions SET status = 'running';",
        )
        .execute(&pool)
        .await
        .unwrap();
        let since = || {
            sqlx::query_scalar::<_, i64>("SELECT spectator_live_since FROM game_sessions")
                .fetch_one(&pool)
        };
        assert!(since().await.unwrap() > 1);
        sqlx::raw_sql(
            "UPDATE game_sessions SET spectator_live_since = 1;
                       UPDATE game_sessions SET status = 'paused';
                       UPDATE game_sessions SET status = 'running';",
        )
        .execute(&pool)
        .await
        .unwrap();
        assert_eq!(since().await.unwrap(), 1);
        sqlx::raw_sql(
            "UPDATE game_sessions SET status = 'paused', is_active = 0;
                       UPDATE game_sessions SET is_active = 1;",
        )
        .execute(&pool)
        .await
        .unwrap();
        assert!(since().await.unwrap() > 1);
    }
}
