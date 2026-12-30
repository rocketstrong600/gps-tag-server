//! Texts and voice calls to players' phones: a queue that survives a restart,
//! sent one at a time by whatever the game has to send them with.
//! `docs/MESSAGES.md` says how a game uses it.

// Release builds monomorphise the large Leptos view types deeply enough to pass the default limit of 128.
#![recursion_limit = "256"]

pub mod api;
pub mod events;
pub mod model;
#[cfg(feature = "ssr")]
pub mod server;
pub mod ui;
