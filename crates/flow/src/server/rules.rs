//! What a game's rules decide.
use async_trait::async_trait;
use serde_json::{Map, Value};
use sqlx::{Sqlite, SqliteConnection, Transaction};

use super::{Flow, Result};
use crate::model::Game;

pub type Tx = Transaction<'static, Sqlite>;

/// What the rules do once a change is saved, such as telling pages or
/// machines about it.
pub type After = Box<dyn FnOnce(&Flow) + Send>;

/// Nothing more to do.
pub fn nothing() -> After {
    Box::new(|_| {})
}

/// The game being played. Flow asks it these as the game goes along. Each has
/// a plain answer already, so a game only writes the ones it has a rule for.
///
/// Those given a transaction run inside the change they're about: an error
/// undoes the whole change, and its text is what the person sees.
#[async_trait]
pub trait Rules: Send + Sync + 'static {
    /// What everyone may see of `game` beyond what Flow keeps, sent as
    /// [`Game::extra`].
    async fn extra(&self, _conn: &mut SqliteConnection, _game: &Game) -> Result<Map<String, Value>> {
        Ok(Map::new())
    }

    /// Players moved between teams, or left. Refuse if the game can't go on
    /// with the teams as they are now.
    async fn check_teams(&self, _tx: &mut Tx, _game: i64) -> Result<()> {
        Ok(())
    }

    /// A team joined a game already under way.
    async fn team_added(&self, _tx: &mut Tx, _game: &Game, _team: i64) -> Result<()> {
        Ok(())
    }

    /// Get `player`'s new confirmation code to their phone, in place of any
    /// sent before. By default nothing is sent, and the Gamemaster confirms
    /// each player by hand.
    async fn send_code(&self, _tx: &mut Tx, _player: i64) -> Result<After> {
        Ok(nothing())
    }

    /// `player` needs no code any more: they're confirmed, or gone.
    async fn drop_code(&self, _tx: &mut Tx, _player: i64) -> Result<After> {
        Ok(nothing())
    }
}
