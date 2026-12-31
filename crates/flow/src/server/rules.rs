//! What a game's rules decide.
use async_trait::async_trait;
use serde_json::{Map, Value};
use sqlx::{Sqlite, SqliteConnection, SqlitePool, Transaction};

use super::{
    log::Log,
    timers::{self, NewTimer},
    view::Viewer,
    Flow, Result,
};
use crate::model::{Game, Scoreboard, TimerStatus};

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

    /// What only the Gamemaster may see of `game`, sent as
    /// [`AdminGameState::Authorized`](crate::model::AdminGameState)'s `private`.
    async fn private(&self, _conn: &mut SqliteConnection, _game: &Game) -> Result<Map<String, Value>> {
        Ok(Map::new())
    }

    /// What isn't ready for `game` to start, beside its teams and players, each
    /// a sentence for the Gamemaster. None of it stops the start.
    async fn not_ready(&self, _conn: &mut SqliteConnection, _game: i64) -> Result<Vec<String>> {
        Ok(Vec::new())
    }

    /// The Gamemaster made `game` the active one, or none. They may have
    /// picked the same one again: `switched` is false.
    async fn activated(&self, _tx: &mut Tx, _game: Option<i64>, _switched: bool) -> Result<After> {
        Ok(nothing())
    }

    /// `game` starts: set play up. Everyone is on a team, and cash comes next.
    async fn started(&self, _tx: &mut Tx, _game: &Game) -> Result<After> {
        Ok(nothing())
    }

    /// `game` paused at `now`. Its timers stop next.
    async fn paused(&self, _tx: &mut Tx, _game: i64, _now: i64) -> Result<After> {
        Ok(nothing())
    }

    /// `game` carries on at `now`. Its timers start again next.
    async fn resumed(&self, _tx: &mut Tx, _game: i64, _now: i64) -> Result<After> {
        Ok(nothing())
    }

    /// `game` ended at `now`. What's left of its timers is called off next.
    async fn completed(&self, _tx: &mut Tx, _game: i64, _now: i64) -> Result<After> {
        Ok(nothing())
    }

    /// `game` is gone from the database. Clear what it kept elsewhere.
    async fn deleted(&self, _game: i64) {}

    /// The points play itself has given `team` by `now`, beside what's in the
    /// ledger. By default every point is a ledger entry.
    async fn earned(&self, _conn: &mut SqliteConnection, _game: i64, _team: i64, _now: i64) -> Result<i64> {
        Ok(0)
    }

    /// Add what play has given each team to `board`, which has what's in the
    /// ledger, and whatever else the game's scoreboard shows.
    async fn scores(&self, conn: &mut SqliteConnection, _game: &Game, board: &mut Scoreboard) -> Result<()> {
        for team in &mut board.teams {
            team.points += self.earned(conn, board.game_id, team.team_id, board.server_now).await?;
        }
        Ok(())
    }

    /// Add what else happened to `log`, which has what's in the ledger and the
    /// timers, and take out or reword what isn't for `viewer` to know.
    async fn log(&self, _conn: &mut SqliteConnection, _game: &Game, _viewer: Viewer, _log: &mut Log) -> Result<()> {
        Ok(())
    }

    /// How to say `points` of them, which is never negative.
    fn points(&self, points: i64) -> String {
        match points {
            1 => "1 point".into(),
            _ => format!("{points} points"),
        }
    }

    /// What to add to a penalty's reason when a team had fewer points than it
    /// `asked` for, so only `applied` were taken. Both are negative or zero.
    fn capped(&self, asked: i64, applied: i64) -> String {
        match applied {
            0 => format!("{asked} waived: the team had no points to lose"),
            _ => format!("{asked} capped to {applied}: the team's whole score"),
        }
    }

    /// End the timers in `game` that ran out by `now`. A game that does
    /// something when one does calls [`timers::expire_due`] and goes through
    /// what it returns.
    async fn expire(&self, tx: &mut Tx, game: i64, now: i64) -> Result<After> {
        let ended = timers::expire_due(tx, game, now).await?;
        Ok(match ended.is_empty() {
            true => nothing(),
            false => Box::new(move |flow| flow.timers_changed(game)),
        })
    }

    /// Games with a timer that ran out by `now`. Only a game that can hold a
    /// timer past its time needs its own answer here and to `next_due`.
    async fn games_due(&self, pool: &SqlitePool, now: i64) -> Result<Vec<i64>> {
        timers::games_due(pool, now).await
    }

    /// When the next timer runs out, if any does.
    async fn next_due(&self, pool: &SqlitePool) -> Result<Option<i64>> {
        timers::next_due(pool).await
    }

    /// The Gamemaster is starting `timer` by hand. Refuse one that only the
    /// rules may start, or that's missing something.
    fn check_timer(&self, _timer: &NewTimer<'_>) -> Result<()> {
        Ok(())
    }

    /// The Gamemaster ends `timer` in `game` by hand, as `status`. `None` if
    /// it isn't going any more.
    async fn end_timer(&self, tx: &mut Tx, game: i64, timer: i64, status: TimerStatus, now: i64) -> Result<Option<After>> {
        let ended = timers::end(tx, game, timer, status, now).await?;
        Ok(ended.then(|| -> After { Box::new(move |flow| flow.timers_changed(game)) }))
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
