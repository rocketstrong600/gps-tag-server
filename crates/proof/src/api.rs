//! What pages ask the server for. Sending a typed answer and appealing are in
//! [`crate::server::submissions`]: a game wraps those in functions of its own,
//! so the reply can carry what its page shows next.
use leptos::prelude::*;

use crate::model::{CaptureTicket, GmRuling, Subject};

#[cfg(feature = "ssr")]
use crate::server::{proof, review, submissions, Ask};
#[cfg(feature = "ssr")]
use flow::{
    api::auth::{require_admin, seat},
    server::unix_now,
};

/// Open the camera: a token for one recording, sent to `POST /api/upload`,
/// and the settings to record it with.
#[server(input = leptos::server_fn::codec::Json)]
pub async fn open_capture(subject: Subject) -> Result<CaptureTicket, ServerFnError> {
    let seat = seat().await?;
    let ask = Ask { game: seat.game, team: seat.team, subject };
    submissions::issue_token(&proof()?, &seat.token, &ask, unix_now()).await
}

#[server(input = leptos::server_fn::codec::Json)]
pub async fn admin_review_submission(
    game_id: i64,
    submission_id: i64,
    ruling: GmRuling,
) -> Result<(), ServerFnError> {
    require_admin().await?;
    let proof = proof()?;
    let settled = review::settle(&proof, game_id, submission_id, ruling, unix_now()).await?;
    proof.publish(settled);
    Ok(())
}
