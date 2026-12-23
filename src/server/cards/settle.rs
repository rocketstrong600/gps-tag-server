//! Settling a submission: the one place evidence turns into an approval, a
//! rejection or a trip to the Gamemaster's queue. The Decision worker, the GPS
//! and honor checks, and the Gamemaster's review queue all come through here,
//! so an approval pays out and clears locks exactly as **Mark complete** does.
use super::*;

/// What to do with a submission.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Settle {
    /// `option` is the verify choice option applied, if the step asks one.
    Approve { option: Option<String> },
    /// `reason` is the short line the team sees.
    Reject {
        option: Option<String>,
        reason: String,
    },
    /// Hand it to the Gamemaster. `note` says why, for the queue.
    Review { note: Option<String> },
}

/// A settled submission, for publishing after the commit.
#[derive(Debug)]
pub(crate) struct Settled {
    pub game: i64,
    pub team: i64,
    /// `changes.queue` says whether the Gamemasters' review queue changed.
    pub changes: Changes,
}

/// Settle submission `id` inside the caller's transaction. `by` names the
/// decider (`ai`, `gps`, `honor` or `gm`); a review has none.
///
/// Returns `None`, changing nothing, when the submission is no longer open:
/// the card left the hand, or someone else settled it first. Approvals and
/// rejections need the game running, as every other card change does.
pub(crate) async fn settle_tx(
    tx: &mut Tx<'_>,
    rng: &mut StdRng,
    id: i64,
    by: &'static str,
    settle: Settle,
    now: i64,
) -> Result<Option<Settled>> {
    let row: Option<(i64, i64, i64, String, String)> = sqlx::query_as(
        "SELECT game_id, team_id, instance_id, checkpoint_id, status FROM submissions WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some((game, team, instance, checkpoint, status)) = row else {
        return Ok(None);
    };
    let reviewing = match status.as_str() {
        "pending" => false,
        "needs_review" | "appealed" => true,
        _ => return Ok(None),
    };
    let mut changes = Changes {
        changed: true,
        ..Changes::default()
    };
    let queue = match settle {
        Settle::Review { note } => {
            // Like a verdict, a referral waits for the game to run again.
            require_running(tx, game).await?;
            sqlx::query(
                "UPDATE submissions SET status = 'needs_review', next_attempt_at = NULL,
                 last_error = COALESCE(?, last_error) WHERE id = ?",
            )
            .bind(note)
            .bind(id)
            .execute(&mut **tx)
            .await?;
            !reviewing
        }
        Settle::Reject { option, reason } => {
            require_running(tx, game).await?;
            sqlx::query(
                "UPDATE submissions SET status = 'rejected', decided_by = ?, decided_at = ?,
                 option_id = ?, reason = ?, next_attempt_at = NULL WHERE id = ?",
            )
            .bind(by)
            .bind(now)
            .bind(option)
            .bind(reason)
            .bind(id)
            .execute(&mut **tx)
            .await?;
            // Proof sent in time and turned down automatically can still be
            // appealed, so its deadline waits a little for that.
            let appealable = matches!(by, "ai" | "gps")
                && Held::load(tx, game, team, instance)
                    .await?
                    .card
                    .verify_step(&checkpoint)
                    .is_some_and(|v| v.allow_appeal);
            if appealable {
                let sent: i64 = sqlx::query_scalar("SELECT created_at FROM submissions WHERE id = ?")
                    .bind(id)
                    .fetch_one(&mut **tx)
                    .await?;
                super::prompt::hold(tx, instance, sent, now + super::prompt::APPEAL_SECS).await?;
            }
            // A deadline that waited for this verdict may run out now.
            changes.effects = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM timed_effects WHERE card_instance_id = ?
                 AND status = 'active' AND effect_type IN (?, ?))",
            )
            .bind(instance)
            .bind(super::effect::DEADLINE)
            .bind(super::effect::ASSIGNED)
            .fetch_one(&mut **tx)
            .await?;
            reviewing
        }
        Settle::Approve { option } => {
            let session = require_running(tx, game).await?;
            // Mark it approved first: completing a single-step card closes it,
            // and closing cancels whatever is still open.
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
            let (settings, _, _) = games::settings::load(tx, &session).await?;
            let role = if session.hunted_team_id == Some(team) {
                TeamRole::Hunted
            } else {
                TeamRole::Hunter
            };
            let mut turn = Turn::new(tx, rng, game, team, now);
            let held = turn.held(instance).await?;
            if held.card.proof_to_play() {
                // A standing card's proof is a play: it stays in the hand, and
                // the attempt shows how the play went.
                let sent: i64 = sqlx::query_scalar("SELECT created_at FROM submissions WHERE id = ?")
                    .bind(id)
                    .fetch_one(&mut **turn.tx)
                    .await?;
                let note = turn.play_proved(&held, sent).await?;
                changes = turn.changes;
                changes.changed = true;
                sqlx::query("UPDATE submissions SET reason = ? WHERE id = ?")
                    .bind(note)
                    .bind(id)
                    .execute(&mut **tx)
                    .await?;
                bump(tx, game).await?;
                changes.queue |= reviewing;
                return Ok(Some(Settled {
                    game,
                    team,
                    changes,
                }));
            }
            let single = held.card.checkpoints.is_empty();
            let (step, step_option, completion_option) = if single {
                (None, None, option.as_deref())
            } else {
                (Some(checkpoint.as_str()), option.as_deref(), None)
            };
            let approver = Approver {
                by,
                submission: Some(id),
            };
            turn.approve(
                instance,
                step,
                step_option,
                completion_option,
                approver,
                &settings.shop,
                role,
            )
            .await?;
            changes = turn.changes;
            changes.changed = true;
            reviewing
        }
    };
    bump(tx, game).await?;
    changes.queue |= queue;
    Ok(Some(Settled {
        game,
        team,
        changes,
    }))
}

async fn require_running(tx: &mut Tx<'_>, game: i64) -> Result<crate::models::GameSession> {
    match games::game_on(&mut **tx, game).await? {
        Some(session) if session.is_active && session.status == GameStatus::Running => Ok(session),
        _ => Err(ServerFnError::new(NOT_RUNNING)),
    }
}

/// The error a decision gets while its game is paused or inactive. The worker
/// waits for the game to run again instead of sending the evidence to review.
pub(crate) const NOT_RUNNING: &str = "Evidence is only decided while the game is running";
