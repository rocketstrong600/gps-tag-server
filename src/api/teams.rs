use leptos::prelude::*;

use crate::models::{AdminGameRoster, LobbyRoster, Team};

#[cfg(feature = "ssr")]
use crate::{
    api::{
        auth::{require_admin, require_confirmed_player},
        db, events,
        games::get_active_game,
    },
    models::{GameStatus, Player, ServerEvent, TeamAllocRule},
    server::{
        games::game_on,
        ledger::record_ledger_tx,
        teams::{
            assign_player_tx, auto_assign_teams_tx, ensure_holder_tx, insert_team_tx,
            prune_empty_team_tx, public_roster,
        },
    },
};

/// Get teams and non-sensitive player info for the active game's lobby
#[server]
pub async fn get_lobby_roster() -> Result<LobbyRoster, ServerFnError> {
    let pool = db()?;
    let player = require_confirmed_player().await?;
    let mut roster = public_roster(&pool, player.game_id).await?;
    roster.photo = sqlx::query_as(
        "SELECT t.game_id, t.id AS team_id, t.photo_version AS version, t.photo_jpeg IS NOT NULL AS ready
         FROM teams t JOIN players p ON p.team_id = t.id
         WHERE p.id = ? AND t.game_id = ? AND p.number_confirmed",
    )
    .bind(player.id)
    .bind(player.game_id)
    .fetch_optional(&pool)
    .await?;
    Ok(roster)
}

/// The small player pictures are fixed at the start. Fetch them together
/// once so scoreboard refreshes and target changes reuse the same bytes.
#[server]
pub async fn get_team_bubbles(game_id: i64) -> Result<std::collections::BTreeMap<i64, String>, ServerFnError> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let player = require_confirmed_player().await?;
    if player.game_id != game_id {
        return Err(ServerFnError::new("Unauthorized"));
    }
    let rows = sqlx::query_as::<_, (i64, Vec<u8>)>(
        "SELECT t.id, t.photo_bubble FROM teams t JOIN game_sessions g ON g.id = t.game_id
         WHERE t.game_id = ? AND g.is_active AND g.status <> 'setup' AND t.photo_bubble IS NOT NULL",
    )
    .bind(game_id)
    .fetch_all(&db()?)
    .await?;
    Ok(rows.into_iter().map(|(id, jpeg)| {
        (id, format!("data:image/jpeg;base64,{}", STANDARD.encode(jpeg)))
    }).collect())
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

    let photos = sqlx::query_as::<_, (i64, i64)>(
        "SELECT id, photo_version FROM teams WHERE game_id = ? AND photo_jpeg IS NOT NULL",
    )
    .bind(game_id)
    .fetch_all(&pool)
    .await?
    .into_iter()
    .collect();
    Ok(AdminGameRoster { teams, players, photos })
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
    // Seed starting cash for late-created teams when the game is already underway.
    if matches!(game.status, GameStatus::Running | GameStatus::Paused) && game.starting_cash > 0 {
        record_ledger_tx(
            &mut tx,
            game.id,
            team.id,
            crate::models::LedgerCurrency::Cash,
            game.starting_cash,
            "Starting cash",
            crate::models::LedgerSourceType::StartingCash,
            None,
            crate::server::unix_now(),
        )
        .await?;
    }
    // A late team holds the standing cards too, such as photo tag.
    if matches!(game.status, GameStatus::Running | GameStatus::Paused) {
        crate::server::cards::deal_standing_tx(&mut tx, game.id, crate::server::unix_now())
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

/// Randomly spread confirmed players evenly across the teams, creating some if
/// there are none. Once the game has started, only players without a team move.
#[server]
pub async fn admin_auto_assign_teams(game_id: i64) -> Result<(), ServerFnError> {
    require_admin().await?;
    let mut tx = db()?.begin_with("BEGIN IMMEDIATE").await?;
    let game = game_on(&mut *tx, game_id)
        .await?
        .ok_or_else(|| ServerFnError::new("Game not found"))?;
    auto_assign_teams_tx(&mut tx, &game, true).await?;
    ensure_holder_tx(&mut tx, game_id).await?;
    tx.commit().await?;

    let bus = events()?;
    bus.emit_game(game.id, ServerEvent::RosterChanged { game_id: game.id });
    // Also refresh running players' own HomePage views so their team & role cards update live.
    bus.emit_game(game.id, ServerEvent::PlayerChanged);
    Ok(())
}
