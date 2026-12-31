//! Whoever wants proof.
use async_trait::async_trait;
use flow::{
    gps::Position,
    server::{
        rules::{nothing, After, Tx},
        Flow, Result,
    },
};
use sqlx::SqliteConnection;

use crate::{model::Subject, Spec};

/// Something a team is asked to prove.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ask {
    pub game: i64,
    pub team: i64,
    pub subject: Subject,
}

/// What a team is about to do about an [`Ask`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum To {
    /// Send proof at this time: open the camera, begin an upload or answer.
    Send(i64),
    /// Finish an upload it was allowed to begin.
    Land,
    /// Appeal an automatic rejection.
    Appeal { submission: i64, now: i64 },
}

/// What was decided about an attempt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decision {
    pub submission: i64,
    pub verdict: Verdict,
    /// `ai`, `gps`, `honor` or `gm`.
    pub by: &'static str,
    /// When the team sent it.
    pub sent_at: i64,
    pub now: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// `option` is the [`Choice`](crate::spec::Choice) option it was, if the
    /// spec asks for one.
    Approved { option: Option<String> },
    Rejected,
}

/// What came of a decision.
pub struct Outcome {
    /// A line about it for the team, kept with an approved attempt.
    pub note: Option<String>,
    pub after: After,
}

/// A part of the game that asks teams for proof, such as its cards. Proof asks
/// it what it wants, and tells it what was decided.
///
/// Those given a transaction run inside the change they're about: an error
/// undoes the whole change.
#[async_trait]
pub trait Asker: Send + Sync + 'static {
    /// What `ask` wants, if its team may do `to` about it now. If not, the
    /// error is what the player reads. Proof has checked who's asking, that the
    /// game is running and that no other attempt is waiting.
    async fn open(&self, conn: &mut SqliteConnection, ask: &Ask, to: To) -> Result<Spec>;

    /// What `ask` wanted of proof sent at `sent_at`, to judge it by.
    async fn asked(&self, conn: &mut SqliteConnection, ask: &Ask, sent_at: i64) -> Result<Spec>;

    /// Proof for `ask` waits for a decision: it was just sent, appealed or
    /// passed to the Gamemaster.
    async fn waiting(&self, _tx: &mut Tx, _ask: &Ask) -> Result<After> {
        Ok(nothing())
    }

    /// Proof for `ask` was decided. If this can't be done, the attempt goes to
    /// the Gamemaster instead, with the error as the reason.
    async fn decided(&self, tx: &mut Tx, ask: &Ask, decision: Decision) -> Result<Outcome>;

    /// Where a [`Place::Moving`](crate::spec::Place) called `name` is, and when
    /// it was there.
    async fn locate(&self, _flow: &Flow, _name: &str) -> Option<(Position, i64)> {
        None
    }

    /// Whether the game has shown `submission`'s recording to `team`, which
    /// didn't send it.
    async fn shown_to(&self, _conn: &mut SqliteConnection, _submission: i64, _team: i64) -> Result<bool> {
        Ok(false)
    }
}
