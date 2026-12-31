//! The server's side of proof. [`Proof`] is what it needs to run; the app makes
//! one beside its [`Flow`], keeps it in its own state and provides it as Leptos
//! context.
use std::{fmt, sync::Arc};

use flow::server::{Flow, Result};
use leptos::prelude::{use_context, ServerFnError};
use sqlx::{migrate::Migrator, SqliteConnection};

mod asker;
mod gemini;
pub mod media;
pub mod review;
pub mod settle;
pub mod submissions;
pub mod worker;

pub use asker::{Ask, Asker, Decision, Outcome, To, Verdict};
pub use settle::{Settle, Settled};
pub use worker::Worker;

/// The tables this crate reads and writes. They go after Flow's.
pub fn tables() -> Migrator {
    flow::server::tables::of("proof", sqlx::migrate!())
}

/// What the app's own settings say.
#[derive(Clone, Default)]
pub struct Config {
    /// Where recordings are kept. Never serve it as static files.
    pub uploads_dir: String,
    /// The Decisions API model that judges what the Gamemaster doesn't.
    pub decision_model: String,
    pub decision_api_base: String,
    /// Without a key, what the model would have judged goes to the Gamemaster.
    pub decision_api_key: Option<String>,
}

/// Everything the server needs to take and judge proof. Cheap to clone.
#[derive(Clone)]
pub struct Proof {
    pub flow: Flow,
    pub config: Config,
    pub worker: Worker,
    askers: Vec<(&'static str, Arc<dyn Asker>)>,
}

impl fmt::Debug for Proof {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The configuration holds the API key.
        f.write_str("Proof")
    }
}

impl Proof {
    pub fn new(flow: Flow, config: Config, worker: Worker) -> Self {
        Self { flow, config, worker, askers: Vec::new() }
    }

    /// Take proof for what `asker` wants. Its [`Subject`](crate::model::Subject)s
    /// say `name`.
    pub fn asked_by(mut self, name: &'static str, asker: impl Asker) -> Self {
        self.askers.push((name, Arc::new(asker)));
        self
    }

    pub(crate) fn asker(&self, ask: &Ask) -> Result<&dyn Asker> {
        self.askers
            .iter()
            .find(|(name, _)| *name == ask.subject.asked_by)
            .map(|(_, asker)| &**asker)
            .ok_or_else(|| ServerFnError::new(format!("Nothing here asks for proof as \"{}\"", ask.subject.asked_by)))
    }

    /// Start judging. Call once, before the game's clocks start.
    pub async fn start(&self) -> Result<()> {
        media::sweep_partials(&self.config.uploads_dir);
        submissions::abandon_all(&self.flow.pool).await?;
        tokio::spawn(submissions::clear_old_tokens(self.flow.pool.clone()));
        self.worker.start(self.clone());
        Ok(())
    }
}

/// The request's [`Proof`].
pub fn proof() -> Result<Proof> {
    use_context().ok_or_else(|| ServerFnError::new("Proof missing from context"))
}

/// As `game` resumes at `now`, give each appeal window back the time since it
/// was `paused`: it stopped with the game. A recording still arriving kept
/// arriving, so it gets none. Once that's saved, wake the [`Worker`]: evidence
/// waits while a game is paused.
pub async fn resumed(conn: &mut SqliteConnection, game: i64, paused: i64, now: i64) -> Result<()> {
    sqlx::query(
        "UPDATE submissions SET appeal_until = appeal_until + ?1 - ?2
         WHERE game_id = ?3 AND status = 'rejected' AND appeal_until > ?2",
    )
    .bind(now)
    .bind(paused)
    .bind(game)
    .execute(conn)
    .await?;
    Ok(())
}
