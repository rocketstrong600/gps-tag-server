//! The part of a game played outdoors that isn't about its rules: games,
//! teams, players and signing in, the clock and the score, and telling every
//! phone when something changes. `docs/FLOW.md` says how a game uses it.
pub mod api;
pub mod duration;
pub mod events;
pub mod gps;
pub mod live;
pub mod model;
#[cfg(feature = "ssr")]
pub mod server;
pub mod ui;
