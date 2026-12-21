use leptos::prelude::*;

use crate::models::{AdminGameRoster, LobbyRoster, Team};

#[cfg(feature = "ssr")]
use crate::{
    api::{
        auth::{require_admin, require_confirmed_player},
        db, events,
        games::{game_on, get_active_game},
    },
    models::{GameSession, GameStatus, Player, PublicPlayer, ServerEvent, TeamAllocRule},
};

#[cfg(feature = "ssr")]
async fn insert_team_tx(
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

    let team = sqlx::query_as::<_, Team>(
        "INSERT INTO teams (game_id, team_name)
         VALUES (?, ?)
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

#[cfg(feature = "ssr")]
async fn prune_empty_team_tx(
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

#[cfg(feature = "ssr")]
async fn assign_player_tx(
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

/// Get Team
#[server]
pub async fn get_team(team_id: i64) -> Result<Team, ServerFnError> {
    let pool = db()?;

    let team = sqlx::query_as::<_, Team>(
        "SELECT id, game_id, team_name
        FROM teams
        WHERE id=?
        LIMIT 1",
    )
    .bind(team_id)
    .fetch_one(&pool)
    .await?;
    Ok(team)
}

/// Get teams and non-sensitive player info for the active game's lobby
#[server]
pub async fn get_lobby_roster() -> Result<LobbyRoster, ServerFnError> {
    let pool = db()?;
    let player = require_confirmed_player().await?;
    public_roster(&pool, player.game_id).await
}

/// Shared projection for authorized lobby and spectator views.
#[cfg(feature = "ssr")]
pub(crate) async fn public_roster(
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

    Ok(LobbyRoster { teams, players })
}

/// Get teams and full player info for a game (Gamemaster only)
#[server]
pub async fn get_admin_roster(game_id: i64) -> Result<AdminGameRoster, ServerFnError> {
    let pool = db()?;
    require_admin().await?;

    let teams = sqlx::query_as::<_, Team>(
        "SELECT id, game_id, team_name
        FROM teams
        WHERE game_id = ?
        ORDER BY id ASC",
    )
    .bind(game_id)
    .fetch_all(&pool)
    .await?;

    let players = sqlx::query_as::<_, Player>(
        "SELECT id, game_id, team_id, player_name, phone_number, number_confirmed
        FROM players
        WHERE game_id = ?
        ORDER BY player_name COLLATE NOCASE ASC",
    )
    .bind(game_id)
    .fetch_all(&pool)
    .await?;

    Ok(AdminGameRoster { teams, players })
}

/// Create a new team as a player (Setup + TeamAllocRule::User) and join it
#[server]
pub async fn create_team(team_name: String) -> Result<Team, ServerFnError> {
    let player = require_confirmed_player().await?;
    let game = get_active_game()
        .await?
        .ok_or_else(|| ServerFnError::new("No active game"))?;

    if game.status != GameStatus::Setup {
        return Err(ServerFnError::new("Teams can only be created during setup"));
    }
    if game.team_alloc_rule != TeamAllocRule::User {
        return Err(ServerFnError::new(
            "Players cannot create teams in this game",
        ));
    }

    let pool = db()?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    // Re-verify Setup + User rules inside the write transaction to avoid racing game start.
    let allowed: bool = sqlx::query_scalar(
        "SELECT EXISTS(
             SELECT 1 FROM game_sessions
             WHERE id = ? AND is_active = 1 AND status = 'setup' AND team_alloc_rule = 'user'
         )",
    )
    .bind(game.id)
    .fetch_one(&mut *tx)
    .await?;
    if !allowed {
        return Err(ServerFnError::new("Teams can only be created during setup"));
    }
    let prev_team_id: Option<i64> =
        sqlx::query_scalar("SELECT team_id FROM players WHERE id = ? AND game_id = ? LIMIT 1")
            .bind(player.id)
            .bind(game.id)
            .fetch_optional(&mut *tx)
            .await?
            .flatten();
    let team = insert_team_tx(&mut tx, game.id, &team_name, game.max_teams_rule).await?;
    assign_player_tx(&mut tx, game.id, player.id, Some(team.id)).await?;
    if let Some(old_tid) = prev_team_id {
        if old_tid != team.id {
            prune_empty_team_tx(&mut tx, game.id, old_tid).await?;
        }
    }
    tx.commit().await?;
    events()?.emit_game(game.id, ServerEvent::RosterChanged { game_id: game.id });

    Ok(team)
}

/// Join, switch, or leave (`None`) a team as a player (Setup + TeamAllocRule::User)
#[server]
pub async fn select_team(team_id: Option<i64>) -> Result<(), ServerFnError> {
    let player = require_confirmed_player().await?;
    let game = get_active_game()
        .await?
        .ok_or_else(|| ServerFnError::new("No active game"))?;

    if game.status != GameStatus::Setup {
        return Err(ServerFnError::new("Teams can only be changed during setup"));
    }
    if game.team_alloc_rule != TeamAllocRule::User {
        return Err(ServerFnError::new("Players cannot pick teams in this game"));
    }

    let pool = db()?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let allowed: bool = sqlx::query_scalar(
        "SELECT EXISTS(
             SELECT 1 FROM game_sessions
             WHERE id = ? AND is_active = 1 AND status = 'setup' AND team_alloc_rule = 'user'
         )",
    )
    .bind(game.id)
    .fetch_one(&mut *tx)
    .await?;
    if !allowed {
        return Err(ServerFnError::new("Teams can only be changed during setup"));
    }
    let prev_team_id: Option<i64> =
        sqlx::query_scalar("SELECT team_id FROM players WHERE id = ? AND game_id = ? LIMIT 1")
            .bind(player.id)
            .bind(game.id)
            .fetch_optional(&mut *tx)
            .await?
            .flatten();
    assign_player_tx(&mut tx, game.id, player.id, team_id).await?;
    // Auto-delete a player-formed team during Setup when the last member leaves or switches away.
    if let Some(old_tid) = prev_team_id {
        if Some(old_tid) != team_id {
            prune_empty_team_tx(&mut tx, game.id, old_tid).await?;
        }
    }
    tx.commit().await?;
    events()?.emit_game(game.id, ServerEvent::RosterChanged { game_id: game.id });

    Ok(())
}

/// Create a team for any game as Gamemaster
#[server]
pub async fn admin_create_team(game_id: i64, team_name: String) -> Result<Team, ServerFnError> {
    require_admin().await?;
    let mut tx = db()?.begin_with("BEGIN IMMEDIATE").await?;
    let game = game_on(&mut *tx, game_id)
        .await?
        .ok_or_else(|| ServerFnError::new("Game not found"))?;
    let team = insert_team_tx(&mut tx, game.id, &team_name, game.max_teams_rule).await?;
    // Seed starting cash for late-created teams when the game is already underway (B12).
    if matches!(game.status, GameStatus::Running | GameStatus::Paused) && game.starting_cash > 0 {
        crate::api::ledger::record_ledger_tx(
            &mut tx,
            game.id,
            team.id,
            crate::models::LedgerCurrency::Cash,
            game.starting_cash,
            "Starting cash",
            crate::models::LedgerSourceType::StartingCash,
            None,
            crate::api::ledger::unix_now(),
        )
        .await?;
    }
    // A late team holds the standing cards too, such as photo tag.
    if matches!(game.status, GameStatus::Running | GameStatus::Paused) {
        crate::server::cards::deal_standing_tx(&mut tx, game.id, crate::api::ledger::unix_now())
            .await?;
    }
    tx.commit().await?;
    let bus = events()?;
    bus.emit_game(game.id, ServerEvent::TeamsChanged { game_id: game.id });

    Ok(team)
}

/// Delete a team as Gamemaster (only allowed during Setup to protect hold ledger history)
#[server]
pub async fn admin_delete_team(team_id: i64) -> Result<(), ServerFnError> {
    require_admin().await?;
    let pool = db()?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let game_id: Option<i64> = sqlx::query_scalar(
        "DELETE FROM teams
         WHERE id = ?
           AND game_id IN (SELECT id FROM game_sessions WHERE status = 'setup')
         RETURNING game_id",
    )
    .bind(team_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some(game_id) = game_id else {
        let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM teams WHERE id = ?)")
            .bind(team_id)
            .fetch_one(&mut *tx)
            .await?;
        if exists {
            return Err(ServerFnError::new(
                "Teams can only be deleted while the game is in setup",
            ));
        }
        return Ok(());
    };
    tx.commit().await?;

    events()?.emit_game(game_id, ServerEvent::RosterChanged { game_id });
    Ok(())
}

/// Check the final roster after a whole GM operation, including bulk shuffles.
/// Returning an error rolls back the team changes along with any deleted sessions.
#[cfg(feature = "ssr")]
pub(crate) async fn ensure_holder_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    game_id: i64,
) -> Result<(), ServerFnError> {
    let stranded: bool = sqlx::query_scalar(
        "SELECT EXISTS(
             SELECT 1 FROM game_sessions g
             WHERE g.id = ? AND g.status IN ('running', 'paused')
               AND NOT EXISTS (
                   SELECT 1 FROM players p JOIN teams t ON t.id = p.team_id AND t.game_id = p.game_id
                   WHERE p.game_id = g.id AND t.id = g.hunted_team_id AND p.number_confirmed = 1
               )
         )",
    )
    .bind(game_id)
    .fetch_one(&mut **tx)
    .await?;
    if stranded {
        return Err(ServerFnError::new(
            "The team holding the box needs a verified player. Assign one or give the box to another team first.",
        ));
    }
    Ok(())
}

