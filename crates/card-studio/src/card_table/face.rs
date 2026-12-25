//! The allowlist for hands and shop offers. Never serialize CardDef, verifier
//! instructions, draw pools or action payloads into a player response.
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{
    card_view::interpolate_vars,
    rules::{CardGrant, Payout, PayoutError},
    schema::{
        CameraFacing, CaptureMode, CardActionSpec, CardDef, CardEffectSpec, CardKind,
        EvidenceShareMode, PlayInputSpec, PlayInputType, TargetKind, VerifySpec,
        SINGLE_STEP_CHECKPOINT,
    },
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CardFace {
    pub pack_id: String,
    pub(super) card: PlayerCard,
}

impl CardFace {
    pub fn new(pack_id: String, card: CardDef, vars: BTreeMap<String, String>) -> Self {
        Self {
            pack_id,
            card: PlayerCard::resolve(card, &vars),
        }
    }

    pub fn card(&self) -> &PlayerCard {
        &self.card
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlayerCard {
    pub kind: CardKind,
    pub category: String,
    pub channel: Option<String>,
    pub template: String,
    pub front_image: Option<String>,
    pub back_image: Option<String>,
    pub title: String,
    pub body: String,
    pub badge: Option<String>,
    pub hide_regions: Vec<String>,
    pub rarity: Option<u8>,
    pub checkpoints: Vec<PlayerCheckpoint>,
    /// The single verify step of a card without checkpoints, under the
    /// `"default"` key. `None` when the card asks for no proof.
    #[serde(default)]
    pub proof: Option<PlayerCheckpoint>,
    /// What playing a curse or power-up asks of the player. `None` for a
    /// challenge.
    #[serde(default)]
    pub play: Option<PlayShape>,
    /// A card every team holds all game, played by sending its `proof`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub standing: bool,
}

/// What a play asks for, so the table can ask it after the swipe.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlayShape {
    pub target: TargetKind,
    /// The player picks the team it lands on.
    pub chooses_team: bool,
    /// It measures from the player's own location.
    pub reads_position: bool,
    /// It points the way with the phone's compass, which some phones have to
    /// ask about first.
    #[serde(default)]
    pub compass: bool,
    pub inputs: Vec<PlayInputSpec>,
    /// The word the swipe-up cue uses, such as "Play" or "Tag".
    pub verb: String,
}

impl PlayShape {
    /// Whether it sends one of the team's own challenges off with it.
    pub fn hands_over(&self) -> bool {
        self.inputs.iter().any(|i| i.input_type == PlayInputType::OwnHandCard)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlayerCheckpoint {
    pub id: String,
    pub label: String,
    pub capture: CaptureMode,
    /// Whether a location fix goes with the evidence.
    #[serde(default)]
    pub require_gps: bool,
    /// What the team types to go with a photo or clip, if anything.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label_prompt: Option<String>,
    pub evidence: Option<String>,
    pub reward: String,
}

impl PlayerCheckpoint {
    /// What the evidence needs beyond being a photo or a clip, which its icon
    /// says: "rear camera", "3–10 s".
    pub fn needs(&self) -> Option<&str> {
        self.evidence.as_deref()?.split_once(" · ").map(|(_, needs)| needs)
    }
}

impl From<CardDef> for PlayerCard {
    fn from(card: CardDef) -> Self {
        Self::resolve(card, &BTreeMap::new())
    }
}

impl PlayerCard {
    fn resolve(card: CardDef, vars: &BTreeMap<String, String>) -> Self {
        let text = |s: &str| interpolate_vars(s, vars);
        let checkpoints = card
            .checkpoints
            .iter()
            .map(|step| PlayerCheckpoint {
                id: step.id.clone(),
                label: text(&step.label),
                capture: step.verify.capture,
                require_gps: needs_fix(&step.verify),
                label_prompt: step.verify.label_prompt.as_deref().map(text),
                evidence: proof(&step.verify),
                reward: rewards(Some(&step.verify), |option| {
                    card.checkpoint_payout(&step.id, option)
                }),
            })
            .collect();
        let single = card
            .verify
            .as_ref()
            .filter(|_| card.checkpoints.is_empty())
            .map(|verify| PlayerCheckpoint {
                id: SINGLE_STEP_CHECKPOINT.into(),
                label: "Proof".into(),
                capture: verify.capture,
                require_gps: needs_fix(verify),
                label_prompt: verify.label_prompt.as_deref().map(text),
                evidence: proof(verify),
                reward: rewards(Some(verify), |option| card.completion_payout(option)),
            });
        let play = (card.kind != CardKind::Challenge).then(|| PlayShape {
            target: card.target(),
            chooses_team: card.chooses_team(),
            reads_position: card.reads_position(),
            compass: card.effects.iter().any(|e| matches!(e, CardEffectSpec::Bearing { .. })),
            verb: card.verb().to_string(),
            inputs: card
                .play_inputs
                .iter()
                .map(|input| PlayInputSpec {
                    label: text(&input.label),
                    ..input.clone()
                })
                .collect(),
        });
        Self {
            badge: card.display_badge().map(|s| text(&s)),
            kind: card.kind,
            category: text(&card.category),
            channel: card.channel,
            template: card.template,
            front_image: card.front_image,
            back_image: card.back_image,
            title: text(&card.title),
            body: text(&card.body),
            hide_regions: card.hide_regions,
            rarity: card.rarity,
            checkpoints,
            proof: single,
            play,
            standing: card.standing,
        }
    }
}

fn needs_fix(verify: &VerifySpec) -> bool {
    verify.require_gps || verify.capture == CaptureMode::Gps
}

fn proof(verify: &VerifySpec) -> Option<String> {
    let mut parts = vec![verify.evidence_summary()?];
    match verify.camera_facing {
        CameraFacing::Environment => parts.push("rear camera".into()),
        CameraFacing::User => parts.push("selfie camera".into()),
        CameraFacing::Any => {}
    }
    if verify.audio == Some(true) {
        parts.push("with sound".into());
    }
    if verify.require_gps && verify.capture != CaptureMode::Gps {
        parts.push("GPS required".into());
    }
    match verify.share_evidence_with {
        EvidenceShareMode::Caster => parts.push("shared with the team that played it".into()),
        EvidenceShareMode::AllHunters => parts.push("shared with all Hunters".into()),
        EvidenceShareMode::None => {}
    }
    Some(parts.join(" · "))
}

// Show possible payouts without revealing which verifier answers earn them.
fn rewards(
    verify: Option<&VerifySpec>,
    payout: impl Fn(Option<&str>) -> Result<Payout, PayoutError>,
) -> String {
    if let Some(choice) = verify.and_then(|v| v.choice.as_ref()) {
        let mut options = Vec::new();
        for option in choice.options.iter().filter(|o| !o.reject) {
            if let Ok(value) = payout(Some(&option.id)) {
                let label = payout_text(&value);
                if !options.contains(&label) {
                    options.push(label);
                }
            }
        }
        options.join(" or ")
    } else {
        payout(None).map(|p| payout_text(&p)).unwrap_or_default()
    }
}

pub fn payout_text(value: &Payout) -> String {
    let mut parts = Vec::new();
    if value.cash != 0 {
        parts.push(format!("${}", value.cash));
    }
    if value.time_secs != 0 {
        parts.push(format!("{:+} s", value.time_secs));
    }
    for grant in &value.grants {
        parts.push(match *grant {
            CardGrant::Draw { deck, count } => {
                let name = match deck {
                    CardKind::Challenge => "challenge",
                    CardKind::Curse => "curse",
                    CardKind::Powerup => "power-up",
                };
                format!("{count} {name} card{}", if count == 1 { "" } else { "s" })
            }
            CardGrant::Curse {
                risk_free,
                rarity_min,
                rarity_max,
            } => {
                let mut label = if risk_free {
                    "1 risk-free curse"
                } else {
                    "1 curse with backfire risk"
                }
                .to_owned();
                if rarity_min.is_some() || rarity_max.is_some() {
                    label.push_str(&format!(
                        " (R{}–{})",
                        rarity_min.unwrap_or(1),
                        rarity_max.unwrap_or(100)
                    ));
                }
                label
            }
        });
    }
    parts.extend(value.deferred.iter().filter_map(public_action));
    parts.join(" + ")
}

fn public_action(action: &CardActionSpec) -> Option<String> {
    use CardActionSpec::*;
    match action {
        AddCash { .. } | AddTimeSecs { .. } | DrawCards { .. } | GrantCurseCard { .. } => {
            Some(action.describe())
        }
        PlaceCall { .. } | SendSms { .. } | Custom { .. } => None,
    }
}

/// Also used in the live GM effect feed.
pub fn effect_details(card: &CardDef) -> Vec<String> {
    use CardEffectSpec::*;
    let mut lines = Vec::new();
    for effect in &card.effects {
        let movement = |warmup, duration, ends: bool| {
            let end = if ends {
                "Ends on the first violation"
            } else {
                "Each violation counts"
            };
            format!("{warmup} s warning · {duration} s active · {end}")
        };
        match *effect {
            BoxFragile {
                warmup_secs,
                duration_secs,
                max_accel_mg,
                max_gyro_dps,
                ends_on_violation,
            }
            | BoxDontMove {
                warmup_secs,
                duration_secs,
                max_accel_mg,
                max_gyro_dps,
                ends_on_violation,
            } => {
                lines.push(movement(warmup_secs, duration_secs, ends_on_violation));
                if max_accel_mg > 0 {
                    lines.push(format!("Acceleration limit · {max_accel_mg} mg"));
                }
                if max_gyro_dps > 0 {
                    lines.push(format!("Rotation limit · {max_gyro_dps}°/s"));
                }
            }
            BoxSpeedLimit {
                warmup_secs,
                duration_secs,
                max_speed_mps,
                window_secs,
                ends_on_violation,
            } => {
                lines.push(movement(warmup_secs, duration_secs, ends_on_violation));
                lines.push(format!(
                    "Speed limit · {max_speed_mps} m/s over {window_secs} s"
                ));
            }
            ReplaceHandCardBlocker { remove_cost_cash } => {
                lines.push(format!("Pay ${remove_cost_cash} to remove"))
            }
            BoxProjection { duration_secs, .. }
            | BoxDecoy { duration_secs, .. }
            | Bearing { duration_secs }
            | Lethargy { duration_secs }
            | Stranded { duration_secs, .. } => lines.push(format!("Duration · {duration_secs} s")),
            _ => {}
        }
    }
    for (label, actions) in [
        ("On play", &card.on_play),
        ("On violation", &card.on_violation),
        ("On expiry", &card.on_expire),
    ] {
        for action in actions.iter().filter_map(public_action) {
            lines.push(format!("{label} · {action}"));
        }
    }
    lines
}
