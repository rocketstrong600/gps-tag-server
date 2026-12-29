//! Shared Card Pack TOML/JSON schema, defaults, and validator.
//!
//! Matches `docs/CARD_PACKS.md` and compiles on both SSR and WASM hydrate targets
//! so Card Studio, `CardView`, Game Setup, and the server pack loader share one
//! single source of truth.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

pub use crate::card_type::CardKind;
use crate::{
    card_type::{one_of, those, CardType, Source, TargetRule},
    decision::{CHOICE_QUESTION_KEY, LIVE_CAPTURE_CHECK_ID},
    gps::HeatScale,
};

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
    pub channels: BTreeMap<String, ChannelDef>,
    #[serde(default)]
    pub templates: BTreeMap<String, CardTemplateDef>,
}

fn default_schema_version() -> u32 {
    PACK_SCHEMA_VERSION
}

impl PackManifest {
    /// Merge built-in default channels (`box_movement`, `task_prompt`, `disruption`)
    /// with any overrides or custom channels declared in `pack.toml`.
    pub fn effective_channels(&self) -> BTreeMap<String, ChannelDef> {
        let mut out = default_channels();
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
    /// Protect every team in the game.
    #[default]
    All,
    /// Protect only the Hunted team.
    Hunted,
    /// Disable channel cap & cooldown.
    None,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelDef {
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
    /// End this channel's cards on the old Hunted, and reset its cooldown, when
    /// The Box changes hands, so the new Hunted never inherit them. Use it for
    /// channels whose cards restrict how The Box moves.
    #[serde(default, skip_serializing_if = "is_false")]
    pub clears_on_handoff: bool,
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

/// Built-in default channels available to every pack unless overridden in `pack.toml`.
pub fn default_channels() -> BTreeMap<String, ChannelDef> {
    let mut map = BTreeMap::new();
    map.insert(
        "box_movement".to_string(),
        ChannelDef {
            name: "Box Movement".to_string(),
            description: "Restricts how the Hunted team can move or handle The Box.".to_string(),
            icon: Some("box".to_string()),
            color: "#ef4444".to_string(),
            applies_to: ChannelScope::All,
            max_active: 1,
            cooldown_secs: 180,
            clears_on_handoff: true,
        },
    );
    map.insert(
        "task_prompt".to_string(),
        ChannelDef {
            name: "Photo & Task".to_string(),
            description: "Requires the target to complete a timed photo, video, or location prompt."
                .to_string(),
            icon: Some("camera".to_string()),
            color: "#f59e0b".to_string(),
            applies_to: ChannelScope::All,
            max_active: 1,
            cooldown_secs: 120,
            clears_on_handoff: false,
        },
    );
    map.insert(
        "disruption".to_string(),
        ChannelDef {
            name: "Disruption".to_string(),
            description: "Interferes with power-ups, cards, or team actions.".to_string(),
            icon: Some("bolt".to_string()),
            color: "#a855f7".to_string(),
            applies_to: ChannelScope::All,
            max_active: 1,
            cooldown_secs: 90,
            clears_on_handoff: false,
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
    /// A second front the card turns to when it shows more than the front fits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<DetailsFaceDef>,
}

/// The details face: its own art, with a larger clear area, and its own text
/// regions. The [`DETAILS_LIST_REGION`] region holds a challenge's checkpoints
/// or proof, and its font, size and colour style them. What a card tells its
/// team is drawn in the [`DETAILS_READING_REGION`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DetailsFaceDef {
    pub image: String,
    #[serde(default)]
    pub regions: BTreeMap<String, TextRegionDef>,
}

/// The details face region that holds the checkpoint list.
pub const DETAILS_LIST_REGION: &str = "checkpoints";

/// The details face region for what a card tells its team: a compass, a map,
/// a photo. Without one it's drawn where the checkpoints go.
pub const DETAILS_READING_REGION: &str = "reading";

impl CardTemplateDef {
    /// The details face, if it has somewhere to put the checkpoint list.
    pub fn details_face(&self) -> Option<&DetailsFaceDef> {
        self.details
            .as_ref()
            .filter(|d| d.regions.contains_key(DETAILS_LIST_REGION))
    }

    /// Where a card's reading is drawn: the details face's own region for it,
    /// or its checkpoints'. Otherwise most of the card, in the body's type.
    pub fn reading_region(&self) -> TextRegionDef {
        let details = self.details.as_ref().map(|d| &d.regions);
        let own = details.and_then(|r| r.get(DETAILS_READING_REGION));
        // A list's rows line up on one side; a drawing sits in the middle.
        let list = details
            .and_then(|r| r.get(DETAILS_LIST_REGION))
            .map(|r| TextRegionDef { align: TextAlign::Center, ..r.clone() });
        let region = own.cloned().or(list).unwrap_or_else(|| {
            let body = self.regions.get("body");
            TextRegionDef {
                x: 8.0,
                y: 8.0,
                w: 84.0,
                h: 84.0,
                font: body.map_or_else(default_region_font, |b| b.font.clone()),
                size_cqh: 3.0,
                min_size_cqh: default_min_size_cqh(),
                weight: default_region_weight(),
                italic: false,
                align: TextAlign::Center,
                valign: TextVAlign::Middle,
                transform: TextTransform::None,
                line_height: default_line_height(),
                letter_spacing: default_letter_spacing(),
                color: body.map_or_else(default_text_color, |b| b.color.clone()),
                shadow: None,
                overflow: TextOverflowMode::Shrink,
            }
        });
        // The drawing sizes itself, and its contrast follows the art.
        TextRegionDef {
            transform: TextTransform::None,
            overflow: TextOverflowMode::Shrink,
            shadow: None,
            ..region
        }
    }

    /// Every image the template draws.
    pub fn images(&self) -> impl Iterator<Item = &String> {
        [&self.front_image, &self.back_image]
            .into_iter()
            .chain(self.details.as_ref().map(|d| &d.image))
    }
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
    /// floating channel chip. The text is still used for alt text,
    /// lists, screen readers and AI context.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hide_regions: Vec<String>,
    /// Cards bought unseen only (`1..=100`): the more a team spends, the rarer
    /// the card it's likely to get.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rarity: Option<u8>,
    /// Cards bought unseen only: `false` keeps this one from landing on its buyer.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub can_backfire: bool,
    /// The card's stock for the whole game, for types that run out.
    #[serde(default = "default_copies", skip_serializing_if = "is_one")]
    pub copies: u16,
    /// For types that [can stand](CardType::can_stand): instead of sitting in the
    /// deck, the card is in every team's hand for the whole game, when the
    /// game includes it. It's played
    /// by sending its `[cards.verify]` proof, and its effects land on the
    /// Hunted once the proof is approved, if the same team has held The Box
    /// since the proof was sent. Playing it doesn't use it up. It has
    /// no stock, rarity or price, never backfires and doesn't count
    /// toward hand limits. See [`CardDef::proof_to_play`].
    #[serde(default, skip_serializing_if = "is_false")]
    pub standing: bool,
    /// Cards that are played: the word the hand's swipe-up cue uses for it,
    /// such as "Tag". Defaults to "Play".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub play_verb: Option<String>,
    /// How long indicators this card adds to the game map stay visible, in
    /// seconds (`None` = stay for the current Box hold / game, `Some(0)` =
    /// don't show on the map, `Some(n)` = fade after `n` seconds). Active
    /// effect indicators (*Decoy*, *Projection*) always follow their effect's
    /// duration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub map_indicator_secs: Option<u32>,
    /// Types that go [by role](CardType::by_role) only: which side can use the card.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_by: Option<UsedBy>,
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

fn default_copies() -> u16 {
    1
}

fn is_true(b: &bool) -> bool {
    *b
}

fn is_false(b: &bool) -> bool {
    !*b
}

fn is_one(n: &u16) -> bool {
    *n == 1
}

/// The two sides a team can be on at any moment.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TeamRole {
    Hunted,
    Hunter,
}

/// Which side can use a card (the Hunter / Hunted / Mixed headings in the rules).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UsedBy {
    Hunter,
    Hunted,
    Any,
}

impl UsedBy {
    pub fn allows(self, role: TeamRole) -> bool {
        match self {
            UsedBy::Any => true,
            UsedBy::Hunter => role == TeamRole::Hunter,
            UsedBy::Hunted => role == TeamRole::Hunted,
        }
    }
}

/// The checkpoint ID of a card verified by a single `[cards.verify]`, so
/// submissions and approvals treat every card as a list of checkpoints.
pub const SINGLE_STEP_CHECKPOINT: &str = "default";

impl CardDef {
    /// What checkpoint `id` asks for: one of the card's `[[cards.checkpoints]]`,
    /// or its own `[cards.verify]` as [`SINGLE_STEP_CHECKPOINT`] when it has none.
    pub fn verify_step(&self, id: &str) -> Option<&VerifySpec> {
        if self.checkpoints.is_empty() {
            return self.verify.as_ref().filter(|_| id == SINGLE_STEP_CHECKPOINT);
        }
        self.checkpoints
            .iter()
            .find(|step| step.id == id)
            .map(|step| &step.verify)
    }

    /// The team the card is played on, if it targets one.
    pub fn target(&self) -> TargetKind {
        self.targeting.as_ref().map_or(TargetKind::None, |t| t.target)
    }

    /// Whether this card assigns one of the caster's own challenges to the target.
    pub fn assigns_challenge(&self) -> bool {
        self.effects
            .iter()
            .any(|e| matches!(e, CardEffectSpec::AssignChallenge { .. }))
    }

    /// A played card whose target team must send proof (photos, a GPS fix,
    /// an assigned challenge) before `targeting.deadline_secs` runs out.
    pub fn asks_target_for_proof(&self) -> bool {
        self.kind.is_played()
            && !self.proof_to_play()
            && (self.verify.is_some() || !self.checkpoints.is_empty() || self.assigns_challenge())
    }

    /// The seconds and cash its target loses by letting its deadline run out.
    pub fn cost_of_missing(&self) -> (i64, i64) {
        let (mut secs, mut cash) = (0, 0);
        for action in &self.on_expire {
            let to = action
                .recipient()
                .unwrap_or_else(|| ActionHook::OnExpire.default_recipient(self.target()));
            match action {
                CardActionSpec::AddTimeSecs { delta, .. } if to == Recipient::Target => secs -= delta,
                CardActionSpec::AddCash { delta, .. } if to == Recipient::Target => cash -= delta,
                _ => {}
            }
        }
        (secs.max(0), cash.max(0))
    }

    /// Whether the team that plays this card gets it back with the proof it
    /// asks for.
    pub fn returns_with_proof(&self) -> bool {
        self.asks_target_for_proof()
            && self
                .checkpoints
                .iter()
                .map(|step| &step.verify)
                .chain(self.verify.as_ref())
                .any(|v| v.share_evidence_with == EvidenceShareMode::Caster)
    }

    /// Whether the player sends this card's `[cards.verify]` proof to play
    /// it, and the play lands only once the proof is approved: a standing card.
    pub fn proof_to_play(&self) -> bool {
        self.standing && self.verify.is_some()
    }

    /// The word the swipe-up cue uses for playing the card: "Play" unless the
    /// card says otherwise.
    pub fn verb(&self) -> &str {
        self.play_verb.as_deref().map(str::trim).filter(|v| !v.is_empty()).unwrap_or("Play")
    }

    /// Whether the card can't be played on the Hunted while tag immunity runs.
    pub fn waits_out_tag_immunity(&self) -> bool {
        self.target() == TargetKind::Hunted
            && self.targeting.as_ref().is_some_and(|t| t.not_during_tag_immunity)
    }

    /// Whether playing this card measures from the player's own position.
    pub fn reads_position(&self) -> bool {
        self.effects.iter().any(|e| {
            matches!(
                e,
                CardEffectSpec::Bearing { .. } | CardEffectSpec::WithinRadius { .. } | CardEffectSpec::HotterColder { .. }
            )
        })
    }

    /// Whether the player picks the team a play lands on: a card aimed at one
    /// Hunter or any team, or one whose effect works
    /// against another team (*Change of Plans*), unless that's the Hunted.
    pub fn chooses_team(&self) -> bool {
        matches!(self.target(), TargetKind::Hunter | TargetKind::AnyTeam)
            || self.play_inputs.iter().any(|i| i.input_type == PlayInputType::TargetTeam)
            || (self.target() != TargetKind::Hunted
                && self.effects.iter().any(|e| matches!(e, CardEffectSpec::SwapHands {})))
    }

    pub fn deadline_secs(&self) -> Option<u32> {
        self.targeting.as_ref().and_then(|t| t.deadline_secs)
    }

    /// Whether an active play of this card blocks the target team from claiming The Box.
    pub fn blocks_claim(&self) -> bool {
        self.targeting.as_ref().is_some_and(|t| t.blocks_claim)
    }

    /// Whether this card can be played on (or, for backfires, hit) a team in `role`.
    pub fn can_target_role(&self, role: TeamRole) -> bool {
        match self.target() {
            TargetKind::None => false,
            TargetKind::Hunted => role == TeamRole::Hunted,
            TargetKind::Hunter | TargetKind::AllHunters => role == TeamRole::Hunter,
            TargetKind::AnyTeam => true,
        }
    }

    /// Whether a mystery buy of this card may land on a buyer currently in
    /// `buyer_role`: only cards that can affect the buyer's side, whose choices
    /// can be made at random, and never opted-out ones.
    pub fn backfire_eligible(&self, buyer_role: TeamRole) -> bool {
        self.kind.is_mystery()
            && !self.standing
            && self.can_backfire
            && self.can_target_role(buyer_role)
            && self.backfire_picks().is_some()
    }

    /// What a backfire has to pick at random, with no caster to choose, or
    /// `None` when a choice can't be made at random: free text, or a distance
    /// with no upper limit.
    pub fn backfire_picks(&self) -> Option<BackfirePicks> {
        let mut picks = BackfirePicks::default();
        for input in &self.play_inputs {
            match input.input_type {
                PlayInputType::Text | PlayInputType::Location => return None,
                PlayInputType::Distance if input.max.is_none() => return None,
                PlayInputType::Direction | PlayInputType::Distance => {}
                PlayInputType::TargetTeam => picks.other_team = true,
                PlayInputType::OwnHandCard => picks.own_card = true,
            }
        }
        for effect in &self.effects {
            match effect {
                CardEffectSpec::SwapHands {} => picks.other_team = true,
                CardEffectSpec::AssignChallenge { .. } => picks.own_card = true,
                _ => {}
            }
        }
        Some(picks)
    }

    /// Whether a team in `role` can use this card. Only types that go by role
    /// are restricted.
    pub fn usable_by(&self, role: TeamRole) -> bool {
        !self.kind.by_role || self.used_by.is_some_and(|u| u.allows(role))
    }

    /// Short stock line for Studio lists, e.g. "Rarity 75 · Stock 2".
    pub fn stock_summary(&self) -> String {
        let copies = self.copies;
        match self.rarity.filter(|_| self.kind.is_mystery()) {
            _ if self.standing => "Always in hand".to_string(),
            _ if !self.kind.runs_out() => "Unlimited".to_string(),
            Some(r) => format!("Rarity {r} · Stock {copies}"),
            None if self.kind.is_mystery() => format!("No rarity · Stock {copies}"),
            None => format!("Stock {copies}"),
        }
    }

    /// Text for the `badge` region: the card's own `badge`, or else one derived from
    /// what the card pays or costs so the two can't drift apart.
    pub fn display_badge(&self) -> Option<String> {
        self.badge.clone().or_else(|| self.derived_badge())
    }

    /// The badge the card shows when it doesn't set its own `badge`.
    pub fn derived_badge(&self) -> Option<String> {
        let econ = self.economy.clone().unwrap_or_default();
        match self.kind.source {
            Source::Shop => econ.cost_cash.filter(|c| *c > 0).map(|c| format!("${c}")),
            Source::Mystery => self.rarity.map(|r| format!("R{r}")),
            _ if !self.kind.is_proved() => None,
            Source::Draw | Source::Given => {
                let base_cash = econ.reward_cash
                    + self.checkpoints.iter().filter_map(|cp| cp.reward_cash).sum::<i64>()
                    + action_cash(&self.on_complete);
                let base_secs = econ.reward_time_secs + action_time_secs(&self.on_complete);
                let (mut cash, mut secs) = ((base_cash, base_cash), (base_secs, base_secs));
                // Each choice (the card's and any checkpoint's) adds its cheapest to
                // the low end and its richest to the high end.
                let choices = self
                    .verify
                    .iter()
                    .chain(self.checkpoints.iter().map(|cp| &cp.verify))
                    .filter_map(|v| v.choice.as_ref());
                for choice in choices {
                    let options = || choice.options.iter().filter(|o| !o.reject);
                    let range = |f: fn(&[CardActionSpec]) -> i64| {
                        let values = options().map(|o| f(&o.on_choose));
                        (values.clone().min().unwrap_or(0), values.max().unwrap_or(0))
                    };
                    let (c, s) = (range(action_cash), range(action_time_secs));
                    cash = (cash.0 + c.0, cash.1 + c.1);
                    secs = (secs.0 + s.0, secs.1 + s.1);
                }
                let span = |(lo, hi): (i64, i64), unit: fn(i64) -> String| {
                    if lo == hi {
                        unit(hi)
                    } else {
                        format!("{}–{}", unit(lo), unit(hi))
                    }
                };
                if cash.1 > 0 {
                    return Some(span(cash, |c| format!("${c}")));
                }
                let minutes = |s: i64| (s + 59) / 60;
                let minutes = (minutes(secs.0), minutes(secs.1));
                (secs.1 > 0).then(|| format!("+{} min", span(minutes, |m| m.to_string())))
            }
        }
    }
}

/// Cash an action list pays to the team that completed the card.
fn action_cash(actions: &[CardActionSpec]) -> i64 {
    actions
        .iter()
        .filter_map(|a| match a {
            CardActionSpec::AddCash {
                to: None | Some(Recipient::SelfTeam),
                delta,
                ..
            } => Some(*delta),
            _ => None,
        })
        .sum()
}

fn action_time_secs(actions: &[CardActionSpec]) -> i64 {
    actions
        .iter()
        .filter_map(|a| match a {
            CardActionSpec::AddTimeSecs {
                to: None | Some(Recipient::SelfTeam),
                delta,
                ..
            } => Some(*delta),
            _ => None,
        })
        .sum()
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
        kind: RelativeGpsKind,
        radius_m: f64,
    },
    /// Within `radius_m` of a map spot chosen when the card was played (stored
    /// in the card instance's `vars_json` under `input`).
    ChosenPoint {
        input: String,
        radius_m: f64,
    },
}

/// What a relative GPS rule measures the distance to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RelativeGpsKind {
    /// Within `radius_m` of The Box's real location (not its signature).
    WithinBoxM,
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
    /// Asks the team to type what their photo or clip shows (e.g. "What did
    /// you draw?"), sent with it. The model gets it marked as the team's
    /// claim, for checks such as "Does the drawing show what the team says?".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label_prompt: Option<String>,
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
    /// A standing card's proof only: the play lands only if the proof is
    /// approved within this much game time of being sent. Time paused doesn't
    /// count. Unset, a late approval still lands.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lands_within_secs: Option<u32>,
}

impl VerifySpec {
    /// The evidence a player must bring, for checklists: "Photo", "Video · 3–10 s".
    pub fn evidence_summary(&self) -> Option<String> {
        let kind = match self.capture {
            CaptureMode::Photo => "Photo",
            CaptureMode::Video => "Video",
            CaptureMode::Audio => "Audio",
            CaptureMode::Gps => "Location",
            CaptureMode::Text => "Text",
            CaptureMode::None => return None,
        };
        let timed = matches!(self.capture, CaptureMode::Video | CaptureMode::Audio);
        let length = match (self.min_secs, self.max_secs) {
            _ if !timed => String::new(),
            (Some(a), Some(b)) if a < b => format!(" · {a}–{b} s"),
            (Some(a), _) if self.max_secs.is_some() => format!(" · {a} s"),
            // Clips stop at the default length when the card sets none.
            (Some(a), None) => format!(" · {a}–{} s", crate::capture::DEFAULT_MAX_SECS),
            (None, Some(b)) => format!(" · up to {b} s"),
            _ => String::new(),
        };
        Some(format!("{kind}{length}"))
    }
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
            label_prompt: None,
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
            lands_within_secs: None,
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

/// Which team a card is played on (the Hunted / Hunter / Mixed headings).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TargetKind {
    /// No target team: the card only helps the player's own.
    #[default]
    None,
    /// Whoever holds The Box.
    Hunted,
    /// A Hunter team the player chooses.
    Hunter,
    /// Any other team the player chooses (Mixed).
    AnyTeam,
    /// Every Hunter team at once (power-ups only, e.g. *Radar*).
    AllHunters,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct TargetingSpec {
    #[serde(default)]
    pub target: TargetKind,
    /// With `[cards.verify]`: how long the target team has to get its proof approved.
    /// The countdown starts once the team has seen the notice (see `PLAN.md`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline_secs: Option<u32>,
    /// With `target = "hunted"`: the card can't be played while the Hunted's
    /// tag immunity runs, as if it were a tag.
    #[serde(default, skip_serializing_if = "is_false")]
    pub not_during_tag_immunity: bool,
    /// While this card is active on the target team, that team cannot claim
    /// The Box until the card is completed, expires, or is cleared.
    #[serde(default, skip_serializing_if = "is_false")]
    pub blocks_claim: bool,
}

/// Who an action pays or penalises, relative to the play rather than to whoever
/// holds a role when it resolves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Recipient {
    /// The team that holds, completed or played the card.
    #[serde(rename = "self")]
    SelfTeam,
    /// The team the card was played on (each one, for `all_hunters`).
    Target,
    /// Whoever holds The Box when the action runs.
    Hunted,
    /// Every Hunter team when the action runs.
    AllHunters,
}

impl Recipient {
    /// The team in words, as in "Pay $50 to the Hunted".
    pub fn describe(self) -> &'static str {
        match self {
            Self::SelfTeam => "the team",
            Self::Target => "the target",
            Self::Hunted => "the Hunted",
            Self::AllHunters => "every Hunter",
        }
    }
}

