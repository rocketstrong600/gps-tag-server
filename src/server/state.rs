use axum::extract::FromRef;
use flow::server::Flow;
use leptos::config::LeptosOptions;

use crate::server::{
    ai::Decisions, comms::CommsQueue, config::ServerConfig, effects::EffectsManager, login::Logins,
    mqtt::BoxManager,
};

/// Derive FromRef to allow multiple items in state, using Axum's
/// SubStates pattern.
#[derive(FromRef, Debug, Clone)]
pub struct AppState {
    pub leptos_options: LeptosOptions,
    pub flow: Flow,
    pub server_config: ServerConfig,
    pub boxes: BoxManager,
    pub comms: CommsQueue,
    pub effects: EffectsManager,
    pub decisions: Decisions,
    pub logins: Logins,
}
