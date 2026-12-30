//! The server's side of a game. [`Flow`] is what it needs to run; the app
//! makes one, keeps it in its own state and provides it as Leptos context.
use leptos::prelude::{use_context, ServerFnError};
use sqlx::SqlitePool;

pub mod cookies;
pub mod events;

pub use events::EventBus;

pub type Result<T> = std::result::Result<T, ServerFnError>;

/// The time now, in Unix seconds, as every ledger and clock stores it.
pub fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// What the app's own settings say.
#[derive(Clone, Debug, Default)]
pub struct Config {
    /// Send cookies over HTTPS only.
    pub secure_cookies: bool,
}

/// Everything the server needs for any game. Cheap to clone.
#[derive(Clone, Debug)]
pub struct Flow {
    pub pool: SqlitePool,
    pub events: EventBus,
    pub config: Config,
}

/// The request's [`Flow`].
pub fn flow() -> Result<Flow> {
    use_context().ok_or_else(|| ServerFnError::new("Flow missing from context"))
}
