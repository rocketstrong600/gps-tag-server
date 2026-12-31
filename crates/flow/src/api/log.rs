//! What happened in a game so far.
use leptos::prelude::*;

use crate::model::{GameLog, ViewerMode};

#[cfg(feature = "ssr")]
use crate::server::{flow, log::game_log, unix_now, view::game_view};

/// The game's log and the timers going, for whoever may see its scoreboard.
/// What each viewer may not know is left out here, not on the page.
#[server]
pub async fn get_game_log(
    game_id: i64,
    viewer_mode: ViewerMode,
    spectator_code: Option<String>,
    limit: Option<i64>,
) -> Result<GameLog, ServerFnError> {
    let flow = flow()?;
    let mut tx = flow.pool.begin().await?;
    let (game, viewer) = game_view(&mut tx, game_id, viewer_mode, spectator_code.as_deref()).await?;
    let limit = limit.unwrap_or(60).clamp(10, 200);
    let log = game_log(&*flow.rules, &mut tx, &game, viewer, limit, unix_now()).await?;
    tx.commit().await?;
    Ok(log)
}
