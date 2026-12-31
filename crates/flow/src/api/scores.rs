//! How each team is doing.
use leptos::prelude::*;

use crate::model::{Scoreboard, ViewerMode};

#[cfg(feature = "ssr")]
use crate::server::{flow, scores::scoreboard, unix_now, view::game_view};

/// The scoreboard, for the Gamemaster, the game's players and its spectators,
/// or anyone once it's over.
#[server]
pub async fn get_scoreboard(
    game_id: i64,
    viewer_mode: ViewerMode,
    spectator_code: Option<String>,
) -> Result<Scoreboard, ServerFnError> {
    let flow = flow()?;
    let mut tx = flow.pool.begin().await?;
    let (game, viewer) = game_view(&mut tx, game_id, viewer_mode, spectator_code.as_deref()).await?;
    let board = scoreboard(&*flow.rules, &mut tx, &game, viewer, unix_now()).await?;
    tx.commit().await?;
    Ok(board)
}
