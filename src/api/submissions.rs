//! Sending a checkpoint's evidence. Recordings go through the camera: open it
//! here for a capture token, then upload to `POST /api/upload`. Typed answers,
//! locations and honor-system checkpoints are sent with [`submit_answer`].
use card_studio::card_table::{InstanceId, TableState};
use proof::capture::{CaptureProfile, GpsFix};
use leptos::prelude::*;
use serde::{Deserialize, Serialize};

#[cfg(feature = "ssr")]
use crate::{
    api::{
        app_state,
        auth::seat,
        hand::read_table,
    },
    server::{
        submissions::{self, Answer, Step},
        unix_now,
    },
};

/// What the phone needs to record and send one checkpoint's evidence. The
/// profile stands in for the card's verify spec, which players never receive.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CaptureTicket {
    pub token: String,
    pub profile: CaptureProfile,
    pub expires_at: i64,
}

/// Open the camera for a checkpoint. `checkpoint_id` is `"default"` for a card
/// with a single verify step.
#[server]
pub async fn open_capture(
    instance_id: InstanceId,
    checkpoint_id: String,
) -> Result<CaptureTicket, ServerFnError> {
    let seat = seat().await?;
    let pool = app_state()?.flow.pool;
    let step = Step {
        game: seat.game,
        team: seat.team,
        instance: instance_id,
        checkpoint: &checkpoint_id,
    };
    submissions::issue_token(&pool, &seat.token, step, unix_now()).await
}

/// Send an automatic rejection to the Gamemaster, when the card allows it.
#[server]
pub async fn appeal_submission(submission_id: i64) -> Result<TableState, ServerFnError> {
    let seat = seat().await?;
    let state = app_state()?;
    let appealed = submissions::record_appeal(
        &state.flow.pool,
        &seat.token,
        seat.game,
        seat.team,
        submission_id,
        unix_now(),
    )
    .await?;
    submissions::announce(&state, appealed);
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
    let state = app_state()?;
    let answer = Answer { text, gps };
    let step = Step {
        game: seat.game,
        team: seat.team,
        instance: instance_id,
        checkpoint: &checkpoint_id,
    };
    let recorded =
        submissions::record_answer(&state.flow.pool, &seat.token, step, answer, unix_now()).await?;
    submissions::announce(&state, recorded);
    read_table(seat.game, seat.team)
        .await?
        .ok_or_else(|| ServerFnError::new("Game not found"))
}
