//! Settling a submission: the one place evidence turns into an approval, a
//! rejection or a trip to the Gamemaster's queue. The Decision worker, the GPS
//! and honor checks, and the Gamemaster's review queue all come through here,
//! and whoever asked for the proof hears of it here.
use flow::{
    model::GameStatus,
    server::{
        games::game_on,
        rules::{After, Tx},
        Result,
    },
};
use leptos::prelude::ServerFnError;
use sqlx::SqliteConnection;

use super::{Ask, Decision, Outcome, Proof, Verdict};
use crate::{events::ProofEvent, model::Subject};

/// How long the team has to appeal proof that was turned down automatically.
pub const APPEAL_SECS: i64 = 2 * 60;

/// What to do with a submission.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Settle {
    /// `option` is the choice option applied, if the spec asks one.
    Approve { option: Option<String> },
    /// `reason` is the short line the team sees.
    Reject {
        option: Option<String>,
        reason: String,
    },
    /// Hand it to the Gamemaster. `note` says why, for the queue.
    Review { note: Option<String> },
}

/// A settled submission. Pass it to [`Proof::publish`] once it's saved.
#[must_use]
pub struct Settled {
    pub game: i64,
    /// The Gamemasters' review queue gained or lost it.
    pub queue: bool,
    pub after: After,
}

impl Proof {
    /// Tell pages, and whoever asked for it, about a submission that's settled.
    pub fn publish(&self, settled: Settled) {
        (settled.after)(&self.flow);
        if settled.queue {
            self.queue_changed(settled.game);
        }
    }

    pub(crate) fn queue_changed(&self, game: i64) {
        self.flow.events.emit_admins(ProofEvent::ReviewQueueChanged { game_id: game });
    }
}

/// Settle submission `id` inside the caller's transaction. `by` names the
/// decider (`ai`, `gps`, `honor` or `gm`); a review has none.
///
/// Returns `None`, changing nothing, when the submission is no longer open:
/// whoever asked stopped wanting it, or someone else settled it first. It
/// needs the game running, as every change to play does.
pub async fn settle_tx(
    proof: &Proof,
    tx: &mut Tx,
    id: i64,
    by: &'static str,
    settle: Settle,
    now: i64,
) -> Result<Option<Settled>> {
    let row: Option<(i64, i64, String, i64, String, String, i64)> = sqlx::query_as(
        "SELECT game_id, team_id, asked_by, subject_id, step_id, status, created_at FROM submissions WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some((game, team, asked_by, subject, step, status, sent_at)) = row else {
        return Ok(None);
    };
    let ask = Ask { game, team, subject: Subject { asked_by, id: subject, step } };
    let reviewing = match status.as_str() {
        "pending" => false,
        "needs_review" | "appealed" => true,
        _ => return Ok(None),
    };
    require_running(tx, game).await?;
    let asker = proof.asker(&ask)?;
    let verdict = match settle {
        Settle::Review { note } => {
            sqlx::query(
                "UPDATE submissions SET status = 'needs_review', next_attempt_at = NULL,
                 last_error = COALESCE(?, last_error) WHERE id = ?",
            )
            .bind(note)
            .bind(id)
            .execute(&mut **tx)
            .await?;
            let after = asker.waiting(tx, &ask).await?;
            return Ok(Some(Settled { game, queue: !reviewing, after }));
        }
        Settle::Reject { option, reason } => {
            // Proof turned down automatically can still be appealed. A
            // Gamemaster's word is final.
            let appealable =
                matches!(by, "ai" | "gps") && asker.asked(tx, &ask, sent_at).await?.allow_appeal;
            sqlx::query(
                "UPDATE submissions SET status = 'rejected', decided_by = ?, decided_at = ?,
                 option_id = ?, reason = ?, next_attempt_at = NULL, appeal_until = ? WHERE id = ?",
            )
            .bind(by)
            .bind(now)
            .bind(option)
            .bind(reason)
            .bind(appealable.then_some(now + APPEAL_SECS))
            .bind(id)
            .execute(&mut **tx)
            .await?;
            Verdict::Rejected
        }
        Settle::Approve { option } => {
            // Mark it approved first: whoever asked may call off whatever
            // is still open once it has what it wanted.
            sqlx::query(
                "UPDATE submissions SET status = 'approved', decided_by = ?, decided_at = ?,
                 option_id = ?, reason = NULL, next_attempt_at = NULL WHERE id = ?",
            )
            .bind(by)
            .bind(now)
            .bind(&option)
            .bind(id)
            .execute(&mut **tx)
            .await?;
            Verdict::Approved { option }
        }
    };
    let approved = verdict != Verdict::Rejected;
    let Outcome { note, after } =
        asker.decided(tx, &ask, Decision { submission: id, verdict, by, sent_at, now }).await?;
    if let Some(note) = note.filter(|_| approved) {
        sqlx::query("UPDATE submissions SET reason = ? WHERE id = ?")
            .bind(note)
            .bind(id)
            .execute(&mut **tx)
            .await?;
    }
    Ok(Some(Settled { game, queue: reviewing, after }))
}

async fn require_running(conn: &mut SqliteConnection, game: i64) -> Result<()> {
    match game_on(conn, game).await? {
        Some(game) if game.is_active && game.status == GameStatus::Running => Ok(()),
        _ => Err(ServerFnError::new(NOT_RUNNING)),
    }
}

/// The error a decision gets while its game is paused or inactive. The worker
/// waits for the game to run again instead of sending the evidence to review.
pub const NOT_RUNNING: &str = "Evidence is only decided while the game is running";
