//! Shared Card Pack TOML/JSON schema, defaults, and validator.
//!
//! Matches `docs/CARD_PACKS.md` and compiles on both SSR and WASM hydrate targets
//! so Card Studio, `CardView`, Game Setup, and the server pack loader share one
//! single source of truth.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::decision::{CHOICE_QUESTION_KEY, LIVE_CAPTURE_CHECK_ID};

pub const PACK_SCHEMA_VERSION: u32 = 1;

/// Top-level `pack.toml` file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PackManifest {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    pub pack: PackMeta,
    #[serde(default)]
    pub fonts: BTreeMap<String, PackFontDef>,
    #[serde(default)]
    pub channels: BTreeMap<String, CurseChannelDef>,
    #[serde(default)]
    pub templates: BTreeMap<String, CardTemplateDef>,
}

fn default_schema_version() -> u32 {
    PACK_SCHEMA_VERSION
}

impl PackManifest {
    /// Merge built-in default channels (`box_movement`, `task_prompt`, `disruption`)
    /// with any overrides or custom channels declared in `pack.toml`.
    pub fn effective_channels(&self) -> BTreeMap<String, CurseChannelDef> {
        let mut out = default_curse_channels();
        for (key, def) in &self.channels {
            out.insert(key.clone(), def.clone());
        }
        out
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackMeta {
    pub id: String,
    pub name: String,
    #[serde(default = "default_pack_version")]
    pub version: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_true")]
    pub enabled_by_default: bool,
}

fn default_pack_version() -> String {
    "1.0.0".to_string()
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackFontDef {
    pub file: String,
    #[serde(default = "default_font_weight_str")]
    pub weight: String,
    #[serde(default = "default_font_style_str")]
    pub style: String,
}

fn default_font_weight_str() -> String {
    "400".to_string()
}

fn default_font_style_str() -> String {
    "normal".to_string()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ChannelScope {
    /// Protect only the Hunted team (default — Hunters can still be stacked/swamped).
    #[default]
    Hunted,
    /// Protect every team in the game.
    All,
    /// Disable channel cap & cooldown.
    None,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CurseChannelDef {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default = "default_channel_color")]
    pub color: String,
    #[serde(default)]
    pub applies_to: ChannelScope,
    #[serde(default = "default_max_active")]
    pub max_active: u8,
    #[serde(default = "default_channel_cooldown")]
    pub cooldown_secs: u32,
}

fn default_channel_color() -> String {
    "#ef4444".to_string()
}

fn default_max_active() -> u8 {
    1
}

fn default_channel_cooldown() -> u32 {
    120
}

/// Built-in default Curse Channels available to every pack unless overridden in `pack.toml`.
pub fn default_curse_channels() -> BTreeMap<String, CurseChannelDef> {
    let mut map = BTreeMap::new();
    map.insert(
        "box_movement".to_string(),
        CurseChannelDef {
            name: "Box Movement".to_string(),
            description: "Restricts how the Hunted team can move or handle The Box.".to_string(),
            icon: Some("box".to_string()),
            color: "#ef4444".to_string(),
            applies_to: ChannelScope::Hunted,
            max_active: 1,
            cooldown_secs: 180,
        },
    );
    map.insert(
        "task_prompt".to_string(),
        CurseChannelDef {
            name: "Photo & Task".to_string(),
            description: "Requires the target to complete a timed photo, video, or location prompt."
                .to_string(),
            icon: Some("camera".to_string()),
            color: "#f59e0b".to_string(),
            applies_to: ChannelScope::Hunted,
            max_active: 1,
            cooldown_secs: 120,
        },
    );
    map.insert(
        "disruption".to_string(),
        CurseChannelDef {
            name: "Disruption".to_string(),
            description: "Interferes with power-ups, cards, or team actions.".to_string(),
            icon: Some("bolt".to_string()),
            color: "#a855f7".to_string(),
            applies_to: ChannelScope::Hunted,
            max_active: 1,
            cooldown_secs: 90,
        },
    );
    map
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CardTemplateDef {
    pub front_image: String,
    pub back_image: String,
    #[serde(default = "default_aspect_ratio")]
    pub aspect_ratio: String,
    #[serde(default)]
    pub regions: BTreeMap<String, TextRegionDef>,
}

fn default_aspect_ratio() -> String {
    "5:7".to_string()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum TextAlign {
    #[default]
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum TextVAlign {
    #[default]
    Top,
    Middle,
    Bottom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum TextTransform {
    #[default]
    None,
    Uppercase,
    Lowercase,
    Capitalize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum TextOverflowMode {
    #[default]
    Shrink,
    Scroll,
    Ellipsis,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TextRegionDef {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    #[serde(default = "default_region_font")]
    pub font: String,
    #[serde(default = "default_size_cqh")]
    pub size_cqh: f32,
    #[serde(default = "default_min_size_cqh")]
    pub min_size_cqh: f32,
    #[serde(default = "default_region_weight")]
    pub weight: u16,
    #[serde(default)]
    pub italic: bool,
    #[serde(default)]
    pub align: TextAlign,
    #[serde(default)]
    pub valign: TextVAlign,
    #[serde(default)]
    pub transform: TextTransform,
    #[serde(default = "default_line_height")]
    pub line_height: f32,
    #[serde(default = "default_letter_spacing")]
    pub letter_spacing: String,
    #[serde(default = "default_text_color")]
    pub color: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shadow: Option<String>,
    #[serde(default)]
    pub overflow: TextOverflowMode,
}

fn default_region_font() -> String {
    "sans".to_string()
}
fn default_size_cqh() -> f32 {
    3.2
}
fn default_min_size_cqh() -> f32 {
    2.0
}
fn default_region_weight() -> u16 {
    400
}
fn default_line_height() -> f32 {
    1.3
}
fn default_letter_spacing() -> String {
    "normal".to_string()
}
fn default_text_color() -> String {
    "#f8fafc".to_string()
}

/// Top-level `cards.toml` (or any `cards/*.toml`) file.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct CardsFile {
    #[serde(default)]
    pub cards: Vec<CardDef>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CardKind {
    Challenge,
    Curse,
    Powerup,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CheckpointMode {
    #[default]
    AnyOrder,
    Sequential,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CardDef {
    pub id: String,
    pub kind: CardKind,
    #[serde(default)]
    pub category: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
    pub template: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub front_image: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub back_image: Option<String>,
    pub title: String,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge: Option<String>,
    /// Template text regions not drawn on this card's face, because the art
    /// already has that text or symbol baked in. Use `"channel"` to hide the
    /// floating curse-channel chip. The text is still used for alt text,
    /// lists, screen readers and AI context.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hide_regions: Vec<String>,
    #[serde(default = "default_rarity")]
    pub rarity: u8,
    #[serde(default = "default_true")]
    pub can_backfire: bool,
    #[serde(default = "default_copies")]
    pub copies: u16,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default)]
    pub checkpoint_mode: CheckpointMode,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub economy: Option<CardEconomy>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub vars: BTreeMap<String, CardVarSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verify: Option<VerifySpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checkpoints: Vec<CheckpointDef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub targeting: Option<TargetingSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub play_inputs: Vec<PlayInputSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<CardUsageSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<CardEffectSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub on_play: Vec<CardActionSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub on_violation: Vec<CardActionSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub on_complete: Vec<CardActionSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub on_expire: Vec<CardActionSpec>,
}

fn default_rarity() -> u8 {
    25
}

fn default_copies() -> u16 {
    1
}

#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CardEconomy {
    #[serde(default)]
    pub reward_cash: i64,
    #[serde(default)]
    pub reward_time_secs: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_cash: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CardVarSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pick: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pattern: Option<String>,
}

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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceShareMode {
    #[default]
    None,
    Caster,
    AllHunters,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum GpsRuleSpec {
    Point {
        lat: f64,
        lon: f64,
        radius_m: f64,
    },
    Relative {
        kind: String,
        radius_m: f64,
    },
}

/// One yes/no question the Decision Model answers about the evidence (a Decisions
/// API `noul` question). Questions are answered independently and never see the
/// card or each other, so each must be complete on its own. See `crate::decision`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VerifyCheckSpec {
    /// Short stable key (`[a-z0-9_-]`, e.g. `"public-statue"`); also the API question key.
    pub id: String,
    /// The full yes/no question (supports `{{var}}` and `{{current_time}}`).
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
    /// How sure of yes the model must be to pass (`0.5 < x <= 1.0`); inherits the card's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pass_confidence: Option<f32>,
    /// How sure of no the model must be to fail (`0.5 < x <= 1.0`); inherits the card's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fail_confidence: Option<f32>,
}

/// A single selectable branch for a Decision Model choice prompt (`[cards.verify.choice]`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VerifyChoiceOption {
    /// Short stable key (`[a-z0-9_-]`, e.g. `"ferry"`); also the API option key.
    pub id: String,
    /// Human-friendly label shown in the GM review queue and player verdict.
    pub label: String,
    /// When to choose this option (sent to the Decision Model as the option's criteria).
    pub criteria: String,
    /// When `true`, choosing this option rejects the submission (retry / appeal).
    /// Use one as a catch-all, since a choice always picks some option.
    #[serde(default)]
    pub reject: bool,
    /// Rewards or actions executed when this option is selected (e.g. `add_cash`, `grant_curse_card`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub on_choose: Vec<CardActionSpec>,
}

/// Optional multi-option question (a Decisions API `choice` question), e.g. reward
/// tiers by transport type. Applied only after the checks approve the submission.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VerifyChoiceSpec {
    /// The full question telling the Decision Model what to choose between.
    pub prompt: String,
    /// Mutually exclusive options the Decision Model (or GM) selects between (minimum 2).
    pub options: Vec<VerifyChoiceOption>,
    /// Probability the chosen option must reach to apply automatically (`0 < x <= 1.0`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_confidence: Option<f32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VerifySpec {
    #[serde(default)]
    pub capture: CaptureMode,
    #[serde(default)]
    pub camera_facing: CameraFacing,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_secs: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_secs: Option<u16>,
    #[serde(default)]
    pub require_gps: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gps_rule: Option<GpsRuleSpec>,
    #[serde(default)]
    pub reviewer: ReviewerMode,
    /// Optional trusted text sent with the evidence to every AI question (e.g. the city).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
    /// Adds the built-in live-capture check for photo and video evidence.
    #[serde(default = "default_true")]
    pub anti_spoof: bool,
    /// Default pass limit for this card's checks (see [`VerifyCheckSpec::pass_confidence`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pass_confidence: Option<f32>,
    /// Default fail limit for this card's checks (see [`VerifyCheckSpec::fail_confidence`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fail_confidence: Option<f32>,
    /// How many of the card's checks must pass (default: all of them).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_checks_pass: Option<u16>,
    /// Yes/no questions the Decision Model answers about the evidence.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<VerifyCheckSpec>,
    /// Optional multi-option question (e.g. tiered rewards), applied after checks pass.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choice: Option<VerifyChoiceSpec>,
    #[serde(default = "default_true")]
    pub allow_appeal: bool,
    #[serde(default)]
    pub share_evidence_with: EvidenceShareMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gm_notes: Option<String>,
}

impl Default for VerifySpec {
    /// Matches the serde defaults: an AI-reviewed live photo with anti-spoof and appeals on.
    fn default() -> Self {
        Self {
            capture: CaptureMode::default(),
            camera_facing: CameraFacing::default(),
            audio: None,
            min_secs: None,
            max_secs: None,
            require_gps: false,
            gps_rule: None,
            reviewer: ReviewerMode::default(),
            context: None,
            anti_spoof: true,
            pass_confidence: None,
            fail_confidence: None,
            min_checks_pass: None,
            checks: Vec::new(),
            choice: None,
            allow_appeal: true,
            share_evidence_with: EvidenceShareMode::default(),
            gm_notes: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CheckpointDef {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reward_cash: Option<i64>,
    pub verify: VerifySpec,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TargetKind {
    #[default]
    Hunted,
    #[serde(rename = "self")]
    SelfTeam,
    AllHunters,
    ChosenTeam,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TargetingSpec {
    #[serde(default)]
    pub target: TargetKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_secs: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlayInputType {
    Direction,
    Distance,
    TargetTeam,
    OwnHandCard,
    Text,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlayInputSpec {
    pub key: String,
    pub label: String,
    #[serde(rename = "type")]
    pub input_type: PlayInputType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardUsageSpec {
    pub charges: u16,
    #[serde(default)]
    pub cooldown_secs: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_after_secs: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CardEffectSpec {
    BoxFragile {
        #[serde(default)]
        warmup_secs: u32,
        duration_secs: u32,
        #[serde(default = "default_fragile_accel")]
        max_accel_mg: u16,
        #[serde(default)]
        max_gyro_dps: u16,
    },
    BoxDontMove {
        #[serde(default)]
        warmup_secs: u32,
        duration_secs: u32,
        #[serde(default = "default_dont_move_accel")]
        max_accel_mg: u16,
        #[serde(default = "default_dont_move_gyro")]
        max_gyro_dps: u16,
    },
    BoxSpeedLimit {
        #[serde(default)]
        warmup_secs: u32,
        duration_secs: u32,
        max_speed_mps: f32,
        #[serde(default = "default_speed_window")]
        window_secs: u16,
    },
    BoxProjection {
        duration_secs: u32,
        bearing_deg: String,
        distance_m: String,
    },
    BoxDecoy {
        duration_secs: u32,
        bearing_deg: String,
        #[serde(default)]
        speed_mps: Option<f32>,
    },
    Lethargy {
        duration_secs: u32,
    },
    Stranded {
        duration_secs: u32,
    },
    ReplaceHandCardBlocker {
        remove_cost_cash: i64,
    },
    Custom {
        handler: String,
        #[serde(default)]
        params: BTreeMap<String, serde_json::Value>,
    },
}

fn default_fragile_accel() -> u16 {
    1200
}
fn default_dont_move_accel() -> u16 {
    250
}
fn default_dont_move_gyro() -> u16 {
    45
}
fn default_speed_window() -> u16 {
    15
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CardActionSpec {
    AddCash {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<TargetKind>,
        delta: i64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    AddTimeSecs {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<TargetKind>,
        delta: i64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    DrawCards {
        deck: CardKind,
        #[serde(default = "default_draw_count")]
        count: u16,
    },
    GrantCurseCard {
        #[serde(default = "default_true")]
        risk_free: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rarity_min: Option<u8>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rarity_max: Option<u8>,
    },
    PlaceCall {
        target: TargetKind,
        clip: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fallback_sms: Option<String>,
    },
    SendSms {
        target: TargetKind,
        body: String,
    },
    Custom {
        handler: String,
        #[serde(default)]
        params: BTreeMap<String, serde_json::Value>,
    },
}

fn default_draw_count() -> u16 {
    1
}

#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ValidationReport {
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

impl ValidationReport {
    pub fn is_valid(&self) -> bool {
        self.errors.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LoadedPack {
    pub manifest: PackManifest,
    pub cards: Vec<CardDef>,
    /// Relative asset paths (e.g. `"assets/front_challenge.svg"`).
    pub assets: Vec<String>,
    pub validation: ValidationReport,
    /// Content digest of `pack.toml`, `cards.toml`, and sorted `cards/*.toml` on disk.
    /// Used for optimistic concurrency checks (`R1`/`R4`) across both hosts/tabs.
    #[serde(default)]
    pub revision: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackSummary {
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: String,
    pub description: String,
    pub enabled_by_default: bool,
    pub card_count: usize,
    pub challenge_count: usize,
    pub curse_count: usize,
    pub powerup_count: usize,
    pub template_count: usize,
    pub channel_count: usize,
    pub error_count: usize,
    pub warning_count: usize,
}

impl LoadedPack {
    /// Count saved references once for the asset browser and recheck them before deletion.
    pub fn asset_references(&self) -> BTreeMap<String, usize> {
        let mut counts = BTreeMap::new();
        let mut record = |path: &str| {
            let path = path.trim().trim_start_matches("./");
            let file = path.strip_prefix("assets/").unwrap_or(path);
            *counts.entry(format!("assets/{file}")).or_default() += 1;
        };
        for template in self.manifest.templates.values() {
            record(&template.front_image);
            record(&template.back_image);
        }
        for card in &self.cards {
            for path in card.front_image.iter().chain(card.back_image.iter()) {
                record(path);
            }
        }
        for font in self.manifest.fonts.values() {
            record(&font.file);
        }
        counts
    }

    pub fn summary(&self) -> PackSummary {
        let mut challenge_count = 0;
        let mut curse_count = 0;
        let mut powerup_count = 0;
        for c in &self.cards {
            match c.kind {
                CardKind::Challenge => challenge_count += 1,
                CardKind::Curse => curse_count += 1,
                CardKind::Powerup => powerup_count += 1,
            }
        }
        PackSummary {
            id: self.manifest.pack.id.clone(),
            name: self.manifest.pack.name.clone(),
            version: self.manifest.pack.version.clone(),
            author: self.manifest.pack.author.clone(),
            description: self.manifest.pack.description.clone(),
            enabled_by_default: self.manifest.pack.enabled_by_default,
            card_count: self.cards.len(),
            challenge_count,
            curse_count,
            powerup_count,
            template_count: self.manifest.templates.len(),
            channel_count: self.manifest.effective_channels().len(),
            error_count: self.validation.errors.len(),
            warning_count: self.validation.warnings.len(),
        }
    }
}

/// Validate a pack ID (`[a-z0-9_-]{1,64}`).
pub fn is_valid_pack_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
}

/// Built-in font keywords supported without declaring an entry in `[fonts]`.
pub fn is_builtin_font(key: &str) -> bool {
    matches!(key, "sans" | "serif" | "mono")
}

/// Validate a parsed `PackManifest`, its `cards`, and its asset inventory.
pub fn validate_pack(
    manifest: &PackManifest,
    cards: &[CardDef],
    existing_assets: &BTreeSet<String>,
) -> ValidationReport {
    let mut report = ValidationReport::default();

    if manifest.schema_version != PACK_SCHEMA_VERSION {
        report.errors.push(format!(
            "Unsupported schema_version {} (expected {})",
            manifest.schema_version, PACK_SCHEMA_VERSION
        ));
    }
    if !is_valid_pack_id(&manifest.pack.id) {
        report.errors.push(format!(
            "Invalid pack id '{}' (use lowercase [a-z0-9_-], max 64 chars)",
            manifest.pack.id
        ));
    }
    if manifest.pack.name.trim().is_empty() {
        report
            .errors
            .push("pack.name must not be empty".to_string());
    }

    // Validate fonts
    for (font_key, font) in &manifest.fonts {
        if !existing_assets.contains(&font.file) {
            report.errors.push(format!(
                "Font '{}' references missing asset '{}'",
                font_key, font.file
            ));
        } else if !is_font_asset_ext(&font.file) {
            report.errors.push(format!(
                "Font '{}' file '{}' must be a .woff2, .woff, .ttf, or .otf font",
                font_key, font.file
            ));
        }
        if !is_valid_css_font_weight(&font.weight) {
            report.errors.push(format!(
                "Font '{}' has invalid weight '{}' (use normal, bold, or 100..900)",
                font_key, font.weight
            ));
        }
        if !is_valid_css_font_style(&font.style) {
            report.errors.push(format!(
                "Font '{}' has invalid style '{}' (use normal, italic, or oblique)",
                font_key, font.style
            ));
        }
    }

    // Validate channels
    let effective_channels = manifest.effective_channels();
    for (ch_key, ch) in &manifest.channels {
        if !is_valid_pack_id(ch_key) {
            report.errors.push(format!(
                "Channel key '{}' must match [a-z0-9_-]",
                ch_key
            ));
        }
        if ch.name.trim().is_empty() {
            report
                .errors
                .push(format!("Channel '{}' must have a friendly name", ch_key));
        }
        if !is_valid_css_color(&ch.color) {
            report.errors.push(format!(
                "Channel '{}' has invalid color '{}' (use #hex like #ef4444 or a CSS color name)",
                ch_key, ch.color
            ));
        }
        if ch.max_active == 0 && ch.applies_to != ChannelScope::None {
            report.errors.push(format!(
                "Channel '{}' has max_active = 0 (use applies_to = \"none\" to disable limits)",
                ch_key
            ));
        }
    }

    // Validate templates
    if manifest.templates.is_empty() {
        report
            .warnings
            .push("Pack defines no card templates yet".to_string());
    }
    for (tpl_key, tpl) in &manifest.templates {
        if !existing_assets.contains(&tpl.front_image) {
            report.errors.push(format!(
                "Template '{}' references missing front_image '{}'",
                tpl_key, tpl.front_image
            ));
        } else if !is_image_asset_ext(&tpl.front_image) {
            report.errors.push(format!(
                "Template '{}' front_image '{}' must be an image (.svg, .png, .jpg, .jpeg, .webp)",
                tpl_key, tpl.front_image
            ));
        }
        if !existing_assets.contains(&tpl.back_image) {
            report.errors.push(format!(
                "Template '{}' references missing back_image '{}'",
                tpl_key, tpl.back_image
            ));
        } else if !is_image_asset_ext(&tpl.back_image) {
            report.errors.push(format!(
                "Template '{}' back_image '{}' must be an image (.svg, .png, .jpg, .jpeg, .webp)",
                tpl_key, tpl.back_image
            ));
        }
        if parse_aspect_ratio(&tpl.aspect_ratio).is_none() {
            report.errors.push(format!(
                "Template '{}' has invalid aspect_ratio '{}' (expected e.g. \"5:7\")",
                tpl_key, tpl.aspect_ratio
            ));
        }
        for (reg_key, reg) in &tpl.regions {
            let finite_geom = reg.x.is_finite()
                && reg.y.is_finite()
                && reg.w.is_finite()
                && reg.h.is_finite();
            if !finite_geom
                || !(0.0..=100.0).contains(&reg.x)
                || !(0.0..=100.0).contains(&reg.y)
                || reg.w <= 0.0
                || reg.h <= 0.0
                || reg.x + reg.w > 100.5
                || reg.y + reg.h > 100.5
            {
                report.errors.push(format!(
                    "Template '{}' region '{}' bounds ({},{},{}x{}) fall outside 0..=100%",
                    tpl_key, reg_key, reg.x, reg.y, reg.w, reg.h
                ));
            }
            if !is_builtin_font(&reg.font) && !manifest.fonts.contains_key(&reg.font) {
                report.errors.push(format!(
                    "Template '{}' region '{}' references unknown font '{}'",
                    tpl_key, reg_key, reg.font
                ));
            }
            if !reg.size_cqh.is_finite()
                || !reg.min_size_cqh.is_finite()
                || !reg.line_height.is_finite()
                || reg.line_height <= 0.0
                || reg.size_cqh <= 0.0
                || reg.min_size_cqh <= 0.0
                || reg.min_size_cqh > reg.size_cqh
            {
                report.errors.push(format!(
                    "Template '{}' region '{}' has invalid font sizes/line_height (size_cqh={}, min_size_cqh={}, line_height={})",
                    tpl_key, reg_key, reg.size_cqh, reg.min_size_cqh, reg.line_height
                ));
            }
            if !is_valid_css_color(&reg.color) {
                report.errors.push(format!(
                    "Template '{}' region '{}' has invalid color '{}'",
                    tpl_key, reg_key, reg.color
                ));
            }
            if !(1..=1000).contains(&reg.weight) {
                report.errors.push(format!(
                    "Template '{}' region '{}' has invalid weight '{}' (must be 1..=1000)",
                    tpl_key, reg_key, reg.weight
                ));
            }
        }
    }

    // Validate cards
    let mut seen_ids = BTreeSet::new();
    for card in cards {
        if card.id.trim().is_empty() || !is_valid_pack_id(&card.id) {
            report.errors.push(format!(
                "Card id '{}' must match lowercase [a-z0-9_-]",
                card.id
            ));
        } else if !seen_ids.insert(card.id.clone()) {
            report
                .errors
                .push(format!("Duplicate card id '{}'", card.id));
        }
        if card.title.trim().is_empty() {
            report
                .errors
                .push(format!("Card '{}' must have a non-empty title", card.id));
        }
        if card.copies == 0 {
            report
                .errors
                .push(format!("Card '{}' must have copies >= 1", card.id));
        }
        if card.rarity == 0 || card.rarity > 100 {
            report.errors.push(format!(
                "Card '{}' rarity {} must be in 1..=100",
                card.id, card.rarity
            ));
        }
        match manifest.templates.get(&card.template) {
            None => report.errors.push(format!(
                "Card '{}' references unknown template '{}'",
                card.id, card.template
            )),
            Some(tpl) => {
                let mut seen = BTreeSet::new();
                for key in &card.hide_regions {
                    if !seen.insert(key.as_str()) {
                        report.warnings.push(format!(
                            "Card '{}' lists hide_regions '{}' more than once",
                            card.id, key
                        ));
                    } else if key != "channel" && !tpl.regions.contains_key(key) {
                        report.warnings.push(format!(
                            "Card '{}' hide_regions '{}' is not a region of template '{}'",
                            card.id, key, card.template
                        ));
                    }
                }
            }
        }
        if let Some(img) = &card.front_image {
            if !existing_assets.contains(img) {
                report.errors.push(format!(
                    "Card '{}' override front_image '{}' is missing",
                    card.id, img
                ));
            } else if !is_image_asset_ext(img) {
                report.errors.push(format!(
                    "Card '{}' override front_image '{}' must be an image",
                    card.id, img
                ));
            }
        }
        if let Some(img) = &card.back_image {
            if !existing_assets.contains(img) {
                report.errors.push(format!(
                    "Card '{}' override back_image '{}' is missing",
                    card.id, img
                ));
            } else if !is_image_asset_ext(img) {
                report.errors.push(format!(
                    "Card '{}' override back_image '{}' must be an image",
                    card.id, img
                ));
            }
        }
        if let Some(ch) = &card.channel {
            if !effective_channels.contains_key(ch) {
                report.errors.push(format!(
                    "Card '{}' references unknown curse channel '{}'",
                    card.id, ch
                ));
            }
        } else if card.kind == CardKind::Curse {
            report.warnings.push(format!(
                "Curse '{}' has no channel set (will not be grouped by any curse channel)",
                card.id
            ));
        }

        // Verification checks
        if card.verify.is_some() && !card.checkpoints.is_empty() {
            report.errors.push(format!(
                "Card '{}' defines both [cards.verify] and [[cards.checkpoints]] — use one or the other",
                card.id
            ));
        }
        if let Some(v) = &card.verify {
            validate_verify(&card.id, "verify", v, &mut report);
        }
        let mut seen_cp = BTreeSet::new();
        for cp in &card.checkpoints {
            if !is_valid_pack_id(&cp.id) {
                report.errors.push(format!(
                    "Card '{}' checkpoint id '{}' must match [a-z0-9_-]",
                    card.id, cp.id
                ));
            } else if !seen_cp.insert(cp.id.clone()) {
                report.errors.push(format!(
                    "Card '{}' has duplicate checkpoint id '{}'",
                    card.id, cp.id
                ));
            }
            validate_verify(&card.id, &format!("checkpoint '{}'", cp.id), &cp.verify, &mut report);
        }

        // Vars check
        for (vkey, vspec) in &card.vars {
            let has_pick = vspec.pick.as_ref().is_some_and(|p| !p.is_empty());
            let has_pat = vspec
                .pattern
                .as_deref()
                .is_some_and(|p| !p.trim().is_empty());
            if !has_pick && !has_pat {
                report.errors.push(format!(
                    "Card '{}' var '{}' must specify non-empty `pick` or `pattern`",
                    card.id, vkey
                ));
            }
        }

        // Play inputs check
        let mut seen_inputs = BTreeSet::new();
        for inp in &card.play_inputs {
            if !seen_inputs.insert(inp.key.clone()) {
                report.errors.push(format!(
                    "Card '{}' has duplicate play_input key '{}'",
                    card.id, inp.key
                ));
            }
            if inp.min.is_some_and(|v| !v.is_finite()) || inp.max.is_some_and(|v| !v.is_finite()) {
                report.errors.push(format!(
                    "Card '{}' play_input '{}' min/max must be finite numbers",
                    card.id, inp.key
                ));
            } else if let (Some(min), Some(max)) = (inp.min, inp.max) {
                if min > max {
                    report.errors.push(format!(
                        "Card '{}' play_input '{}' has min ({min}) > max ({max})",
                        card.id, inp.key
                    ));
                }
            }
        }

        // Usage check
        if let Some(usage) = &card.usage {
            if usage.charges == 0 {
                report.errors.push(format!(
                    "Card '{}' usage.charges must be >= 1",
                    card.id
                ));
            }
            if usage.expires_after_secs == Some(0) {
                report.errors.push(format!(
                    "Card '{}' usage.expires_after_secs must be > 0",
                    card.id
                ));
            }
        }

        // Timed / box effect bounds check
        for eff in &card.effects {
            match eff {
                CardEffectSpec::BoxFragile { duration_secs, .. }
                | CardEffectSpec::BoxDontMove { duration_secs, .. }
                | CardEffectSpec::BoxProjection { duration_secs, .. }
                | CardEffectSpec::Lethargy { duration_secs }
                | CardEffectSpec::Stranded { duration_secs } => {
                    if *duration_secs == 0 {
                        report.errors.push(format!(
                            "Card '{}' has an effect with duration_secs = 0",
                            card.id
                        ));
                    }
                }
                CardEffectSpec::BoxSpeedLimit {
                    duration_secs,
                    max_speed_mps,
                    window_secs,
                    ..
                } => {
                    if *duration_secs == 0 {
                        report.errors.push(format!(
                            "Card '{}' box_speed_limit duration_secs must be > 0",
                            card.id
                        ));
                    }
                    if !max_speed_mps.is_finite() || *max_speed_mps <= 0.0 {
                        report.errors.push(format!(
                            "Card '{}' box_speed_limit max_speed_mps must be finite and > 0",
                            card.id
                        ));
                    }
                    if *window_secs == 0 {
                        report.errors.push(format!(
                            "Card '{}' box_speed_limit window_secs must be > 0",
                            card.id
                        ));
                    }
                }
                CardEffectSpec::BoxDecoy {
                    duration_secs,
                    speed_mps,
                    ..
                } => {
                    if *duration_secs == 0 {
                        report.errors.push(format!(
                            "Card '{}' box_decoy duration_secs must be > 0",
                            card.id
                        ));
                    }
                    if let Some(spd) = speed_mps {
                        if !spd.is_finite() || *spd < 0.0 {
                            report.errors.push(format!(
                                "Card '{}' box_decoy speed_mps must be finite and >= 0",
                                card.id
                            ));
                        }
                    }
                }
                _ => {}
            }
        }
    }

    report
}

fn validate_verify(
    card_id: &str,
    scope: &str,
    v: &VerifySpec,
    report: &mut ValidationReport,
) {
    let ctx = format!("Card '{card_id}' {scope}");
    let uses_ai = v.reviewer == ReviewerMode::AiWithGmFallback;
    if uses_ai && v.checks.is_empty() && v.choice.is_none() {
        report.errors.push(format!(
            "{ctx}: reviewer = \"ai_with_gm_fallback\" requires at least one [[verify.checks]] question or a [verify.choice]"
        ));
    }
    if !uses_ai && (!v.checks.is_empty() || v.context.is_some()) {
        report.warnings.push(format!(
            "{ctx}: checks and context are only used when reviewer = \"ai_with_gm_fallback\""
        ));
    }
    validate_confidence(report, &ctx, "pass_confidence", v.pass_confidence);
    validate_confidence(report, &ctx, "fail_confidence", v.fail_confidence);

    if let Some(choice) = &v.choice {
        if choice.prompt.trim().is_empty() {
            report.errors.push(format!("{ctx}: [verify.choice] requires a non-empty prompt"));
        }
        if choice.options.len() < 2 {
            report.errors.push(format!("{ctx}: [verify.choice] requires at least 2 options"));
        }
        if let Some(t) = choice.min_confidence {
            if !t.is_finite() || t <= 0.0 || t > 1.0 {
                report.errors.push(format!(
                    "{ctx}: choice min_confidence ({t}) must be above 0 and at most 1.0"
                ));
            } else if !choice.options.is_empty() && t <= 1.0 / choice.options.len() as f32 {
                report.warnings.push(format!(
                    "{ctx}: choice min_confidence ({t}) is met by every answer with {} options",
                    choice.options.len()
                ));
            }
        }
        let mut seen_opts = BTreeSet::new();
        for opt in &choice.options {
            if !is_valid_pack_id(&opt.id) {
                report.errors.push(format!(
                    "{ctx}: choice option id '{}' must match lowercase [a-z0-9_-]",
                    opt.id
                ));
            } else if !seen_opts.insert(opt.id.clone()) {
                report.errors.push(format!("{ctx}: duplicate choice option id '{}'", opt.id));
            }
            if opt.label.trim().is_empty() || opt.criteria.trim().is_empty() {
                report.errors.push(format!(
                    "{ctx}: choice option '{}' must have non-empty label and criteria",
                    opt.id
                ));
            }
        }
    }

    let mut seen_checks = BTreeSet::new();
    for chk in &v.checks {
        let check_ctx = format!("{ctx}: check '{}'", chk.id);
        if !is_valid_pack_id(&chk.id) {
            report.errors.push(format!("{check_ctx} id must match lowercase [a-z0-9_-]"));
        } else if chk.id == LIVE_CAPTURE_CHECK_ID || chk.id == CHOICE_QUESTION_KEY {
            report.errors.push(format!("{check_ctx} id is reserved"));
        } else if !seen_checks.insert(chk.id.clone()) {
            report.errors.push(format!("{ctx}: duplicate check id '{}'", chk.id));
        }
        if chk.question.trim().is_empty() {
            report.errors.push(format!("{check_ctx} must have a non-empty question"));
        }
        let filled = |s: &Option<String>| s.as_deref().is_some_and(|s| !s.trim().is_empty());
        if filled(&chk.yes_means) != filled(&chk.no_means) {
            report.errors.push(format!(
                "{check_ctx} must set both yes_means and no_means, or neither"
            ));
        }
        validate_confidence(report, &check_ctx, "pass_confidence", chk.pass_confidence);
        validate_confidence(report, &check_ctx, "fail_confidence", chk.fail_confidence);
    }
    match v.min_checks_pass {
        Some(min_pass) if min_pass == 0 || usize::from(min_pass) > v.checks.len() => {
            report.errors.push(format!(
                "{ctx}: min_checks_pass ({min_pass}) must be between 1 and the number of checks ({})",
                v.checks.len()
            ));
        }
        None if v.checks.iter().any(|c| !c.required) => {
            report.warnings.push(format!(
                "{ctx}: optional checks still all have to pass until min_checks_pass is set"
            ));
        }
        _ => {}
    }
    if let Some(gps) = &v.gps_rule {
        match gps {
            GpsRuleSpec::Point { lat, lon, radius_m } => {
                if !lat.is_finite() || !(-90.0..=90.0).contains(lat) {
                    report.errors.push(format!(
                        "Card '{}' {scope}: gps_rule lat ({lat}) must be in -90..=90",
                        card_id
                    ));
                }
                if !lon.is_finite() || !(-180.0..=180.0).contains(lon) {
                    report.errors.push(format!(
                        "Card '{}' {scope}: gps_rule lon ({lon}) must be in -180..=180",
                        card_id
                    ));
                }
                if !radius_m.is_finite() || *radius_m <= 0.0 {
                    report.errors.push(format!(
                        "Card '{}' {scope}: gps_rule radius_m ({radius_m}) must be finite and > 0",
                        card_id
                    ));
                }
            }
            GpsRuleSpec::Relative { kind, radius_m } => {
                if kind.trim().is_empty() {
                    report.errors.push(format!(
                        "Card '{}' {scope}: relative gps_rule kind must not be empty",
                        card_id
                    ));
                }
                if !radius_m.is_finite() || *radius_m <= 0.0 {
                    report.errors.push(format!(
                        "Card '{}' {scope}: gps_rule radius_m ({radius_m}) must be finite and > 0",
                        card_id
                    ));
                }
            }
        }
    }
    if v.reviewer == ReviewerMode::AutoGps && v.gps_rule.is_none() {
        report.errors.push(format!(
            "Card '{}' {scope}: reviewer = \"auto_gps\" requires gps_rule",
            card_id
        ));
    }
    if let (Some(min), Some(max)) = (v.min_secs, v.max_secs) {
        if min > max {
            report.errors.push(format!(
                "Card '{}' {scope}: min_secs ({min}) > max_secs ({max})",
                card_id
            ));
        }
    }
}

/// Check limits are confidences in one direction, so anything at or below 0.5 would
/// let a coin-flip answer decide.
fn validate_confidence(report: &mut ValidationReport, ctx: &str, field: &str, value: Option<f32>) {
    let Some(t) = value else { return };
    if !t.is_finite() || t <= 0.5 || t > 1.0 {
        report.errors.push(format!(
            "{ctx}: {field} ({t}) must be above 0.5 and at most 1.0"
        ));
    } else if t > 0.99 {
        report.warnings.push(format!(
            "{ctx}: {field} ({t}) is above 0.99, which only gemini-decision-2 can reach"
        ));
    }
}

/// Strict whitelist for CSS color values in pack manifests (prevents style injection).
/// Accepts `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`, or simple ASCII alphabetic color keywords.
pub fn is_valid_css_color(raw: &str) -> bool {
    let s = raw.trim();
    if let Some(hex) = s.strip_prefix('#') {
        matches!(hex.len(), 3 | 4 | 6 | 8) && hex.bytes().all(|b| b.is_ascii_hexdigit())
    } else {
        !s.is_empty() && s.len() <= 24 && s.bytes().all(|b| b.is_ascii_alphabetic())
    }
}

/// Strict whitelist for CSS `font-weight` values in pack manifests.
pub fn is_valid_css_font_weight(raw: &str) -> bool {
    let s = raw.trim();
    if matches!(s, "normal" | "bold" | "bolder" | "lighter") {
        return true;
    }
    if let Ok(n) = s.parse::<u16>() {
        (1..=1000).contains(&n)
    } else {
        false
    }
}

/// Strict whitelist for CSS `font-style` values in pack manifests.
pub fn is_valid_css_font_style(raw: &str) -> bool {
    matches!(raw.trim(), "normal" | "italic" | "oblique")
}

fn is_image_asset_ext(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.ends_with(".svg")
        || lower.ends_with(".png")
        || lower.ends_with(".jpg")
        || lower.ends_with(".jpeg")
        || lower.ends_with(".webp")
}

fn is_font_asset_ext(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.ends_with(".woff2")
        || lower.ends_with(".woff")
        || lower.ends_with(".ttf")
        || lower.ends_with(".otf")
}

/// Parse an aspect ratio like `"5:7"` or `"2.5/3.5"` into `(width, height)`.
pub fn parse_aspect_ratio(raw: &str) -> Option<(f32, f32)> {
    let sep = if raw.contains(':') { ':' } else { '/' };
    let (w, h) = raw.split_once(sep)?;
    let w: f32 = w.trim().parse().ok()?;
    let h: f32 = h.trim().parse().ok()?;
    if w > 0.0 && h > 0.0 && w.is_finite() && h.is_finite() {
        Some((w, h))
    } else {
        None
    }
}
