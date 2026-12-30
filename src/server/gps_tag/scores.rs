//! The scoreboard: a second for each one a team holds The Box, and who has it.
use std::collections::BTreeMap;

use flow::model::{to_extra, Game, Scoreboard};
use leptos::prelude::ServerFnError;
use sqlx::SqliteConnection;

use super::Result;
use crate::{
    models::{BoxHold, BoxScore, BoxScores, HoldStartReason},
    server::{games::game_on, ledger::immunity_secs},
};

/// Add the holds to `board`, with the curses each team has on it.
pub(super) async fn add(conn: &mut SqliteConnection, game: &Game, board: &mut Scoreboard) -> Result<()> {
    let game = game_on(&mut *conn, game.id).await?.ok_or_else(|| ServerFnError::new("Game not found"))?;
    let history: Vec<BoxHold> = sqlx::query_as(
        "SELECT id, game_id, team_id, started_at, ended_at, start_reason, end_reason
         FROM box_holds WHERE game_id = ? ORDER BY started_at DESC, id DESC",
    )
    .bind(game.id)
    .fetch_all(&mut *conn)
    .await?;
    let curses: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT target_team_id, COUNT(*) FROM timed_effects
         WHERE game_id = ? AND kind = 'curse' AND status = 'active' AND target_team_id IS NOT NULL
         GROUP BY target_team_id",
    )
    .bind(game.id)
    .fetch_all(&mut *conn)
    .await?;
    let curses: BTreeMap<i64, i64> = curses.into_iter().collect();

    for team in &mut board.teams {
        let mut score = BoxScore {
            is_hunted: game.hunted_team_id == Some(team.team_id),
            hold_count: 0,
            active_curse_count: curses.get(&team.team_id).copied().unwrap_or_default(),
            bonus_secs: team.points,
        };
        for hold in history.iter().filter(|hold| hold.team_id == team.team_id) {
            // A pause splits one hold in two.
            score.hold_count += i64::from(hold.start_reason != HoldStartReason::Resume);
            match hold.ended_at {
                Some(end) => team.points += (end - hold.started_at).max(0),
                None => team.rising_since = Some(hold.started_at),
            }
        }
        team.extra = to_extra(&score);
    }
    let immunity_remaining_secs = immunity_secs(conn, &game, board.server_now).await?;
    board.extra = to_extra(&BoxScores { immunity_remaining_secs, hunted_team_id: game.hunted_team_id, history });
    Ok(())
}

#[cfg(test)]
mod tests {
    use flow::server::{games, scores::scoreboard, view::Viewer};

    use super::*;
    use crate::server::gps_tag::GpsTag;

    #[tokio::test]
    async fn a_hold_scores_until_it_ends_and_a_pause_does_not_make_two() {
        let pool = crate::server::test_pool().await;
        sqlx::raw_sql(
            "INSERT INTO game_sessions (id, game_name, status, is_active, spectator_code, claim_code, tag_immunity_secs)
             VALUES (1, 'G', 'running', 1, 'S', 'C', 60);
             INSERT INTO teams (id, game_id, team_name) VALUES (1, 1, 'Red'), (2, 1, 'Blue');
             UPDATE game_sessions SET hunted_team_id = 2;
             INSERT INTO box_holds (game_id, team_id, start_reason, started_at, ended_at, end_reason)
             VALUES (1, 1, 'game_start', 0, 100, 'claimed'), (1, 2, 'claim', 100, 120, 'paused');
             INSERT INTO box_holds (game_id, team_id, start_reason, started_at) VALUES (1, 2, 'resume', 1000);
             INSERT INTO timed_effects (game_id, kind, effect_type, label, target_team_id, duration_secs, remaining_secs)
             VALUES (1, 'curse', 'manual_timer', 'Slow', 1, 60, 60);
             INSERT INTO team_ledger (game_id, team_id, currency, delta, reason, source_type)
             VALUES (1, 2, 'time_secs', -5, 'Late', 'admin'), (1, 1, 'cash', 30, 'Start', 'starting_cash');",
        )
        .execute(&pool)
        .await
        .unwrap();
        let rules = GpsTag::offline(&pool).await;
        let mut conn = pool.acquire().await.unwrap();
        let game = games::game_on(&mut *conn, 1).await.unwrap().unwrap();
        let blue = Viewer::Player { team_id: Some(2) };
        let board = scoreboard(&rules, &mut conn, &game, blue, 1010).await.unwrap();

        let of_all = BoxScores::of(&board);
        assert_eq!((of_all.hunted_team_id, of_all.history.len()), (Some(2), 3));
        // 20 s before the pause and 10 s since.
        assert_eq!(of_all.immunity_remaining_secs, 30);
        let [red, blue] = &board.teams[..] else { panic!("two teams: {board:?}") };
        assert_eq!((red.team_id, red.total(1010), red.cash), (1, 100, None));
        assert_eq!((blue.team_id, blue.total(1010), blue.total(1020), blue.cash), (2, 25, 35, Some(0)));
        let of_red = BoxScore { is_hunted: false, hold_count: 1, active_curse_count: 1, bonus_secs: 0 };
        let of_blue = BoxScore { is_hunted: true, hold_count: 1, active_curse_count: 0, bonus_secs: -5 };
        assert_eq!((BoxScore::of(red), BoxScore::of(blue)), (of_red, of_blue));
    }
}
