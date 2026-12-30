use leptos::prelude::*;

pub use flow::api::spectator::*;

use crate::models::SpectatorBoxInfo;

#[cfg(feature = "ssr")]
use crate::api::{boxes, db};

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
            // and mask curse violation details while anonymous curses are active.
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

/// Fetch sanitized live box telemetry & events for a spectated active game (driven by `box_tick`).
/// Only active `Running` / `Paused` games expose live box GPS (stops on `Completed`).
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
        let pool = crate::server::test_pool().await;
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