/// When an action list runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionHook {
    OnPlay,
    OnComplete,
    OnChoose,
    OnViolation,
    OnExpire,
}

impl ActionHook {
    /// Recipient used when an action leaves `to` unset. `on_complete` / `on_choose`
    /// reward the team that did the card; the others hit the target, if any.
    pub fn default_recipient(self, target: TargetKind) -> Recipient {
        match self {
            ActionHook::OnComplete | ActionHook::OnChoose => Recipient::SelfTeam,
            _ if target == TargetKind::None => Recipient::SelfTeam,
            _ => Recipient::Target,
        }
    }

    fn field(self) -> &'static str {
        match self {
            ActionHook::OnPlay => "on_play",
            ActionHook::OnComplete => "on_complete",
            ActionHook::OnChoose => "on_choose",
            ActionHook::OnViolation => "on_violation",
            ActionHook::OnExpire => "on_expire",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlayInputType {
    Direction,
    Distance,
    Location,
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

/// What a backfire picks at random beyond directions and distances.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BackfirePicks {
    /// One of the buyer's loose challenges (*Not It*).
    pub own_card: bool,
    /// Another team (*Change of Plans*).
    pub other_team: bool,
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
        /// End the curse at the first violation (default off: every bump costs).
        #[serde(default)]
        ends_on_violation: bool,
    },
    BoxDontMove {
        #[serde(default)]
        warmup_secs: u32,
        duration_secs: u32,
        #[serde(default = "default_dont_move_accel")]
        max_accel_mg: u16,
        #[serde(default = "default_dont_move_gyro")]
        max_gyro_dps: u16,
        /// End the curse at the first violation (default on).
        #[serde(default = "default_true")]
        ends_on_violation: bool,
    },
    BoxSpeedLimit {
        #[serde(default)]
        warmup_secs: u32,
        duration_secs: u32,
        max_speed_mps: f32,
        #[serde(default = "default_speed_window")]
        window_secs: u16,
        /// End the curse at the first violation (default off).
        #[serde(default)]
        ends_on_violation: bool,
    },
    /// *Projection*: the signature stays `distance_m` from the Hunted in direction `bearing_deg`.
    BoxProjection {
        duration_secs: u32,
        bearing_deg: NumberOrInput,
        distance_m: NumberOrInput,
    },
    /// *Decoy*: a false signature heads off `distance_m` in direction `bearing_deg` at
    /// `speed_mps` (default walking pace) and stays there until `duration_secs` ends.
    BoxDecoy {
        duration_secs: u32,
        bearing_deg: NumberOrInput,
        distance_m: NumberOrInput,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        speed_mps: Option<f32>,
    },
    /// *Dowsing*: the bearing from the player to the signature, live for `duration_secs`.
    Bearing {
        duration_secs: u32,
    },
    /// *Echo*: which of the sectors the Gamemaster drew on the game's map
    /// holds the signature. (Older packs give a `sectors` count, which is ignored.)
    Sector {},
    /// *Farsighted* / *Nearsighted*: whether the signature is within `radius_m` of the player.
    WithinRadius {
        radius_m: f64,
    },
    /// *Thermometer*: how hot or cold the player is, from the distance to the
    /// signature, at each press (pair with `[cards.usage]`).
    HotterColder {
        #[serde(flatten)]
        scale: HeatScale,
    },
    /// *Take-Out*: the name of the nearest `place_type` (e.g. `"restaurant"`) to the signature.
    NearestPlace {
        place_type: String,
    },
    /// *Change of Plans*: swap challenge hands with the target team.
    SwapHands {},
    /// *Not It*: the target must complete the player's challenge chosen in the
    /// `own_hand_card` play input `input`, within `targeting.deadline_secs`.
    AssignChallenge {
        input: String,
    },
    Lethargy {
        duration_secs: u32,
    },
    Stranded {
        duration_secs: u32,
        /// How long a team that crosses a road has to go back before the curse
        /// is broken, as The Box's GPS sees it. 0: the Gamemaster is the judge.
        #[serde(default, skip_serializing_if = "is_zero")]
        get_back_secs: u32,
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

/// A fixed number, or the value the player gives for a play input (`{ input = "key" }`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum NumberOrInput {
    Number(f64),
    Input { input: String },
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// The effects that set a rule the target can break, which runs the card's
/// `on_violation`. The Box reports it for its own curses. For the rest, and
/// for anything The Box missed, the Gamemaster says so.
pub const BREAKABLE: [&str; 4] = ["box_fragile", "box_dont_move", "box_speed_limit", "stranded"];

impl CardEffectSpec {
    pub fn can_be_broken(&self) -> bool {
        BREAKABLE.contains(&self.type_name())
    }

    /// Box curse effects: tied to whoever holds The Box.
    pub fn is_box_curse(&self) -> bool {
        matches!(
            self,
            CardEffectSpec::BoxFragile { .. }
                | CardEffectSpec::BoxDontMove { .. }
                | CardEffectSpec::BoxSpeedLimit { .. }
        )
    }

    pub fn type_name(&self) -> &'static str {
        match self {
            CardEffectSpec::BoxFragile { .. } => "box_fragile",
            CardEffectSpec::BoxDontMove { .. } => "box_dont_move",
            CardEffectSpec::BoxSpeedLimit { .. } => "box_speed_limit",
            CardEffectSpec::BoxProjection { .. } => "box_projection",
            CardEffectSpec::BoxDecoy { .. } => "box_decoy",
            CardEffectSpec::Bearing { .. } => "bearing",
            CardEffectSpec::Sector {} => "sector",
            CardEffectSpec::WithinRadius { .. } => "within_radius",
            CardEffectSpec::HotterColder { .. } => "hotter_colder",
            CardEffectSpec::NearestPlace { .. } => "nearest_place",
            CardEffectSpec::SwapHands {} => "swap_hands",
            CardEffectSpec::AssignChallenge { .. } => "assign_challenge",
            CardEffectSpec::Lethargy { .. } => "lethargy",
            CardEffectSpec::Stranded { .. } => "stranded",
            CardEffectSpec::ReplaceHandCardBlocker { .. } => "replace_hand_card_blocker",
            CardEffectSpec::Custom { .. } => "custom",
        }
    }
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
        to: Option<Recipient>,
        delta: i64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    AddTimeSecs {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to: Option<Recipient>,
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
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to: Option<Recipient>,
        clip: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fallback_sms: Option<String>,
    },
    SendSms {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to: Option<Recipient>,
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

impl CardActionSpec {
    /// What the action does, in words for a Gamemaster running it by hand. An
    /// unset `to` is the team that completed the card, as for rewards.
    pub fn describe(&self) -> String {
        let to = |to: Option<Recipient>| to.unwrap_or(Recipient::SelfTeam).describe();
        match self {
            Self::AddCash { to: who, delta, .. } if *delta < 0 => {
                format!("Take ${} from {}", -delta, to(*who))
            }
            Self::AddCash { to: who, delta, .. } => format!("Pay ${delta} to {}", to(*who)),
            Self::AddTimeSecs { to: who, delta, .. } => {
                let (mins, secs) = (delta.unsigned_abs() / 60, delta.unsigned_abs() % 60);
                let amount = format!("{mins}:{secs:02}");
                match *delta < 0 {
                    true => format!("Take {amount} from {}", to(*who)),
                    false => format!("Give {amount} to {}", to(*who)),
                }
            }
            Self::DrawCards { deck, count } => {
                format!("{} draws {count} {} card(s)", to(None), deck.one())
            }
            Self::GrantCurseCard { .. } => {
                format!("Give {} a {} card", to(None), one_of(CardType::is_mystery))
            }
            Self::PlaceCall { to: who, clip, .. } => format!("Call {} with \"{clip}\"", to(*who)),
            Self::SendSms { to: who, body } => format!("Text {}: \"{body}\"", to(*who)),
            Self::Custom { handler, .. } => format!("Run \"{handler}\""),
        }
    }

    /// The explicit `to` of actions that pay, penalise or message a team.
    pub fn recipient(&self) -> Option<Recipient> {
        match self {
            CardActionSpec::AddCash { to, .. }
            | CardActionSpec::AddTimeSecs { to, .. }
            | CardActionSpec::PlaceCall { to, .. }
            | CardActionSpec::SendSms { to, .. } => *to,
            _ => None,
        }
    }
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
    /// Used for optimistic concurrency checks across both hosts/tabs.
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
    /// How many cards it has of each type.
    pub kinds: BTreeMap<CardKind, usize>,
    pub template_count: usize,
    pub channel_count: usize,
    pub error_count: usize,
    pub warning_count: usize,
}

/// How many cards there are of each of the game's types, including those with
/// none.
pub fn count_kinds(cards: impl IntoIterator<Item = CardKind>) -> BTreeMap<CardKind, usize> {
    let mut counts: BTreeMap<_, _> = CardKind::all().map(|kind| (kind, 0)).collect();
    for kind in cards {
        *counts.entry(kind).or_default() += 1;
    }
    counts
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
        PackSummary {
            id: self.manifest.pack.id.clone(),
            name: self.manifest.pack.name.clone(),
            version: self.manifest.pack.version.clone(),
            author: self.manifest.pack.author.clone(),
            description: self.manifest.pack.description.clone(),
            enabled_by_default: self.manifest.pack.enabled_by_default,
            card_count: self.cards.len(),
            kinds: count_kinds(self.cards.iter().map(|c| c.kind)),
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
fn validate_regions(
    report: &mut ValidationReport,
    manifest: &PackManifest,
    tpl_key: &str,
    face: &str,
    regions: &BTreeMap<String, TextRegionDef>,
) {
    for (reg_key, reg) in regions {
        let finite_geom =
            reg.x.is_finite() && reg.y.is_finite() && reg.w.is_finite() && reg.h.is_finite();
        if !finite_geom
            || !(0.0..=100.0).contains(&reg.x)
            || !(0.0..=100.0).contains(&reg.y)
            || reg.w <= 0.0
            || reg.h <= 0.0
            || reg.x + reg.w > 100.5
            || reg.y + reg.h > 100.5
        {
            report.errors.push(format!(
                "Template '{}' {face}region '{}' bounds ({},{},{}x{}) fall outside 0..=100%",
                tpl_key, reg_key, reg.x, reg.y, reg.w, reg.h
            ));
        }
        if !is_builtin_font(&reg.font) && !manifest.fonts.contains_key(&reg.font) {
            report.errors.push(format!(
                "Template '{}' {face}region '{}' references unknown font '{}'",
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
                "Template '{}' {face}region '{}' has invalid font sizes/line_height (size_cqh={}, min_size_cqh={}, line_height={})",
                tpl_key, reg_key, reg.size_cqh, reg.min_size_cqh, reg.line_height
            ));
        }
        if !is_valid_css_color(&reg.color) {
            report.errors.push(format!(
                "Template '{}' {face}region '{}' has invalid color '{}'",
                tpl_key, reg_key, reg.color
            ));
        }
        if !(1..=1000).contains(&reg.weight) {
            report.errors.push(format!(
                "Template '{}' {face}region '{}' has invalid weight '{}' (must be 1..=1000)",
                tpl_key, reg_key, reg.weight
            ));
        }
    }
}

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
        let mut images = vec![("front_image", &tpl.front_image), ("back_image", &tpl.back_image)];
        if let Some(details) = &tpl.details {
            images.push(("details image", &details.image));
        }
        for (what, image) in images {
            if !existing_assets.contains(image) {
                report.errors.push(format!(
                    "Template '{tpl_key}' references missing {what} '{image}'"
                ));
            } else if !is_image_asset_ext(image) {
                report.errors.push(format!(
                    "Template '{tpl_key}' {what} '{image}' must be an image (.svg, .png, .jpg, .jpeg, .webp)"
                ));
            }
        }
        if parse_aspect_ratio(&tpl.aspect_ratio).is_none() {
            report.errors.push(format!(
                "Template '{}' has invalid aspect_ratio '{}' (expected e.g. \"5:7\")",
                tpl_key, tpl.aspect_ratio
            ));
        }
        validate_regions(&mut report, manifest, tpl_key, "", &tpl.regions);
        if let Some(details) = &tpl.details {
            validate_regions(&mut report, manifest, tpl_key, "details ", &details.regions);
            if !details.regions.contains_key(DETAILS_LIST_REGION) {
                report.warnings.push(format!(
                    "Template '{tpl_key}' details face has no '{DETAILS_LIST_REGION}' region, so checkpoints still show on a plain panel"
                ));
            }
        }
    }

    // Validate cards
    validate_categories(cards, &mut report);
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
        validate_card_kind_fields(card, &mut report);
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
            match effective_channels.get(ch) {
                None => report.errors.push(format!(
                    "Card '{}' references unknown {} channel '{}'",
                    card.id,
                    one_of(|t| t.channels),
                    ch
                )),
                Some(def)
                    if card.kind.channels
                        && !def.clears_on_handoff
                        && card.effects.iter().any(CardEffectSpec::is_box_curse) =>
                {
                    report.warnings.push(format!(
                        "{} '{}' restricts The Box but channel '{}' doesn't clear on handoff, so the next Hunted would inherit it (set clears_on_handoff = true on the channel)",
                        card.kind.name, card.id, ch
                    ))
                }
                Some(_) => {}
            }
        } else if card.kind.channels {
            report.warnings.push(format!(
                "{} '{}' has no channel set (will not be grouped by any {} channel)",
                card.kind.name,
                card.id,
                card.kind.one()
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
            let pattern = vspec.pattern.as_deref().map(str::trim).filter(|p| !p.is_empty());
            let problem = match (has_pick, pattern) {
                (false, None) => Some(crate::rules::PatternError::Empty),
                (_, Some(p)) => crate::rules::Pattern::parse(p).err(),
                (true, None) => None,
            };
            if let Some(problem) = problem {
                report
                    .errors
                    .push(format!("Card '{}' var '{}' {problem}", card.id, vkey));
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

        validate_effects(card, &mut report);
        validate_actions(card, &mut report);
    }

    report
}

/// Rules for fields that only apply to some kinds of card, plus targeting and deadlines.
/// A category is printed on its cards, so one spelled two ways reads as two.
/// The first card's spelling is the one the rest are held to.
fn validate_categories(cards: &[CardDef], report: &mut ValidationReport) {
    let mut spellings = BTreeMap::new();
    for card in cards {
        let category = card.category.trim();
        if category.is_empty() {
            continue;
        }
        let first = *spellings.entry(category.to_lowercase()).or_insert(category);
        if first != category {
            report.warnings.push(format!(
                "Card '{}' has category '{category}', which differs from '{first}' only in case",
                card.id
            ));
        }
    }
}

fn validate_card_kind_fields(card: &CardDef, report: &mut ValidationReport) {
    let id = &card.id;
    if let Some(r) = card.rarity {
        if !(1..=100).contains(&r) {
            report.errors.push(format!("Card '{id}' rarity {r} must be in 1..=100"));
        }
    }
    let kind = card.kind;
    let (name, many) = (&kind.name, kind.many());
    // Fields the card's type has no use for.
    let only = |like: fn(&CardType) -> bool| format!("only applies to {}", those(like));
    if card.standing && kind.can_stand {
        validate_standing(card, report);
    } else if kind.is_mystery() {
        if card.rarity.is_none() {
            report.errors.push(format!(
                "{name} '{id}' needs a rarity (1..=100) for the {name} Shop"
            ));
        }
        // A backfire makes the caster's choices at random, so a choice
        // that can't be random keeps the card out of backfires.
        if card.can_backfire && card.backfire_picks().is_none() {
            report.warnings.push(format!(
                "{name} '{id}' can't backfire: a backfire can't pick its text, map location or unlimited distance at random. Set can_backfire = false to say so."
            ));
        }
    } else {
        if card.rarity.is_some() {
            report
                .warnings
                .push(format!("Card '{id}': rarity {}", only(CardType::is_mystery)));
        }
        if !card.can_backfire {
            report
                .warnings
                .push(format!("Card '{id}': can_backfire {}", only(CardType::is_mystery)));
        }
    }
    if card.channel.is_some() && !kind.channels {
        report
            .warnings
            .push(format!("Card '{id}': channel {}", only(|t| t.channels)));
    }
    if card.standing && !kind.can_stand {
        report
            .errors
            .push(format!("Card '{id}': standing {}", only(|t| t.can_stand)));
    }
    if kind.by_role && card.used_by.is_none() {
        report.errors.push(format!(
            "{name} '{id}' must set used_by = \"hunter\", \"hunted\" or \"any\""
        ));
    }
    if !kind.runs_out() && card.copies != 1 {
        report.warnings.push(format!(
            "{name} '{id}': copies has no effect because {many} never run out"
        ));
    }
    if !kind.by_role && card.used_by.is_some() {
        report
            .warnings
            .push(format!("Card '{id}': used_by {}", only(|t| t.by_role)));
    }
    if !kind.is_sold() && card.economy.as_ref().is_some_and(|e| e.cost_cash.is_some()) {
        let elsewhere = CardKind::first(CardType::is_mystery)
            .map(|t| format!(" ({} are bought through the {} Shop)", t.many(), t.name))
            .unwrap_or_default();
        report.warnings.push(format!(
            "Card '{id}': cost_cash {}{elsewhere}",
            only(CardType::is_sold)
        ));
    }

    // Who the card is played on.
    match (kind.target, &card.targeting) {
        (TargetRule::Never, Some(_)) => report.errors.push(format!(
            "{name} '{id}' can't have [cards.targeting]: {many} aren't played on a team"
        )),
        (TargetRule::Required, None) => report.errors.push(format!(
            "{name} '{id}' needs [cards.targeting] target = \"hunted\", \"hunter\" or \"any_team\""
        )),
        (TargetRule::Required, Some(t)) if matches!(t.target, TargetKind::None | TargetKind::AllHunters) => {
            report.errors.push(format!(
                "{name} '{id}' target must be \"hunted\", \"hunter\" or \"any_team\""
            ))
        }
        _ => {}
    }

    // A target that must prove something gets a deadline, unless blocking claims
    // is its enforcement instead.
    let deadline = card.targeting.as_ref().and_then(|t| t.deadline_secs);
    if deadline == Some(0) {
        report
            .errors
            .push(format!("Card '{id}' targeting.deadline_secs must be > 0"));
    }
    if card.asks_target_for_proof() {
        if card.target() == TargetKind::None {
            report.errors.push(format!(
                "Card '{id}' asks for proof but has no target team to give it (set targeting.target)"
            ));
        }
        if deadline.is_none() && (!card.blocks_claim() || card.assigns_challenge()) {
            report.errors.push(format!(
                "Card '{id}' asks the target team for proof, so it needs targeting.deadline_secs (or targeting.blocks_claim)"
            ));
        }
    } else if deadline.is_some() && card.proof_to_play() {
        report.errors.push(format!(
            "Card '{id}' has targeting.deadline_secs, but a standing card's proof comes from the player and has no deadline"
        ));
    } else if deadline.is_some() && kind.is_played() {
        report.errors.push(format!(
            "Card '{id}' has targeting.deadline_secs but nothing for the target to prove (add [cards.verify])"
        ));
    }
    if card.blocks_claim() && card.assigns_challenge() {
        report.errors.push(format!(
            "Card '{id}': targeting.blocks_claim can't be used with assign_challenge"
        ));
    } else if card.blocks_claim() && !card.asks_target_for_proof() {
        report.warnings.push(format!(
            "Card '{id}': blocks_claim only applies to cards that ask a target team for proof"
        ));
    }
    for (scope, v) in card
        .verify
        .iter()
        .map(|v| ("verify".to_string(), v))
        .chain(card.checkpoints.iter().map(|cp| (format!("checkpoint '{}'", cp.id), &cp.verify)))
    {
        if let Some(GpsRuleSpec::ChosenPoint { input, .. }) = &v.gps_rule {
            if !kind.is_played() {
                report.errors.push(format!(
                    "Card '{id}' {scope}: ChosenPoint {} ({many} have no play_inputs)",
                    only(CardType::is_played)
                ));
            } else {
                let has_loc = card
                    .play_inputs
                    .iter()
                    .any(|p| p.key == *input && p.input_type == PlayInputType::Location);
                if !has_loc {
                    report.errors.push(format!(
                        "Card '{id}' {scope}: gps_rule input '{input}' needs a play_inputs entry of type \"location\""
                    ));
                }
            }
        }
    }

    // Fields that only some cards use.
    let lands = card.verify.as_ref().and_then(|v| v.lands_within_secs);
    if lands == Some(0) {
        report
            .errors
            .push(format!("Card '{id}' verify.lands_within_secs must be > 0"));
    }
    let stray_lands = (lands.is_some() && !card.proof_to_play())
        || card.checkpoints.iter().any(|c| c.verify.lands_within_secs.is_some());
    if stray_lands {
        report.warnings.push(format!(
            "Card '{id}': lands_within_secs only applies to the proof of a standing card"
        ));
    }
    if card.targeting.as_ref().is_some_and(|t| t.not_during_tag_immunity) && card.target() != TargetKind::Hunted {
        report.warnings.push(format!(
            "Card '{id}': not_during_tag_immunity only applies to cards that target the Hunted"
        ));
    }
    match card.play_verb.as_deref().map(str::trim) {
        Some(_) if !kind.is_played() => report
            .warnings
            .push(format!("Card '{id}': play_verb {}", only(CardType::is_played))),
        Some("") => report
            .warnings
            .push(format!("Card '{id}': play_verb is blank, so its swipe says \"Play\"")),
        _ => {}
    }
}

/// A standing card lives in every hand, so the shop's fields don't apply, and its proof is the player's own.
fn validate_standing(card: &CardDef, report: &mut ValidationReport) {
    let id = &card.id;
    let mut ignored = |field: &str| {
        report.warnings.push(format!(
            "Standing card '{id}': {field} has no effect because every team holds the card all game"
        ))
    };
    if card.rarity.is_some() {
        ignored("rarity");
    }
    if card.copies != 1 {
        ignored("copies");
    }
    if !card.can_backfire {
        ignored("can_backfire");
    }
    if card.usage.is_some() {
        report.errors.push(format!(
            "Standing card '{id}' can't have [cards.usage]: it's played as often as its channel allows"
        ));
    }
    if !card.play_inputs.is_empty() {
        report.errors.push(format!(
            "Standing card '{id}' can't ask for play inputs: it's played by sending its proof"
        ));
    }
    if !card.vars.is_empty() {
        report.errors.push(format!(
            "Standing card '{id}' can't have vars: it's dealt once and played all game"
        ));
    }
    // The proof flow can't ask whom to play it on, or for more than one proof.
    if card.target() != TargetKind::Hunted {
        report.errors.push(format!(
            "Standing card '{id}' must target the Hunted (targeting.target = \"hunted\"): sending its proof can't choose a team"
        ));
    }
    if !card.checkpoints.is_empty() {
        report.errors.push(format!(
            "Standing card '{id}' can't have checkpoints: it's played by sending the one proof in [cards.verify]"
        ));
    }
    if card.verify.is_none() {
        report.errors.push(format!(
            "Standing card '{id}' needs [cards.verify]: it's played by sending that proof"
        ));
    }
    if card.effects.is_empty() && card.on_play.is_empty() {
        report.errors.push(format!(
            "Standing card '{id}' needs effects or on_play actions to put on the Hunted once its proof is approved"
        ));
    }
    let pays = card.economy.as_ref().is_some_and(|e| e.reward_cash != 0 || e.reward_time_secs != 0);
    if pays || !card.on_complete.is_empty() || card.verify.as_ref().is_some_and(|v| v.choice.is_some()) {
        report.errors.push(format!(
            "Standing card '{id}' can't have a reward, on_complete actions or a verify choice: approving its proof plays it, and pays nothing"
        ));
    }
}

/// Played, a card does what its effects, its proof and its `on_play` say; with
/// none of them it's spent for nothing.
pub const DOES_NOTHING: &str = "does nothing when played";

fn validate_effects(card: &CardDef, report: &mut ValidationReport) {
    let id = &card.id;
    let target = card.target();
    let inert = card.kind.is_played()
        && card.effects.is_empty()
        && card.verify.is_none()
        && card.checkpoints.is_empty()
        && card.on_play.is_empty();
    if inert {
        report.warnings.push(format!(
            "Card '{id}' {DOES_NOTHING}: give it an effect, proof to send or an on_play action"
        ));
    }
    let single_target = matches!(
        target,
        TargetKind::Hunted | TargetKind::Hunter | TargetKind::AnyTeam
    );
    for eff in &card.effects {
        let name = eff.type_name();
        if !card.kind.is_played() {
            report.errors.push(format!(
                "{} '{id}' can't have effects ({name}); put rewards in on_complete",
                card.kind.name
            ));
            continue;
        }
        let positive_duration = |report: &mut ValidationReport, secs: u32| {
            if secs == 0 {
                report
                    .errors
                    .push(format!("Card '{id}' {name} duration_secs must be > 0"));
            }
        };
        match eff {
            CardEffectSpec::BoxFragile { duration_secs, .. }
            | CardEffectSpec::BoxDontMove { duration_secs, .. } => {
                positive_duration(report, *duration_secs);
            }
            CardEffectSpec::BoxSpeedLimit {
                duration_secs,
                max_speed_mps,
                window_secs,
                ..
            } => {
                positive_duration(report, *duration_secs);
                if !max_speed_mps.is_finite() || *max_speed_mps <= 0.0 {
                    report.errors.push(format!(
                        "Card '{id}' box_speed_limit max_speed_mps must be finite and > 0"
                    ));
                }
                if *window_secs == 0 {
                    report.errors.push(format!(
                        "Card '{id}' box_speed_limit window_secs must be > 0"
                    ));
                }
            }
            CardEffectSpec::BoxProjection {
                duration_secs,
                bearing_deg,
                distance_m,
            } => {
                positive_duration(report, *duration_secs);
                check_bearing(card, report, name, bearing_deg);
                check_distance(card, report, name, distance_m);
            }
            CardEffectSpec::BoxDecoy {
                duration_secs,
                bearing_deg,
                distance_m,
                speed_mps,
            } => {
                positive_duration(report, *duration_secs);
                check_bearing(card, report, name, bearing_deg);
                check_distance(card, report, name, distance_m);
                if speed_mps.is_some_and(|s| !s.is_finite() || s <= 0.0) {
                    report.errors.push(format!(
                        "Card '{id}' box_decoy speed_mps must be finite and > 0"
                    ));
                }
            }
            CardEffectSpec::Bearing { duration_secs }
            | CardEffectSpec::Lethargy { duration_secs }
            | CardEffectSpec::Stranded { duration_secs, .. } => {
                positive_duration(report, *duration_secs);
            }
            CardEffectSpec::WithinRadius { radius_m } => {
                if !radius_m.is_finite() || *radius_m <= 0.0 {
                    report.errors.push(format!(
                        "Card '{id}' within_radius radius_m must be finite and > 0"
                    ));
                }
            }
            CardEffectSpec::NearestPlace { place_type } => {
                if place_type.trim().is_empty() {
                    report.errors.push(format!(
                        "Card '{id}' nearest_place needs a place_type (e.g. \"restaurant\")"
                    ));
                }
            }
            CardEffectSpec::AssignChallenge { input } => {
                let ok = card
                    .play_inputs
                    .iter()
                    .any(|i| i.key == *input && i.input_type == PlayInputType::OwnHandCard);
                if !ok {
                    report.errors.push(format!(
                        "Card '{id}' assign_challenge input '{input}' must be an own_hand_card play input"
                    ));
                }
            }
            CardEffectSpec::ReplaceHandCardBlocker { remove_cost_cash } => {
                if *remove_cost_cash < 0 {
                    report.errors.push(format!(
                        "Card '{id}' replace_hand_card_blocker remove_cost_cash must be >= 0"
                    ));
                }
            }
            CardEffectSpec::Custom { handler, .. } => {
                if handler.trim().is_empty() {
                    report
                        .errors
                        .push(format!("Card '{id}' custom effect needs a handler"));
                }
            }
            CardEffectSpec::HotterColder { scale } => {
                if !scale.is_valid() {
                    report.errors.push(format!(
                        "Card '{id}' hotter_colder hottest_m must be > 0 and less than coldest_m, and vary_pct at most 100"
                    ));
                }
            }
            CardEffectSpec::SwapHands {} | CardEffectSpec::Sector {} => {}
        }

        // Effects that only make sense for one side or need one target team.
        if eff.is_box_curse() && !(card.kind.hostile && target == TargetKind::Hunted) {
            report.errors.push(format!(
                "Card '{id}' {name} needs The Box, so it must be a {} with targeting.target = \"hunted\"",
                one_of(|t| t.hostile)
            ));
        }
        let moves_signature = matches!(
            eff,
            CardEffectSpec::BoxProjection { .. } | CardEffectSpec::BoxDecoy { .. }
        );
        if moves_signature && card.used_by != Some(UsedBy::Hunted) {
            report.warnings.push(format!(
                "Card '{id}' {name} moves the Hunted's signature; set used_by = \"hunted\""
            ));
        }
        let reads_signature = matches!(
            eff,
            CardEffectSpec::Bearing { .. }
                | CardEffectSpec::Sector {}
                | CardEffectSpec::WithinRadius { .. }
                | CardEffectSpec::HotterColder { .. }
                | CardEffectSpec::NearestPlace { .. }
        );
        if reads_signature && !card.kind.is_helpful() {
            report.warnings.push(format!(
                "Card '{id}' {name} is a {} effect but the card is a {}",
                one_of(CardType::is_helpful),
                card.kind.name
            ));
        }
        let needs_single_target = matches!(
            eff,
            CardEffectSpec::SwapHands {}
                | CardEffectSpec::AssignChallenge { .. }
                | CardEffectSpec::ReplaceHandCardBlocker { .. }
        );
        if needs_single_target && !single_target {
            report.errors.push(format!(
                "Card '{id}' {name} needs one target team (hunted, hunter or any_team)"
            ));
        }
    }
}

fn check_bearing(card: &CardDef, report: &mut ValidationReport, effect: &str, v: &NumberOrInput) {
    match v {
        NumberOrInput::Number(n) => {
            if !n.is_finite() || !(0.0..360.0).contains(n) {
                report.errors.push(format!(
                    "Card '{}' {effect} bearing_deg ({n}) must be in 0..360",
                    card.id
                ));
            }
        }
        NumberOrInput::Input { input } => {
            check_input_ref(card, report, effect, "bearing_deg", input, PlayInputType::Direction)
        }
    }
}

fn check_distance(card: &CardDef, report: &mut ValidationReport, effect: &str, v: &NumberOrInput) {
    match v {
        NumberOrInput::Number(n) => {
            if !n.is_finite() || *n <= 0.0 {
                report.errors.push(format!(
                    "Card '{}' {effect} distance_m ({n}) must be finite and > 0",
                    card.id
                ));
            }
        }
        NumberOrInput::Input { input } => {
            check_input_ref(card, report, effect, "distance_m", input, PlayInputType::Distance)
        }
    }
}

fn check_input_ref(
    card: &CardDef,
    report: &mut ValidationReport,
    effect: &str,
    field: &str,
    key: &str,
    want: PlayInputType,
) {
    match card.play_inputs.iter().find(|i| i.key == key) {
        None => report.errors.push(format!(
            "Card '{}' {effect} {field} uses play input '{key}', which isn't defined",
            card.id
        )),
        Some(i) if i.input_type != want => report.errors.push(format!(
            "Card '{}' {effect} {field} uses play input '{key}', which must be a {want:?} input",
            card.id
        )),
        Some(_) => {}
    }
}

fn validate_actions(card: &CardDef, report: &mut ValidationReport) {
    let id = &card.id;
    let target = card.target();
    let deadline = card.targeting.as_ref().and_then(|t| t.deadline_secs);

    let mut lists: Vec<(ActionHook, &[CardActionSpec])> = vec![
        (ActionHook::OnPlay, &card.on_play),
        (ActionHook::OnComplete, &card.on_complete),
        (ActionHook::OnViolation, &card.on_violation),
        (ActionHook::OnExpire, &card.on_expire),
    ];
    let verifies = card
        .verify
        .iter()
        .chain(card.checkpoints.iter().map(|cp| &cp.verify));
    for v in verifies {
        if let Some(ch) = &v.choice {
            for opt in &ch.options {
                lists.push((ActionHook::OnChoose, &opt.on_choose));
            }
        }
    }

    if !card.kind.is_played() {
        for (hook, list) in &lists {
            if !list.is_empty()
                && matches!(
                    hook,
                    ActionHook::OnPlay | ActionHook::OnViolation | ActionHook::OnExpire
                )
            {
                report.warnings.push(format!(
                    "{} '{id}' {} never runs: {} aren't played on a team",
                    card.kind.name,
                    hook.field(),
                    card.kind.many()
                ));
            }
        }
    }
    if !card.on_expire.is_empty() && deadline.is_none() && card.kind.is_played() {
        report.warnings.push(format!(
            "Card '{id}' on_expire only runs when a deadline passes, but the card has no targeting.deadline_secs"
        ));
    }
    if !card.on_violation.is_empty() && !card.effects.iter().any(CardEffectSpec::can_be_broken) {
        report.warnings.push(format!(
            "Card '{id}' on_violation only runs for a Box curse or stranded, but the card has neither"
        ));
    }

    for (hook, list) in lists {
        let field = hook.field();
        for action in list {
            if action.recipient() == Some(Recipient::Target) && target == TargetKind::None {
                report.errors.push(format!(
                    "Card '{id}' {field}: to = \"target\" but the card has no target team"
                ));
            }
            match action {
                CardActionSpec::AddCash { delta, .. } | CardActionSpec::AddTimeSecs { delta, .. } => {
                    if *delta == 0 {
                        report
                            .warnings
                            .push(format!("Card '{id}' {field} has an action with delta = 0"));
                    }
                }
                CardActionSpec::DrawCards { deck, count } => {
                    if *count == 0 {
                        report
                            .errors
                            .push(format!("Card '{id}' {field} draw_cards count must be >= 1"));
                    }
                    if !deck.runs_out() {
                        report.errors.push(format!(
                            "Card '{id}' {field} draw_cards can't use the {} deck: {} {}",
                            deck.one(),
                            deck.many(),
                            if deck.is_sold() { "are bought, not drawn" } else { "never run out, so they have none" }
                        ));
                    }
                }
                CardActionSpec::GrantCurseCard {
                    rarity_min,
                    rarity_max,
                    ..
                } => {
                    if CardKind::first(CardType::is_mystery).is_none() {
                        report.errors.push(format!(
                            "Card '{id}' {field} grant_curse_card needs a card type that's bought unseen, and this game has none"
                        ));
                    }
                    let in_range = |r: &Option<u8>| r.is_none_or(|r| (1..=100).contains(&r));
                    if !in_range(rarity_min) || !in_range(rarity_max) {
                        report.errors.push(format!(
                            "Card '{id}' {field} grant_curse_card rarity bounds must be in 1..=100"
                        ));
                    }
                    if let (Some(lo), Some(hi)) = (rarity_min, rarity_max) {
                        if lo > hi {
                            report.errors.push(format!(
                                "Card '{id}' {field} grant_curse_card rarity_min ({lo}) > rarity_max ({hi})"
                            ));
                        }
                    }
                }
                CardActionSpec::PlaceCall { clip, .. } => {
                    if clip.trim().is_empty() {
                        report
                            .errors
                            .push(format!("Card '{id}' {field} place_call needs a clip"));
                    }
                }
                CardActionSpec::SendSms { body, .. } => {
                    if body.trim().is_empty() {
                        report
                            .errors
                            .push(format!("Card '{id}' {field} send_sms needs a body"));
                    }
                }
                CardActionSpec::Custom { handler, .. } => {
                    if handler.trim().is_empty() {
                        report
                            .errors
                            .push(format!("Card '{id}' {field} custom action needs a handler"));
                    }
                }
            }
        }
    }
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
            GpsRuleSpec::Relative { radius_m, .. } | GpsRuleSpec::ChosenPoint { radius_m, .. } => {
                if !radius_m.is_finite() || *radius_m <= 0.0 {
                    report.errors.push(format!(
                        "Card '{}' {scope}: gps_rule radius_m ({radius_m}) must be finite and > 0",
                        card_id
                    ));
                }
            }
        }
    }
    if v.gps_rule.is_some() && v.capture != CaptureMode::Gps && !v.require_gps {
        report.errors.push(format!(
            "Card '{}' {scope}: gps_rule needs a GPS fix with the evidence (require_gps = true)",
            card_id
        ));
    }
    // With no gps_rule, auto_gps accepts any fresh fix (e.g. *Radar*), so it needs one.
    if v.reviewer == ReviewerMode::AutoGps && v.capture != CaptureMode::Gps && !v.require_gps {
        report.errors.push(format!(
            "Card '{}' {scope}: reviewer = \"auto_gps\" needs a GPS fix (capture = \"gps\" or require_gps = true)",
            card_id
        ));
    }
    if let Some(max) = v.max_secs.filter(|max| *max > crate::capture::MAX_CLIP_SECS) {
        report.errors.push(format!(
            "{ctx}: max_secs ({max}) is over the {} s limit for a clip",
            crate::capture::MAX_CLIP_SECS
        ));
    }
    // The phone stops a clip at max_secs, or the default when it's unset.
    if let Some(min) = v.min_secs {
        let max = v.max_secs.unwrap_or(crate::capture::DEFAULT_MAX_SECS);
        if min > max {
            report.errors.push(format!(
                "Card '{}' {scope}: min_secs ({min}) > max_secs ({max})",
                card_id
            ));
        }
    }
    if let Some(prompt) = &v.label_prompt {
        if !matches!(v.capture, CaptureMode::Photo | CaptureMode::Video | CaptureMode::Audio) {
            report.errors.push(format!(
                "Card '{}' {scope}: label_prompt needs a photo, video or audio capture",
                card_id
            ));
        }
        if prompt.trim().is_empty() {
            report.errors.push(format!("Card '{}' {scope}: label_prompt is empty", card_id));
        }
    }
    // Only the Decision Model or the Gamemaster can pick an option.
    if v.choice.is_some() && matches!(v.reviewer, ReviewerMode::Honor | ReviewerMode::AutoGps) {
        report.errors.push(format!(
            "Card '{}' {scope}: a choice needs reviewer = \"ai_with_gm_fallback\" or \"gm_only\"",
            card_id
        ));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evidence_summary_names_the_capture_and_its_length() {
        use CaptureMode::{Audio, Gps, Photo, Video};
        let cases = [
            (Photo, Some(3), None, Some("Photo")),
            (Video, Some(3), Some(10), Some("Video · 3–10 s")),
            (Video, Some(5), Some(5), Some("Video · 5 s")),
            (Audio, Some(4), None, Some("Audio · 4–60 s")),
            (Video, None, Some(8), Some("Video · up to 8 s")),
            (Gps, None, None, Some("Location")),
            (CaptureMode::None, None, None, None),
        ];
        for (capture, min_secs, max_secs, expected) in cases {
            let spec = VerifySpec {
                capture,
                min_secs,
                max_secs,
                ..VerifySpec::default()
            };
            assert_eq!(spec.evidence_summary().as_deref(), expected);
        }
    }

    #[test]
    fn a_single_verify_is_the_default_checkpoint() {
        let mut card: CardDef = serde_json::from_value(serde_json::json!({
            "id": "c", "kind": "challenge", "template": "t", "title": "C", "body": "",
            "verify": { "capture": "video", "reviewer": "gm_only" },
        }))
        .unwrap();
        assert_eq!(card.verify_step("default").map(|v| v.capture), Some(CaptureMode::Video));
        assert_eq!(card.verify_step("other"), None);
        card.checkpoints = vec![CheckpointDef {
            id: "pier".into(),
            label: "Pier".into(),
            reward_cash: None,
            verify: VerifySpec::default(),
        }];
        // With checkpoints, the card's own verify is not a step.
        assert_eq!(card.verify_step("default"), None);
        assert_eq!(card.verify_step("pier").map(|v| v.capture), Some(CaptureMode::Photo));
    }

    #[test]
    fn clips_are_capped_at_two_minutes() {
        let errors = |max_secs| {
            let spec = VerifySpec {
                capture: CaptureMode::Video,
                reviewer: ReviewerMode::GmOnly,
                max_secs: Some(max_secs),
                ..VerifySpec::default()
            };
            let mut report = ValidationReport::default();
            validate_verify("clip", "verify", &spec, &mut report);
            report.errors
        };
        assert!(errors(120).is_empty());
        assert_eq!(
            errors(121),
            ["Card 'clip' verify: max_secs (121) is over the 120 s limit for a clip"]
        );
    }

    #[test]
    fn a_standing_card_is_played_by_its_proof_and_has_no_shop_fields() {
        let check = |extra: serde_json::Value| {
            let mut card = serde_json::json!({
                "id": "tag", "kind": "curse", "template": "t", "title": "Photo Tag", "body": "",
                "standing": true, "play_verb": "Tag", "channel": "box_movement",
                "targeting": {"target": "hunted", "not_during_tag_immunity": true},
                "verify": {"capture": "photo", "require_gps": true, "lands_within_secs": 120,
                    "gps_rule": {"kind": "within_box_m", "radius_m": 150.0}},
                "effects": [{"type": "box_dont_move", "duration_secs": 60}],
            });
            card.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            let card: CardDef = serde_json::from_value(card).unwrap();
            let mut report = ValidationReport::default();
            validate_card_kind_fields(&card, &mut report);
            (card, report)
        };
        let (card, report) = check(serde_json::json!({}));
        assert!(report.errors.is_empty() && report.warnings.is_empty(), "{report:?}");
        assert!(card.proof_to_play() && !card.asks_target_for_proof() && card.waits_out_tag_immunity());
        assert!(!card.backfire_eligible(TeamRole::Hunted));
        assert_eq!((card.stock_summary().as_str(), card.verb()), ("Always in hand", "Tag"));

        // Any proof will do, and the card says what lands.
        let (_, report) = check(serde_json::json!({"verify": {"capture": "video", "lands_within_secs": 60}}));
        assert!(report.errors.is_empty() && report.warnings.is_empty(), "{report:?}");
        let (_, report) = check(serde_json::json!({"effects": [],
            "on_play": [{"type": "add_cash", "to": "hunted", "delta": -50}]}));
        assert!(report.errors.is_empty(), "{report:?}");

        let (_, report) = check(serde_json::json!({"rarity": 40, "copies": 3}));
        assert_eq!(report.warnings.len(), 2, "{report:?}");
        let (_, report) = check(serde_json::json!({"targeting": {"target": "hunter"}}));
        assert_eq!(report.errors, [
            "Standing card 'tag' must target the Hunted (targeting.target = \"hunted\"): sending its proof can't choose a team"
        ]);
        let (_, report) = check(serde_json::json!({"targeting": {"target": "hunted", "deadline_secs": 60}}));
        assert!(report.errors[0].contains("a standing card's proof comes from the player"), "{report:?}");
        let (_, report) = check(serde_json::json!({"verify": null}));
        assert_eq!(report.errors, ["Standing card 'tag' needs [cards.verify]: it's played by sending that proof"]);
        let (_, report) = check(serde_json::json!({"effects": []}));
        assert!(report.errors[0].contains("needs effects or on_play actions"), "{report:?}");
        let (_, report) = check(serde_json::json!({"kind": "powerup", "used_by": "hunter"}));
        assert!(report.errors.contains(&"Card 'tag': standing only applies to curses".to_string()), "{report:?}");
        for pays in [serde_json::json!({"on_complete": [{"type": "add_cash", "delta": 20}]}),
            serde_json::json!({"economy": {"reward_cash": 50}})] {
            let (_, report) = check(pays);
            assert!(report.errors.iter().any(|e| e.contains("pays nothing")), "{report:?}");
        }

        // The new fields mean nothing on cards they don't fit.
        let (_, report) = check(serde_json::json!({"verify": {"capture": "photo", "lands_within_secs": 0}}));
        assert_eq!(report.errors, ["Card 'tag' verify.lands_within_secs must be > 0"]);
        let (_, report) = check(serde_json::json!({"standing": false, "rarity": 40,
            "targeting": {"target": "hunter", "not_during_tag_immunity": true, "deadline_secs": 60}}));
        assert_eq!(report.warnings, [
            "Card 'tag': lands_within_secs only applies to the proof of a standing card",
            "Card 'tag': not_during_tag_immunity only applies to cards that target the Hunted",
        ]);
        let (_, report) = check(serde_json::json!({"play_verb": " "}));
        assert_eq!(report.warnings, ["Card 'tag': play_verb is blank, so its swipe says \"Play\""]);
    }

    #[test]
    fn a_category_keeps_one_spelling() {
        let cards: Vec<CardDef> = [("a", "Get to Work"), ("b", "Tourist"), ("c", "Get to work"), ("d", "Get to Work")]
            .into_iter()
            .map(|(id, category)| {
                serde_json::from_value(serde_json::json!({
                    "id": id, "kind": "challenge", "template": "t", "title": "C", "body": "", "category": category,
                }))
                .unwrap()
            })
            .collect();
        let mut report = ValidationReport::default();
        validate_categories(&cards, &mut report);
        assert_eq!(
            report.warnings,
            ["Card 'c' has category 'Get to work', which differs from 'Get to Work' only in case"]
        );
    }

    #[test]
    fn chosen_location_and_claim_blocking_rules_validate() {
        let valid: CardDef = serde_json::from_value(serde_json::json!({
            "id": "voodoo",
            "kind": "curse",
            "category": "Hunter",
            "template": "curse",
            "title": "Voodoo Doll",
            "body": "Go to the chosen spot before claiming The Box.",
            "rarity": 85,
            "can_backfire": false,
            "targeting": { "target": "hunter", "blocks_claim": true },
            "play_inputs": [{ "key": "spot", "label": "Target location", "type": "location" }],
            "verify": {
                "capture": "gps",
                "reviewer": "auto_gps",
                "gps_rule": { "input": "spot", "radius_m": 30.0 }
            }
        }))
        .unwrap();
        let mut report = ValidationReport::default();
        validate_card_kind_fields(&valid, &mut report);
        assert!(report.errors.is_empty() && report.warnings.is_empty(), "{report:?}");
        assert!(valid.blocks_claim());
        assert!(valid.backfire_picks().is_none());

        // ChosenPoint referencing a missing/non-location input is an error.
        let bad_input: CardDef = serde_json::from_value(serde_json::json!({
            "id": "bad-spot",
            "kind": "curse",
            "category": "Hunter",
            "template": "curse",
            "title": "Bad Spot",
            "body": "",
            "rarity": 50,
            "targeting": { "target": "hunter", "blocks_claim": true },
            "play_inputs": [{ "key": "spot", "label": "Dir", "type": "direction" }],
            "verify": {
                "capture": "gps",
                "reviewer": "auto_gps",
                "gps_rule": { "input": "spot", "radius_m": 30.0 }
            }
        }))
        .unwrap();
        let mut report = ValidationReport::default();
        validate_card_kind_fields(&bad_input, &mut report);
        assert!(
            report.errors.iter().any(|e| e.contains("type \"location\"")),
            "{report:?}"
        );

        // blocks_claim without verify warns.
        let no_proof: CardDef = serde_json::from_value(serde_json::json!({
            "id": "no-proof",
            "kind": "curse",
            "category": "Hunter",
            "template": "curse",
            "title": "No Proof",
            "body": "",
            "rarity": 50,
            "targeting": { "target": "hunter", "blocks_claim": true }
        }))
        .unwrap();
        let mut report = ValidationReport::default();
        validate_card_kind_fields(&no_proof, &mut report);
        assert!(
            report.warnings.iter().any(|w| w.contains("blocks_claim")),
            "{report:?}"
        );

        // assign_challenge cannot combine with blocks_claim (and still needs deadline_secs).
        let assign_block: CardDef = serde_json::from_value(serde_json::json!({
            "id": "not-it-block",
            "kind": "curse",
            "category": "Mixed",
            "template": "curse",
            "title": "Not It",
            "body": "",
            "rarity": 50,
            "targeting": { "target": "any_team", "blocks_claim": true },
            "play_inputs": [{ "key": "card", "label": "Card", "type": "own_hand_card" }],
            "effects": [{ "type": "assign_challenge", "input": "card" }]
        }))
        .unwrap();
        let mut report = ValidationReport::default();
        validate_card_kind_fields(&assign_block, &mut report);
        assert!(
            report.errors.iter().any(|e| e.contains("assign_challenge"))
                && report.errors.iter().any(|e| e.contains("deadline_secs")),
            "{report:?}"
        );

        // Challenges cannot use ChosenPoint even if a location play_input is present.
        let challenge_chosen: CardDef = serde_json::from_value(serde_json::json!({
            "id": "chal-spot",
            "kind": "challenge",
            "category": "Test",
            "template": "t",
            "title": "Spot",
            "body": "",
            "play_inputs": [{ "key": "spot", "label": "Spot", "type": "location" }],
            "verify": {
                "capture": "gps",
                "reviewer": "auto_gps",
                "gps_rule": { "input": "spot", "radius_m": 30.0 }
            }
        }))
        .unwrap();
        let mut report = ValidationReport::default();
        validate_card_kind_fields(&challenge_chosen, &mut report);
        assert!(
            report.errors.iter().any(|e| e.contains("ChosenPoint only applies")),
            "{report:?}"
        );
    }
}
