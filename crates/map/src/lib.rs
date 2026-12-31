//! The map of a game played outdoors: the sectors the Gamemaster draws on it,
//! and the live map with whatever the game puts there for each viewer.
//! `docs/MAP.md` says how a game uses it.

// Release builds monomorphise the large Leptos view types deeply enough to pass the default limit of 128.
#![recursion_limit = "256"]

pub mod api;
pub mod events;
pub mod model;
#[cfg(feature = "ssr")]
pub mod server;
pub mod ui;
