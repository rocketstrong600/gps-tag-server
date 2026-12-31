//! Teams and who's on them, changed inside the caller's transaction.
use leptos::prelude::ServerFnError;
use rand::seq::{IndexedRandom, SliceRandom};

use crate::model::{Game, GameStatus, LobbyRoster, PublicPlayer, Team};

pub async fn insert_team_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    game_id: i64,
    team_name: &str,
    max_teams_rule: Option<i64>,
) -> Result<Team, ServerFnError> {
    let trimmed = team_name.trim();
    if trimmed.is_empty() {
        return Err(ServerFnError::new("Team name cannot be empty"));
    }

    if let Some(max_teams) = max_teams_rule {
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM teams WHERE game_id = ?")
            .bind(game_id)
            .fetch_one(&mut **tx)
            .await?;
        if count >= max_teams {
            return Err(ServerFnError::new("Maximum number of teams reached"));
        }
    }

    // A deleted team's id is used again. Counting photos from the time, in ms,
    // keeps the new team from showing the old one's, which phones have kept by
    // its version.
    let team = sqlx::query_as::<_, Team>(
        "INSERT INTO teams (game_id, team_name, photo_version)
         VALUES (?, ?, CAST(unixepoch('subsec') * 1000 AS INTEGER))
         RETURNING id, game_id, team_name",
    )
    .bind(game_id)
    .bind(trimmed)
    .fetch_one(&mut **tx)
    .await
    .map_err(|e| match e {
        sqlx::Error::Database(ref db_err) if db_err.is_unique_violation() => {
            ServerFnError::new("A team with that name already exists")
        }
        other => ServerFnError::from(other),
    })?;

    Ok(team)
}

pub async fn prune_empty_team_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    game_id: i64,
    team_id: i64,
) -> Result<(), ServerFnError> {
    sqlx::query(
        "DELETE FROM teams
         WHERE id = ?
           AND game_id = ?
           AND NOT EXISTS (SELECT 1 FROM players WHERE team_id = ?)",
    )
    .bind(team_id)
    .bind(game_id)
    .bind(team_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn assign_player_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    game_id: i64,
    player_id: i64,
    team_id: Option<i64>,
) -> Result<(), ServerFnError> {
    if let Some(tid) = team_id {
        let valid_team: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM teams WHERE id = ? AND game_id = ?)")
                .bind(tid)
                .bind(game_id)
                .fetch_one(&mut **tx)
                .await?;
        if !valid_team {
            return Err(ServerFnError::new("Team does not belong to this game"));
        }
    }

    let res = sqlx::query("UPDATE players SET team_id = ? WHERE id = ? AND game_id = ?")
        .bind(team_id)
        .bind(player_id)
        .bind(game_id)
        .execute(&mut **tx)
        .await?;

    if res.rows_affected() == 0 {
        return Err(ServerFnError::new("Player not found in this game"));
    }

    Ok(())
}

/// Shared projection for authorized lobby and spectator views.
pub async fn public_roster(
    pool: &sqlx::SqlitePool,
    game_id: i64,
) -> Result<LobbyRoster, ServerFnError> {
    let teams = sqlx::query_as::<_, Team>(
        "SELECT id, game_id, team_name
        FROM teams
        WHERE game_id = ?
        ORDER BY id ASC",
    )
    .bind(game_id)
    .fetch_all(pool)
    .await?;

    let players = sqlx::query_as::<_, PublicPlayer>(
        "SELECT id, team_id, player_name
        FROM players
        WHERE game_id = ? AND number_confirmed = 1
        ORDER BY player_name COLLATE NOCASE ASC",
    )
    .bind(game_id)
    .fetch_all(pool)
    .await?;

    Ok(LobbyRoster { teams, players, photo: None })
}

/// Pick a random team in `game_id` that has at least one confirmed player.
pub async fn pick_random_team_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    game_id: i64,
) -> Result<i64, ServerFnError> {
    let team_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT t.id
         FROM teams t
         JOIN players p ON p.team_id = t.id
         WHERE t.game_id = ? AND p.number_confirmed = 1
         ORDER BY t.id ASC",
    )
    .bind(game_id)
    .fetch_all(&mut **tx)
    .await?;

    team_ids
        .choose(&mut rand::rng())
        .copied()
        .ok_or_else(|| ServerFnError::new("Need at least one team with a verified player to start"))
}

