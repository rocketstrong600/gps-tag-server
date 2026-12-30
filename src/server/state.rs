use axum::extract::FromRef;
use flow::server::Flow;
use leptos::config::LeptosOptions;
use proof::server::Proof;

use crate::server::{
    cards::Cards, comms::CommsQueue, config::ServerConfig, mqtt::BoxManager,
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
    pub proof: Proof,
    pub cards: Cards,
}
