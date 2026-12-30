//! What pages and the server say to each other about proof.
use flow::gps::Position;
use serde::{Deserialize, Serialize};

use crate::{capture::CaptureProfile, decision::CheckOutcome, spec::CaptureMode};

/// What proof is for: something a part of the game knows by number, and which
/// step of it. Only the part that asked knows what either means.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Subject {
    /// The name the part that asks goes by.
    pub asked_by: String,
    pub id: i64,
    pub step: String,
}

/// What the phone needs to record and send one piece of evidence. The profile
/// stands in for the spec, which players never receive.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CaptureTicket {
    pub token: String,
    pub profile: CaptureProfile,
    pub expires_at: i64,
}

/// One attempt waiting for the Gamemaster.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReviewItem {
    pub id: i64,
    pub subject: Subject,
    pub team_id: i64,
    pub team_name: String,
    /// Who sent it, unless they've since been removed.
    pub player_name: Option<String>,
    pub sent_at: i64,
    /// Why it's here.
    pub why: String,
    /// The automatic rejection the team appealed.
    pub appealed: Option<String>,
    pub capture: CaptureMode,
    /// A recording, served from `/api/media/{id}`.
    pub mime_type: Option<String>,
    /// The question asked about a recording, and the team's answer.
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
    /// The point they had to be near, unless it's one that moves.
    pub target: Option<Position>,
    /// How close they had to be.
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
    /// `option` is the choice option the team completed.
    Approve { option: Option<String> },
    /// `reason` is shown to the team.
    Reject { reason: String },
}