pub async fn auto_assign_teams_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    game: &Game,
    reshuffle: bool,
) -> Result<(), ServerFnError> {
    let mut team_ids: Vec<i64> =
        sqlx::query_scalar("SELECT id FROM teams WHERE game_id = ? ORDER BY id ASC")
            .bind(game.id)
            .fetch_all(&mut **tx)
            .await?;

    if team_ids.is_empty() {
        let target_count = game.max_teams_rule.unwrap_or(2).max(1);
        for i in 1..=target_count {
            let team =
                insert_team_tx(tx, game.id, &format!("Team {i}"), game.max_teams_rule).await?;
            team_ids.push(team.id);
        }
    }

    // Once a game is under way, teams keep their players: a reshuffle would
    // hand people another team's cards, cash and time.
    let shuffle_all = reshuffle && game.status == GameStatus::Setup;
    let mut player_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM players WHERE game_id = ? AND number_confirmed = 1 AND (? OR team_id IS NULL)",
    )
    .bind(game.id)
    .bind(shuffle_all)
    .fetch_all(&mut **tx)
    .await?;
    player_ids.shuffle(&mut rand::rng());

    let mut sizes: Vec<(i64, i64)> = Vec::with_capacity(team_ids.len());
    for team in team_ids {
        let staying: i64 = match shuffle_all {
            true => 0,
            false => {
                sqlx::query_scalar("SELECT count(*) FROM players WHERE team_id = ? AND number_confirmed = 1")
                    .bind(team)
                    .fetch_one(&mut **tx)
                    .await?
            }
        };
        sizes.push((staying, team));
    }
    for player_id in player_ids {
        // The smallest team, so sizes stay within one of each other.
        let Some(smallest) = sizes.iter_mut().min() else { break };
        assign_player_tx(tx, game.id, player_id, Some(smallest.1)).await?;
        smallest.0 += 1;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::{
        games::game_on,
        tests::{test_flow, Plain},
    };

    #[tokio::test]
    async fn auto_assign_shuffles_everyone_in_setup_and_only_newcomers_after() {
        let pool = test_flow(Plain).await.pool;
        sqlx::raw_sql(
            "INSERT INTO game_sessions (id, game_name, is_active, spectator_code)
             VALUES (1, 'Test', 1, 'SPEC');
             INSERT INTO teams (id, game_id, team_name) VALUES (1,1,'Red'), (2,1,'Blue');
             INSERT INTO players (id, game_id, team_id, player_name, phone_number, pin, number_confirmed, confirmation_code)
             VALUES (1,1,1,'A','1','h',1,''), (2,1,1,'B','2','h',1,''), (3,1,1,'C','3','h',1,''),
                    (4,1,NULL,'D','4','h',1,''), (5,1,NULL,'E','5','h',0,'');",
        )
        .execute(&pool)
        .await
        .unwrap();
        let teams = |pool: sqlx::SqlitePool| async move {
            sqlx::query_scalar::<_, Option<i64>>("SELECT team_id FROM players ORDER BY id")
                .fetch_all(&pool)
                .await
                .unwrap()
        };
        let assign = |pool: sqlx::SqlitePool| async move {
            let mut tx = pool.begin().await.unwrap();
            let game = game_on(&mut *tx, 1).await.unwrap().unwrap();
            auto_assign_teams_tx(&mut tx, &game, true).await.unwrap();
            tx.commit().await.unwrap();
        };

        // Running: Red keeps its three, and the newcomer joins the smaller team.
        sqlx::query("UPDATE game_sessions SET status = 'running'").execute(&pool).await.unwrap();
        assign(pool.clone()).await;
        assert_eq!(teams(pool.clone()).await, [Some(1), Some(1), Some(1), Some(2), None]);

        // Setup: everyone is dealt out again, evenly. Unconfirmed players wait.
        sqlx::query("UPDATE game_sessions SET status = 'setup'").execute(&pool).await.unwrap();
        assign(pool.clone()).await;
        let after = teams(pool).await;
        assert_eq!(after[4], None);
        assert_eq!(after.iter().filter(|t| **t == Some(1)).count(), 2);
        assert_eq!(after.iter().filter(|t| **t == Some(2)).count(), 2);
    }
}
