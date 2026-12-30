//! The scoreboard: what the ledger and play have given each team.
use std::cmp::Reverse;

use sqlx::SqliteConnection;

use super::{ledger::standings, view::Viewer, Result, Rules};
use crate::model::{Game, Scoreboard, Team, TeamScore};

/// How `game` stands at `now`, as `viewer` may see it.
pub async fn scoreboard(
    rules: &dyn Rules,
    conn: &mut SqliteConnection,
    game: &Game,
    viewer: Viewer,
    now: i64,
) -> Result<Scoreboard> {
    let teams: Vec<Team> = sqlx::query_as("SELECT id, game_id, team_name FROM teams WHERE game_id = ? ORDER BY id")
        .bind(game.id)
        .fetch_all(&mut *conn)
        .await?;
    let standings = standings(conn, game.id).await?;
    let teams = teams.into_iter().map(|team| {
        let standing = standings.get(&team.id).copied().unwrap_or_default();
        TeamScore {
            team_id: team.id,
            team_name: team.team_name,
            points: standing.score,
            rising_since: None,
            cash: viewer.sees_cash_of(team.id).then_some(standing.cash),
            extra: Default::default(),
        }
    });
    let mut board = Scoreboard {
        game_id: game.id,
        status: game.status,
        server_now: now,
        teams: teams.collect(),
        extra: Default::default(),
    };
    rules.scores(conn, game, &mut board).await?;
    board.teams.sort_by_key(|team| (Reverse(team.total(now)), team.team_id));
    Ok(board)
}
