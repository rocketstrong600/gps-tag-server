use axum::extract::FromRef;
use flow::server::Flow;
use leptos::config::LeptosOptions;
use map::server::Map;
use messages::server::Messages;
use proof::server::Proof;

use crate::server::{cards::Cards, config::ServerConfig, mqtt::BoxManager};

/// Derive FromRef to allow multiple items in state, using Axum's
/// SubStates pattern.
#[derive(FromRef, Debug, Clone)]
pub struct AppState {
    pub leptos_options: LeptosOptions,
    pub flow: Flow,
    pub server_config: ServerConfig,
    pub boxes: BoxManager,
    pub messages: Messages,
    pub map: Map,
    pub proof: Proof,
    pub cards: Cards,
}
