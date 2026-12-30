//! Sending a checkpoint's evidence. Recordings go through the camera: open it
//! with [`proof::api::open_capture`], then upload to `POST /api/upload`. Typed
//! answers, locations and honor-system checkpoints are sent with
//! [`submit_answer`].
use card_studio::card_table::{InstanceId, TableState};
use leptos::prelude::*;
use proof::{capture::GpsFix, model::Subject};

#[cfg(feature = "ssr")]
use crate::{
    api::{auth::seat, hand::read_table},
    server::unix_now,
};
#[cfg(feature = "ssr")]
use proof::server::{
    proof,
    submissions::{record_answer, record_appeal, Answer},
    Ask,
};

/// The name cards ask for proof by.
pub const CARD: &str = "card";

/// What proof of a card's step is for. `checkpoint` is `"default"` for a card
/// with a single verify step.
pub fn card_step(instance: InstanceId, checkpoint: &str) -> Subject {
    Subject { asked_by: CARD.into(), id: instance, step: checkpoint.into() }
}

/// Send an automatic rejection to the Gamemaster, when the card allows it.
#[server]
pub async fn appeal_submission(submission_id: i64) -> Result<TableState, ServerFnError> {
    let seat = seat().await?;
    let proof = proof()?;
    let appealed =
        record_appeal(&proof, &seat.token, seat.game, seat.team, submission_id, unix_now()).await?;
    proof.announce(appealed);
    read_table(seat.game, seat.team)
        .await?
        .ok_or_else(|| ServerFnError::new("Game not found"))
}

/// Send a checkpoint's typed answer or location, or claim an honor-system
/// checkpoint by sending neither.
#[server(input = leptos::server_fn::codec::Json)]
pub async fn submit_answer(
    instance_id: InstanceId,
    checkpoint_id: String,
    text: Option<String>,
    gps: Option<GpsFix>,
) -> Result<TableState, ServerFnError> {
    let seat = seat().await?;
    let proof = proof()?;
    let answer = Answer { text, gps };
    let ask = Ask { game: seat.game, team: seat.team, subject: card_step(instance_id, &checkpoint_id) };
    let recorded = record_answer(&proof, &seat.token, &ask, answer, unix_now()).await?;
    proof.announce(recorded);
    read_table(seat.game, seat.team)
        .await?
        .ok_or_else(|| ServerFnError::new("Game not found"))
}
