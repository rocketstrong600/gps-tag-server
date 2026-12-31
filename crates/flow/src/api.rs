//! What pages ask the server for, and the checks on who's asking.
pub mod auth;
pub mod games;
pub mod ledger;
pub mod log;
pub mod scores;
pub mod spectator;
pub mod teams;
#[allow(clippy::too_many_arguments)] // the client half of `admin_create_timed_effect`
pub mod timers;
