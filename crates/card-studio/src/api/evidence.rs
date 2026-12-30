//! Sending a checkpoint's evidence. Recordings go through the camera: open it
//! with [`proof::api::open_capture`], then upload to `POST /api/upload`. Typed
//! answers, locations and honor-system checkpoints are sent with
//! [`submit_answer`].
use leptos::prelude::*;
use proof::capture::GpsFix;

use crate::card_table::{InstanceId, TableState};

#[cfg(feature = "ssr")]
use crate::{proving::card_step, server::cards};
#[cfg(feature = "ssr")]
use flow::{api::auth::seat, server::unix_now};
#[cfg(feature = "ssr")]
use proof::server::{
    proof,
    submissions::{record_answer, record_appeal, Answer},
    Ask,
};

/// Send an automatic rejection to the Gamemaster, when the card allows it.
#[server]
pub async fn appeal_submission(submission_id: i64) -> Result<TableState, ServerFnError> {
    let seat = seat().await?;
    let proof = proof()?;
    let appealed =
        record_appeal(&proof, &seat.token, seat.game, seat.team, submission_id, unix_now()).await?;
    proof.announce(appealed);
    cards()?.table_after(seat.game, seat.team).await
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
    cards()?.table_after(seat.game, seat.team).await
}
