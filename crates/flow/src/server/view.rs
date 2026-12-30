//! Who's looking at a game, so a page only gets what it may show.
use leptos::prelude::ServerFnError;
use sqlx::SqliteConnection;

use super::Result;
use crate::{
    api::{
        auth::{active_player_on, is_admin_on},
        spectator::is_spectator_of_with_code,
    },
    model::{Game, GameStatus, ViewerMode},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Viewer {
    Admin,
    Spectator,
    Player { team_id: Option<i64> },
    /// Anyone at all: the game is over, so nothing is secret.
    PublicCompleted,
}

/// Check that whoever asks may see `game` as `mode`, and say what they are.
/// Read it with the data it's for, in one transaction. Only the role asked for
/// is checked: a Gamemaster on the spectators' page sees what a spectator does.
pub async fn viewer(
    conn: &mut SqliteConnection,
    game: &Game,
    mode: ViewerMode,
    spectator_code: Option<&str>,
) -> Result<Viewer> {
    let over = game.status == GameStatus::Completed;
    let viewer = match mode {
        ViewerMode::Admin => is_admin_on(&mut *conn).await?.then_some(Viewer::Admin),
        _ if over => Some(Viewer::PublicCompleted),
        ViewerMode::Spectator => {
            is_spectator_of_with_code(&mut *conn, game.id, spectator_code).await?.then_some(Viewer::Spectator)
        }
        ViewerMode::Player => active_player_on(&mut *conn)
            .await?
            .filter(|p| p.number_confirmed && p.game_id == game.id)
            .map(|p| Viewer::Player { team_id: p.team_id }),
    };
    viewer.ok_or_else(|| ServerFnError::new("Unauthorized"))
}
