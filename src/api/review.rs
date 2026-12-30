//! The Gamemaster's review queue: evidence the Decision Model was unsure of or
//! couldn't check, cards only the Gamemaster reviews, and appeals.
use card_studio::{card_table::CardFace, schema::CaptureMode};
use proof::decision::CheckOutcome;
use flow::gps::Position;
use leptos::prelude::*;
use serde::{Deserialize, Serialize};

#[cfg(feature = "ssr")]
use crate::{
    api::{app_state, auth::require_admin},
    server::{review, unix_now},
};

/// One attempt waiting for the Gamemaster, oldest first.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReviewItem {
    pub id: i64,
    pub team_id: i64,
    pub team_name: String,
    /// Who held The Box at the time, even if it has since changed hands.
    pub hunted_team_id: Option<i64>,
    /// Who sent it, unless they've since been removed.
    pub player_name: Option<String>,
    /// The card as the team holds it.
    pub face: CardFace,
    pub card_title: String,
    /// The checkpoint's label, on a card with several.
    pub step: Option<String>,
    pub sent_at: i64,
    /// Why it's here.
    pub why: String,
    /// The automatic rejection the team appealed.
    pub appealed: Option<String>,
    pub capture: CaptureMode,
    /// A recording, served from `/api/media/{id}`.
    pub mime_type: Option<String>,
    /// The card's question and the team's answer, for a labelled recording.
    pub label: Option<(String, String)>,
    pub text: Option<String>,
    pub gps: Option<ReviewFix>,
    /// Every question the Decision Model was asked, answered or not.
    pub checks: Vec<ReviewCheck>,
    pub choice: Option<ReviewChoice>,
    pub gm_notes: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReviewFix {
    pub at: Position,
    /// The point the card asks for, unless that's wherever The Box was.
    pub target: Option<Position>,
    /// How close the card asks them to be.
    pub radius_m: Option<f64>,
}

/// One yes/no question and the model's answer against its limits.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReviewCheck {
    pub question: String,
    pub required: bool,
    /// The probability of yes, or `None` when there's no answer.
    pub p_yes: Option<f32>,
    pub pass_confidence: f32,
    pub fail_confidence: f32,
    pub outcome: Option<CheckOutcome>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReviewChoice {
    pub prompt: String,
    pub options: Vec<ReviewOption>,
    /// The option the model picked, and how sure it was.
    pub chosen: Option<(String, f32)>,
    pub min_confidence: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReviewOption {
    pub id: String,
    pub label: String,
    pub reject: bool,
    pub probability: Option<f32>,
}

/// The Gamemaster's decision on an attempt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum GmRuling {
    /// `option` is the step's choice option the team completed.
    Approve { option: Option<String> },
    /// `reason` is shown to the team.
    Reject { reason: String },
}

#[server]
pub async fn admin_review_queue(game_id: i64) -> Result<Vec<ReviewItem>, ServerFnError> {
    require_admin().await?;
    review::queue(&app_state()?.flow.pool, game_id).await
}

#[server(input = leptos::server_fn::codec::Json)]
pub async fn admin_review_submission(
    game_id: i64,
    submission_id: i64,
    ruling: GmRuling,
) -> Result<(), ServerFnError> {
    require_admin().await?;
    let state = app_state()?;
    let settled = review::settle(&state.flow.pool, game_id, submission_id, ruling, unix_now()).await?;
    crate::server::cards::publish(&state, settled.game, settled.team, &settled.changes);
    Ok(())
}
