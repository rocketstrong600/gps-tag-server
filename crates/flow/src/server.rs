//! The server's side of a game. [`Flow`] is what it needs to run; the app
//! makes one, keeps it in its own state and provides it as Leptos context.
use std::{fmt, sync::Arc};

use leptos::prelude::{use_context, ServerFnError};
use sqlx::{migrate::Migrator, SqlitePool};

pub mod cookies;
pub mod events;
pub mod games;
pub mod invites;
pub mod ledger;
mod life;
pub mod log;
pub mod login;
pub mod rules;
pub mod scores;
mod start_check;
pub mod tables;
pub mod team_photos;
pub mod teams;
pub mod timers;
pub mod view;

pub use events::EventBus;
pub use login::Logins;
pub use rules::Rules;
pub use timers::Timers;

pub type Result<T> = std::result::Result<T, ServerFnError>;

/// The tables this crate reads and writes. A game can add columns of its own to
/// them.
pub fn tables() -> Migrator {
    tables::of("flow", sqlx::migrate!())
}

/// The time now, in Unix seconds, as every ledger and clock stores it.
pub fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// What the app's own settings say.
#[derive(Clone)]
pub struct Config {
    pub admin_password: String,
    /// Send cookies over HTTPS only.
    pub secure_cookies: bool,
    /// Print each player's confirmation code. For development.
    pub log_codes: bool,
    /// The time zone of a game that has none of its own, by its IANA name.
    pub time_zone: String,
}

impl Default for Config {
    fn default() -> Self {
        Self { admin_password: String::new(), secure_cookies: false, log_codes: false, time_zone: "UTC".into() }
    }
}

/// Everything the server needs for any game. Cheap to clone.
#[derive(Clone)]
pub struct Flow {
    pub pool: SqlitePool,
    pub events: EventBus,
    pub logins: Logins,
    pub timers: Timers,
    pub config: Config,
    pub rules: Arc<dyn Rules>,
}

impl fmt::Debug for Flow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The configuration holds the Gamemaster's password.
        f.write_str("Flow")
    }
}

impl Flow {
    pub fn new(pool: SqlitePool, events: EventBus, config: Config, rules: impl Rules) -> Self {
        let rules = Arc::new(rules);
        Self { pool, events, logins: Logins::default(), timers: Timers::default(), config, rules }
    }

    /// Run timers out as they fall due, and forget old sign-ins. Call once,
    /// when the rules are ready for either.
    pub fn start(&self) {
        tokio::spawn(self.clone().run_timers());
        tokio::spawn(cookies::forget_old_sessions(self.pool.clone()));
    }
}

/// The request's [`Flow`].
pub fn flow() -> Result<Flow> {
    use_context().ok_or_else(|| ServerFnError::new("Flow missing from context"))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A game's server with nothing in it. One connection: each connection
    /// to `:memory:` would get a database of its own.
    pub(crate) async fn test_flow(rules: impl Rules) -> Flow {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        tables().run(&pool).await.unwrap();
        Flow::new(pool, EventBus::new(), Config::default(), rules)
    }

    /// Rules that leave everything as it comes.
    pub(crate) struct Plain;
    impl Rules for Plain {}
}