/// Assign or unassign (`None`) any player to a team as Gamemaster
#[server]
pub async fn admin_assign_player(
    game_id: i64,
    player_id: i64,
    team_id: Option<i64>,
) -> Result<(), ServerFnError> {
    require_admin().await?;
    let pool = db()?;

    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    assign_player_tx(&mut tx, game_id, player_id, team_id).await?;
    ensure_holder_tx(&mut tx, game_id).await?;
    tx.commit().await?;
    let bus = events()?;
    bus.emit_game(game_id, ServerEvent::RosterChanged { game_id });
    // Also refresh the moved player's own HomePage (so role/team cards update live while Running/Paused).
    bus.emit_player(player_id, ServerEvent::PlayerChanged);

    Ok(())
}

#[cfg(feature = "ssr")]
pub(crate) async fn auto_assign_teams_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    game: &GameSession,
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

    let mut player_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM players WHERE game_id = ? AND number_confirmed = 1 ORDER BY id ASC",
    )
    .bind(game.id)
    .fetch_all(&mut **tx)
    .await?;

    // Fisher-Yates shuffle using CSPRNG bytes from Uuid::new_v4
    for i in (1..player_ids.len()).rev() {
        let bytes = uuid::Uuid::new_v4();
        let r = u64::from_le_bytes(bytes.as_bytes()[0..8].try_into().unwrap()) as usize;
        player_ids.swap(i, r % (i + 1));
    }

    for (idx, player_id) in player_ids.into_iter().enumerate() {
        let tid = team_ids[idx % team_ids.len()];
        assign_player_tx(tx, game.id, player_id, Some(tid)).await?;
    }

    Ok(())
}

