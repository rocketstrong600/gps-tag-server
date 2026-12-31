//! The log: who held The Box, and the effects that would say where it was.
use flow::{
    duration::short,
    model::{Game, LogEntry, TimerView, Tone},
    server::{log::Log, view::Viewer},
};
use sqlx::SqliteConnection;

use super::{Result, SPOOFS};
use crate::{
    models::{BoxHold, HoldEndReason, HoldStartReason},
    server::cards,
};

/// Add the holds to `log`, and leave out what isn't for `viewer`.
pub(super) async fn add(conn: &mut SqliteConnection, game: &Game, viewer: Viewer, log: &mut Log) -> Result<()> {
    log.timers.retain(|logged| !hidden(&logged.timer, viewer));
    cards::log::show(conn, game.id, viewer, log).await?;
    let holds: Vec<BoxHold> = sqlx::query_as(
        "SELECT id, game_id, team_id, started_at, ended_at, start_reason, end_reason
         FROM box_holds WHERE game_id = ? ORDER BY started_at DESC, id DESC LIMIT ?",
    )
    .bind(game.id)
    .bind(log.limit)
    .fetch_all(conn)
    .await?;
    for hold in holds {
        let entry = entry(&hold, log.team(hold.team_id));
        log.entries.push(entry);
    }
    Ok(())
}

fn entry(hold: &BoxHold, team: String) -> LogEntry {
    let took = match hold.start_reason {
        HoldStartReason::GameStart => "started holding The Box",
        HoldStartReason::Claim => "claimed The Box",
        HoldStartReason::Resume => "resumed holding The Box",
        HoldStartReason::AdminOverride => "was given The Box by the Gamemaster",
    };
    let lost = hold.end_reason.map(|reason| match reason {
        HoldEndReason::Claimed => "tagged",
        HoldEndReason::Paused => "paused",
        HoldEndReason::Completed => "game ended",
        HoldEndReason::AdminOverride => "moved by the Gamemaster",
    });
    LogEntry {
        key: format!("hold-{}", hold.id),
        timestamp: hold.started_at,
        category: "hold".into(),
        team_id: Some(hold.team_id),
        badge: "Box".into(),
        title: format!("{team} {took}"),
        detail: match hold.ended_at.zip(lost) {
            Some((end, lost)) => format!("Held {} ({lost})", short((end - hold.started_at).max(0))),
            None => "Currently holding The Box".into(),
        },
        tone: Tone::Amber,
    }
}

/// Whether `timer` isn't for `viewer` at all. A *Projection* or *Decoy* is the
/// Hunted's secret for the whole game: knowing where the signature was moved
/// to tells a Hunter where The Box really was. Only its team and the
/// Gamemasters see it until the game is over.
fn hidden(timer: &TimerView, viewer: Viewer) -> bool {
    SPOOFS.contains(&timer.effect_type.as_str())
        && match viewer {
            Viewer::Admin | Viewer::PublicCompleted => false,
            Viewer::Spectator => true,
            Viewer::Player { team_id } => team_id.is_none() || team_id != timer.target_team_id,
        }
}

#[cfg(test)]
mod tests {
    use flow::server::{games, log::game_log};

    use super::*;
    use crate::server::gps_tag::GpsTag;

    #[tokio::test]
    async fn a_spoof_is_only_seen_by_its_team_until_the_game_is_over() {
        let pool = crate::server::test_pool().await;
        sqlx::raw_sql(
            "INSERT INTO game_sessions (id, game_name, status, is_active, spectator_code, claim_code)
             VALUES (1, 'G', 'running', 1, 'S', 'C');
             INSERT INTO teams (id, game_id, team_name) VALUES (1, 1, 'Red'), (2, 1, 'Blue');
             INSERT INTO box_holds (game_id, team_id, start_reason, started_at, ended_at, end_reason)
             VALUES (1, 1, 'game_start', 0, 90, 'claimed');
             INSERT INTO timed_effects (game_id, kind, effect_type, label, target_team_id, source_team_id, duration_secs,
                                        remaining_secs, status, created_at, ended_at)
             VALUES (1, 'powerup', 'box_projection', 'Projection', 1, 1, 60, 0, 'expired', 10, 70);",
        )
        .execute(&pool)
        .await
        .unwrap();
        let rules = GpsTag::offline(&pool).await;
        let mut conn = pool.acquire().await.unwrap();
        let game = games::game_on(&mut *conn, 1).await.unwrap().unwrap();
        let mut seen = Vec::new();
        let player = |team| Viewer::Player { team_id: Some(team) };
        for viewer in [player(1), Viewer::Admin, Viewer::PublicCompleted, player(2), Viewer::Spectator] {
            let log = game_log(&rules, &mut conn, &game, viewer, 60, 100).await.unwrap();
            seen.push(log.entries.into_iter().map(|e| [e.badge, e.title, e.detail].join(" | ")).collect::<Vec<_>>());
        }
        let hold = "Box | Red started holding The Box | Held 1 min 30 s (tagged)";
        let all = [
            "expired | Projection expired (Red) | Ended (expired)",
            "Power-up | Projection on Red | 1 min · from Red",
            hold,
        ];
        assert_eq!(seen[..3], [all, all, all]);
        assert_eq!(seen[3..], [[hold], [hold]]);
    }
}
