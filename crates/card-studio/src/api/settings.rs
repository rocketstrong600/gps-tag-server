//! What the Gamemaster sets for a game's cards before it starts.
use leptos::prelude::*;

use crate::model::GameSettings;

#[cfg(feature = "ssr")]
use crate::server::{cards, settings};
#[cfg(feature = "ssr")]
use flow::api::auth::require_admin;

/// Save a game's card numbers and time zone together, while it's in setup.
#[server(input = leptos::server_fn::codec::Json)]
pub async fn admin_update_game_settings(game_id: i64, settings: GameSettings) -> Result<(), ServerFnError> {
    require_admin().await?;
    let flow = cards()?.flow;
    let active = settings::save(&flow, game_id, settings).await?;
    flow.game_changed(game_id, active);
    Ok(())
}
