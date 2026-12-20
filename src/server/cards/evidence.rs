//! Whether a checkpoint can take evidence right now. The upload pipeline asks
//! when it issues a capture token and again when it records the submission.
use super::*;
use card_studio::{
    card_table::{CardStatus, CheckpointState},
    schema::VerifySpec,
};

/// The verify spec for an open checkpoint of a challenge the team holds, or of
/// a card played on the team that's waiting for proof, or why it can't take
/// evidence: the card is gone, the step is approved or waiting on an earlier
/// one, or an attempt is already in flight.
pub(crate) async fn open_checkpoint(
    conn: &mut sqlx::SqliteConnection,
    game: i64,
    team: i64,
    instance: i64,
    checkpoint: &str,
) -> Result<VerifySpec> {
    let held = Held::load(&mut *conn, game, team, instance).await?;
    held.provable(&mut *conn).await?;
    let verify = held
        .card
        .verify_step(checkpoint)
        .cloned()
        .ok_or_else(|| ServerFnError::new("This card has no such checkpoint"))?;
    // A single-step card closes when it is approved, so only cards with
    // checkpoints have approvals to check.
    if !held.card.checkpoints.is_empty() {
        let approved: Vec<String> = sqlx::query_scalar(
            "SELECT checkpoint_id FROM checkpoint_approvals WHERE instance_id = ?",
        )
        .bind(instance)
        .fetch_all(&mut *conn)
        .await?;
        let status = CardStatus::for_card(&held.card, None, |key| {
            approved.iter().any(|done| done == key)
        });
        match status.checkpoint(checkpoint) {
            CheckpointState::Open => {}
            CheckpointState::Approved => {
                return Err(ServerFnError::new("This checkpoint is already approved"))
            }
            CheckpointState::Locked => {
                return Err(ServerFnError::new("Finish the earlier checkpoint first"))
            }
        }
    }
    let in_flight: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM submissions WHERE instance_id = ? AND checkpoint_id = ?
         AND status IN ('pending', 'needs_review', 'appealed'))",
    )
    .bind(instance)
    .bind(checkpoint)
    .fetch_one(&mut *conn)
    .await?;
    if in_flight {
        return Err(ServerFnError::new(
            "This checkpoint is already waiting for a decision",
        ));
    }
    Ok(verify)
}
