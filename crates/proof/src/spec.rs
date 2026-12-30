//! What a team is asked to send, and how it's judged. Whoever wants the proof
//! writes one with its words already filled in.
use flow::gps::Position;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CaptureMode {
    #[default]
    Photo,
    Video,
    Audio,
    Gps,
    Text,
    None,
}

impl CaptureMode {
    /// What a team sends, in a word.
    pub fn word(self) -> &'static str {
        match self {
            Self::Photo => "Photo",
            Self::Video => "Clip",
            Self::Audio => "Voice",
            Self::Text => "Answer",
            Self::Gps => "Location",
            Self::None => "Confirm",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CameraFacing {
    #[default]
    Any,
    Environment,
    User,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ReviewerMode {
    #[default]
    AiWithGmFallback,
    GmOnly,
    AutoGps,
    Honor,
}

/// One yes/no question the Decision Model answers about the evidence (a Decisions
/// API `noul` question). Questions are answered independently and never see the
/// task or each other, so each must be complete on its own. See [`crate::decision`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Check {
    /// Short stable key (`[a-z0-9_-]`, e.g. `"public-statue"`); also the API question key.
    pub id: String,
    /// The full yes/no question.
    pub question: String,
    /// What counts as yes (API `true_description`); set together with `no_means`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub yes_means: Option<String>,
    /// What counts as no (API `false_description`); set together with `yes_means`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_means: Option<String>,
    /// When `true` (default), this check must pass regardless of `min_checks_pass`.
    #[serde(default = "default_true")]
    pub required: bool,
    /// How sure of yes the model must be to pass (`0.5 < x <= 1.0`); inherits the spec's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pass_confidence: Option<f32>,
    /// How sure of no the model must be to fail (`0.5 < x <= 1.0`); inherits the spec's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fail_confidence: Option<f32>,
}

fn default_true() -> bool {
    true
}

/// A question with several answers, only one of which can be right. It counts
/// once the checks have approved the evidence.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub prompt: String,
    pub options: Vec<ChoiceOption>,
    /// Probability the chosen option must reach to apply automatically (`0 < x <= 1.0`).
    pub min_confidence: Option<f32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChoiceOption {
    /// Short stable key; also the API option key.
    pub id: String,
    /// What the Gamemaster and the team read.
    pub label: String,
    /// When to choose it, for the Decision Model.
    pub criteria: String,
    /// Choosing it turns the evidence down.
    pub reject: bool,
}

/// Where the team has to be, and how close to it.
#[derive(Clone, Debug, PartialEq)]
pub struct Near {
    pub place: Place,
    pub radius_m: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Place {
    At(Position),
    /// Somewhere that should have been written down and wasn't, so only the
    /// Gamemaster can say.
    Unrecorded,
    /// Something that moves, by the name people know it by. Whoever wants the
    /// proof says where it is when the time comes.
    Moving(String),
}

/// What a team is asked to send, and how it's judged.
#[derive(Clone, Debug, PartialEq)]
pub struct Spec {
    /// What people call the thing that asks for it: "card", "catch".
    pub noun: String,
    pub capture: CaptureMode,
    pub camera_facing: CameraFacing,
    /// Whether a video records sound.
    pub audio: bool,
    pub min_secs: Option<u16>,
    pub max_secs: Option<u16>,
    /// Asks the team to type what their recording shows, sent with it. The
    /// model gets it marked as the team's claim.
    pub label_prompt: Option<String>,
    pub require_gps: bool,
    pub near: Option<Near>,
    pub reviewer: ReviewerMode,
    /// The task as the team was given it, so a check can ask about "the task".
    pub task: String,
    /// Trusted text sent with the evidence to every question, such as the city.
    pub context: Option<String>,
    /// Adds the built-in live-capture check for photos and videos.
    pub anti_spoof: bool,
    pub pass_confidence: Option<f32>,
    pub fail_confidence: Option<f32>,
    /// How many of the checks must pass (default: all of them).
    pub min_checks_pass: Option<u16>,
    pub checks: Vec<Check>,
    pub choice: Option<Choice>,
    pub allow_appeal: bool,
    /// What the Gamemaster should look for.
    pub gm_notes: Option<String>,
}

impl Default for Spec {
    /// A live photo for the Decision Model, with appeals.
    fn default() -> Self {
        Self {
            noun: "task".into(),
            capture: CaptureMode::default(),
            camera_facing: CameraFacing::default(),
            audio: false,
            min_secs: None,
            max_secs: None,
            label_prompt: None,
            require_gps: false,
            near: None,
            reviewer: ReviewerMode::default(),
            task: String::new(),
            context: None,
            anti_spoof: true,
            pass_confidence: None,
            fail_confidence: None,
            min_checks_pass: None,
            checks: Vec::new(),
            choice: None,
            allow_appeal: true,
            gm_notes: None,
        }
    }
}