/// Randomly distribute confirmed players evenly across teams (creating default teams if none exist)
#[server]
pub async fn admin_auto_assign_teams(game_id: i64) -> Result<(), ServerFnError> {
    require_admin().await?;
    let mut tx = db()?.begin_with("BEGIN IMMEDIATE").await?;
    let game = game_on(&mut *tx, game_id)
        .await?
        .ok_or_else(|| ServerFnError::new("Game not found"))?;
    auto_assign_teams_tx(&mut tx, &game).await?;
    ensure_holder_tx(&mut tx, game_id).await?;
    tx.commit().await?;

    let bus = events()?;
    bus.emit_game(game.id, ServerEvent::RosterChanged { game_id: game.id });
    // Also refresh running players' own HomePage views so their team & role cards update live (B12).
    bus.emit_game(game.id, ServerEvent::PlayerChanged);
    Ok(())
}

#[cfg(all(test, feature = "ssr"))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn running_and_paused_holders_need_a_verified_member() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::migrate!().run(&pool).await.unwrap();
        sqlx::raw_sql(
            "INSERT INTO game_sessions (id, game_name, status, spectator_code, claim_code)
             VALUES (1, 'Test', 'running', 'SPEC', 'CLAIM');
             INSERT INTO teams (id, game_id, team_name) VALUES (1,1,'Red'), (2,1,'Blue');
             INSERT INTO players (id, game_id, team_id, player_name, phone_number, pin, number_confirmed, confirmation_code)
             VALUES (1,1,1,'Alex','1','hash',1,''), (2,1,1,'Sam','2','hash',0,'');
             UPDATE game_sessions SET hunted_team_id = 1;",
        ).execute(&pool).await.unwrap();
        for status in ["running", "paused"] {
            sqlx::query("UPDATE game_sessions SET status = ?")
                .bind(status)
                .execute(&pool)
                .await
                .unwrap();
            let mut tx = pool.begin().await.unwrap();
            ensure_holder_tx(&mut tx, 1).await.unwrap();
            assign_player_tx(&mut tx, 1, 1, Some(2)).await.unwrap();
            assert!(ensure_holder_tx(&mut tx, 1).await.is_err());
            tx.rollback().await.unwrap();
            let mut tx = pool.begin().await.unwrap();
            sqlx::query("UPDATE game_sessions SET hunted_team_id = 2")
                .execute(&mut *tx)
                .await
                .unwrap();
            assert!(ensure_holder_tx(&mut tx, 1).await.is_err());
            assign_player_tx(&mut tx, 1, 1, Some(2)).await.unwrap();
            ensure_holder_tx(&mut tx, 1).await.unwrap();
            tx.rollback().await.unwrap();
        }
    }
}
