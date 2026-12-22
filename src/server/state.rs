use axum::extract::FromRef;
use leptos::config::LeptosOptions;
use sqlx::SqlitePool;

use crate::server::{
    ai::Decisions, comms::CommsQueue, config::ServerConfig, effects::EffectsManager,
    events::EventBus, login::Logins, mqtt::BoxManager,
};

/// Derive FromRef to allow multiple items in state, using Axum's
/// SubStates pattern.
#[derive(FromRef, Debug, Clone)]
pub struct AppState {
    pub leptos_options: LeptosOptions,
    pub pool: SqlitePool,
    pub server_config: ServerConfig,
    pub events: EventBus,
    pub boxes: BoxManager,
    pub comms: CommsQueue,
    pub effects: EffectsManager,
    pub decisions: Decisions,
    pub logins: Logins,
}
