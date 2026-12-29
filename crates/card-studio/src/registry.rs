//! What each effect, action and play input type looks like to an editor: a label, a
//! one-line summary, the card types it belongs on, its typed fields and a starting
//! value. Card Studio draws its forms from these tables instead of asking for JSON.
//!
//! Every variant of [`CardEffectSpec`], [`CardActionSpec`] and [`PlayInputType`] needs a
//! row here. The tests fail until a new variant has one, and they check that every
//! row's starting value round-trips through JSON and TOML.

use serde::Serialize;
use serde_json::Value;

use crate::{
    card_type::{CardKind, CardType},
    gps::HeatScale,
    schema::{CardActionSpec, CardDef, CardEffectSpec, NumberOrInput, PlayInputSpec, PlayInputType},
};

/// The editor widget for one field.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FieldKind {
    /// Whole seconds.
    Secs,
    /// A whole number in `min..=max`.
    Int { min: i64, max: i64 },
    /// A decimal number of at least `min`.
    Float { min: f64 },
    Bool,
    Text { placeholder: &'static str },
    LongText,
    /// A fixed number in `min..=max`, or `{ input = "key" }` to use the value a player
    /// gives for a play input of type `input`.
    NumberOrInput {
        input: PlayInputType,
        min: f64,
        max: f64,
    },
    /// The key of a play input of this type.
    InputRef(PlayInputType),
    /// An action's `to`. Left unset, the hook's default recipient is used.
    Recipient,
    /// A deck that cards can be drawn from.
    Deck,
    /// Free-form handler parameters: a JSON object with no `null` (TOML has none).
    Params,
}

#[derive(Debug)]
pub struct FieldDef {
    pub key: &'static str,
    pub label: &'static str,
    pub help: &'static str,
    pub kind: FieldKind,
    /// Optional fields are left out of the card when blank.
    pub optional: bool,
}

#[derive(Debug)]
pub struct EntryDef {
    /// The `type` value in TOML.
    pub type_name: &'static str,
    pub label: &'static str,
    pub summary: &'static str,
    /// Whether it belongs on cards of a type.
    pub fits: fn(&CardType) -> bool,
    pub fields: &'static [FieldDef],
    /// A valid starting value, as the card's JSON.
    pub default: fn() -> Value,
}

impl EntryDef {
    pub fn field(&self, key: &str) -> Option<&'static FieldDef> {
        self.fields.iter().find(|f| f.key == key)
    }
}

pub fn find(entries: &'static [EntryDef], type_name: &str) -> Option<&'static EntryDef> {
    entries.iter().find(|e| e.type_name == type_name)
}

/// The `type` of a serialized effect, action or play input.
pub fn type_of(value: &Value) -> &str {
    value.get("type").and_then(Value::as_str).unwrap_or_default()
}

fn json(v: impl Serialize) -> Value {
    serde_json::to_value(v).expect("registry defaults serialize")
}

const fn field(key: &'static str, label: &'static str, help: &'static str, kind: FieldKind) -> FieldDef {
    FieldDef {
        key,
        label,
        help,
        kind,
        optional: false,
    }
}

const fn optional(key: &'static str, label: &'static str, help: &'static str, kind: FieldKind) -> FieldDef {
    FieldDef {
        key,
        label,
        help,
        kind,
        optional: true,
    }
}

const U16_MAX: i64 = u16::MAX as i64;
/// Played on a team, against it.
const HOSTILE: fn(&CardType) -> bool = |t| t.hostile;
/// Played for the good of the team that has it.
const HELPFUL: fn(&CardType) -> bool = CardType::is_helpful;
const PLAYED: fn(&CardType) -> bool = CardType::is_played;
const ANY: fn(&CardType) -> bool = |_| true;

const WARMUP: FieldDef = field(
    "warmup_secs",
    "Warm-up (seconds)",
    "Grace time before the curse starts watching The Box.",
    FieldKind::Secs,
);
const DURATION: FieldDef = field(
    "duration_secs",
    "Duration (seconds)",
    "How long the effect lasts.",
    FieldKind::Secs,
);
const ACCEL: FieldDef = field(
    "max_accel_mg",
    "Bump limit (mg)",
    "Acceleration at or above this counts as a violation. 1000 mg is 1 g; 0 turns the check off.",
    FieldKind::Int { min: 0, max: U16_MAX },
);
const GYRO: FieldDef = field(
    "max_gyro_dps",
    "Turn limit (°/s)",
    "Rotation at or above this counts as a violation; 0 turns the check off.",
    FieldKind::Int { min: 0, max: U16_MAX },
);
const ENDS_ON_VIOLATION: FieldDef = field(
    "ends_on_violation",
    "End at the first violation",
    "Off: every violation runs the violation actions until the curse ends.",
    FieldKind::Bool,
);
const BEARING: FieldDef = field(
    "bearing_deg",
    "Direction (°)",
    "0 is north, 90 is east.",
    FieldKind::NumberOrInput {
        input: PlayInputType::Direction,
        min: 0.0,
        max: 359.9,
    },
);
const DISTANCE: FieldDef = field(
    "distance_m",
    "Distance (m)",
    "How far from the Hunted's real position.",
    FieldKind::NumberOrInput {
        input: PlayInputType::Distance,
        min: 1.0,
        max: 100_000.0,
    },
);
const HANDLER: FieldDef = field(
    "handler",
    "Handler",
    "Name of the custom handler to call.",
    FieldKind::Text {
        placeholder: "my_handler",
    },
);
const PARAMS: FieldDef = optional(
    "params",
    "Parameters (JSON object)",
    "Passed to the handler as-is.",
    FieldKind::Params,
);
const TO: FieldDef = optional(
    "to",
    "Goes to",
    "Leave on the default unless the action should reach someone else.",
    FieldKind::Recipient,
);
const REASON: FieldDef = optional(
    "reason",
    "Reason (optional)",
    "Shown in the game log.",
    FieldKind::Text {
        placeholder: "Fragile Box shock violation",
    },
);

/// `[[cards.effects]]`: what a played card does while it is active.
pub static EFFECTS: &[EntryDef] = &[
    EntryDef {
        type_name: "box_fragile",
        label: "Fragile Box",
        summary: "Sharp bumps to The Box count as violations.",
        fits: HOSTILE,
        fields: &[WARMUP, DURATION, ACCEL, GYRO, ENDS_ON_VIOLATION],
        default: || {
            json(CardEffectSpec::BoxFragile {
                warmup_secs: 15,
                duration_secs: 300,
                max_accel_mg: 1200,
                max_gyro_dps: 0,
                ends_on_violation: false,
            })
        },
    },
    EntryDef {
        type_name: "box_dont_move",
        label: "Don't Move",
        summary: "The Box must stay still.",
        fits: HOSTILE,
        fields: &[WARMUP, DURATION, ACCEL, GYRO, ENDS_ON_VIOLATION],
        default: || {
            json(CardEffectSpec::BoxDontMove {
                warmup_secs: 15,
                duration_secs: 120,
                max_accel_mg: 250,
                max_gyro_dps: 45,
                ends_on_violation: true,
            })
        },
    },
    EntryDef {
        type_name: "box_speed_limit",
        label: "Speed limit",
        summary: "The Box must stay under a speed.",
        fits: HOSTILE,
        fields: &[
            WARMUP,
            DURATION,
            field(
                "max_speed_mps",
                "Speed limit (m/s)",
                "Walking pace is about 1.4 m/s.",
                FieldKind::Float { min: 0.1 },
            ),
            field(
                "window_secs",
                "Averaging window (seconds)",
                "Speed is averaged over this long.",
                FieldKind::Int { min: 1, max: U16_MAX },
            ),
            ENDS_ON_VIOLATION,
        ],
        default: || {
            json(CardEffectSpec::BoxSpeedLimit {
                warmup_secs: 15,
                duration_secs: 600,
                max_speed_mps: 1.5,
                window_secs: 15,
                ends_on_violation: false,
            })
        },
    },
    EntryDef {
        type_name: "box_projection",
        label: "Projection",
        summary: "The signature Hunters see stays a set distance and direction from the Hunted.",
        fits: HELPFUL,
        fields: &[DURATION, BEARING, DISTANCE],
        default: || {
            json(CardEffectSpec::BoxProjection {
                duration_secs: 600,
                bearing_deg: NumberOrInput::Number(0.0),
                distance_m: NumberOrInput::Number(300.0),
            })
        },
    },
    EntryDef {
        type_name: "box_decoy",
        label: "Decoy",
        summary: "A false signature walks off and waits there.",
        fits: HELPFUL,
        fields: &[
            DURATION,
            BEARING,
            DISTANCE,
            optional(
                "speed_mps",
                "Speed (m/s)",
                "Leave blank for walking pace.",
                FieldKind::Float { min: 0.1 },
            ),
        ],
        default: || {
            json(CardEffectSpec::BoxDecoy {
                duration_secs: 600,
                bearing_deg: NumberOrInput::Number(0.0),
                distance_m: NumberOrInput::Number(300.0),
                speed_mps: None,
            })
        },
    },
    EntryDef {
        type_name: "bearing",
        label: "Dowsing (bearing)",
        summary: "Shows the bearing from the player to the signature.",
        fits: HELPFUL,
        fields: &[DURATION],
        default: || json(CardEffectSpec::Bearing { duration_secs: 60 }),
    },
    EntryDef {
        type_name: "sector",
        label: "Echo (sector)",
        summary: "Names the sector of the game's map that holds the signature. The Gamemaster draws the sectors on the game's Setup tab.",
        fits: HELPFUL,
        fields: &[],
        default: || json(CardEffectSpec::Sector {}),
    },
    EntryDef {
        type_name: "within_radius",
        label: "Within radius",
        summary: "Tells the player whether the signature is within a radius of them.",
        fits: HELPFUL,
        fields: &[field(
            "radius_m",
            "Radius (m)",
            "",
            FieldKind::Float { min: 1.0 },
        )],
        default: || json(CardEffectSpec::WithinRadius { radius_m: 500.0 }),
    },
    EntryDef {
        type_name: "hotter_colder",
        label: "Hotter / colder",
        summary: "How hot or cold the player is, in eight steps from really cold to on fire. Give the card usage charges.",
        fits: HELPFUL,
        fields: &[
            field(
                "hottest_m",
                "On fire within (m)",
                "",
                FieldKind::Float { min: 1.0 },
            ),
            field(
                "coldest_m",
                "Really cold beyond (m)",
                "The other steps are spread between the two.",
                FieldKind::Float { min: 1.0 },
            ),
            field(
                "vary_pct",
                "Vary by up to (%)",
                "Each card played moves both distances by a random share up to this, so a word doesn't give away an exact distance. 0 keeps them fixed.",
                FieldKind::Int { min: 0, max: 100 },
            ),
        ],
        default: || json(CardEffectSpec::HotterColder { scale: HeatScale::default() }),
    },
    EntryDef {
        type_name: "nearest_place",
        label: "Nearest place",
        summary: "Names the nearest place of a type to the signature.",
        fits: HELPFUL,
        fields: &[field(
            "place_type",
            "Place type",
            "",
            FieldKind::Text {
                placeholder: "restaurant",
            },
        )],
        default: || {
            json(CardEffectSpec::NearestPlace {
                place_type: "restaurant".to_string(),
            })
        },
    },
    EntryDef {
        type_name: "swap_hands",
        label: "Swap hands",
        summary: "Swap challenge hands with the target team.",
        fits: PLAYED,
        fields: &[],
        default: || json(CardEffectSpec::SwapHands {}),
    },
    EntryDef {
        type_name: "assign_challenge",
        label: "Assign a challenge",
        summary: "The target must complete a challenge the player picks from their hand, before the deadline.",
        fits: PLAYED,
        fields: &[field(
            "input",
            "Challenge picked by",
            "A hand-card play input; the player picks the card when they play this one.",
            FieldKind::InputRef(PlayInputType::OwnHandCard),
        )],
        default: || {
            json(CardEffectSpec::AssignChallenge {
                input: "challenge".to_string(),
            })
        },
    },
    EntryDef {
        type_name: "lethargy",
        label: "Lethargy",
        summary: "The target can't use power-ups.",
        fits: PLAYED,
        fields: &[DURATION],
        default: || json(CardEffectSpec::Lethargy { duration_secs: 300 }),
    },
    EntryDef {
        type_name: "stranded",
        label: "Stranded",
        summary: "The target can't cross a road.",
        fits: PLAYED,
        fields: &[
            DURATION,
            field(
                "get_back_secs",
                "Time to get back (seconds)",
                "If its GPS says they crossed, The Box beeps for this long before the curse is broken. 0 leaves it to the Gamemaster.",
                FieldKind::Int { min: 0, max: 300 },
            ),
        ],
        default: || json(CardEffectSpec::Stranded { duration_secs: 300, get_back_secs: 30 }),
    },
    EntryDef {
        type_name: "replace_hand_card_blocker",
        label: "Hand blocker",
        summary: "Takes up a hand slot until the team pays to discard it.",
        fits: PLAYED,
        fields: &[field(
            "remove_cost_cash",
            "Cost to discard ($)",
            "",
            FieldKind::Int { min: 0, max: i64::MAX },
        )],
        default: || {
            json(CardEffectSpec::ReplaceHandCardBlocker {
                remove_cost_cash: 50,
            })
        },
    },
    EntryDef {
        type_name: "custom",
        label: "Custom handler",
        summary: "Calls a custom handler with your parameters.",
        fits: PLAYED,
        fields: &[HANDLER, PARAMS],
        default: || {
            json(CardEffectSpec::Custom {
                handler: String::new(),
                params: Default::default(),
            })
        },
    },
];

/// `[[cards.on_*]]` lists: one-off things that happen at a moment in the card's life.
pub static ACTIONS: &[EntryDef] = &[
    EntryDef {
        type_name: "add_cash",
        label: "Add cash",
        summary: "Pays or fines a team.",
        fits: ANY,
        fields: &[
            TO,
            field(
                "delta",
                "Amount ($)",
                "Negative takes cash away.",
                FieldKind::Int { min: i64::MIN, max: i64::MAX },
            ),
            REASON,
        ],
        default: || {
            json(CardActionSpec::AddCash {
                to: None,
                delta: 50,
                reason: None,
            })
        },
    },
    EntryDef {
        type_name: "add_time_secs",
        label: "Add time",
        summary: "Adds or removes score time.",
        fits: ANY,
        fields: &[
            TO,
            field(
                "delta",
                "Seconds",
                "Negative is a time penalty.",
                FieldKind::Int { min: i64::MIN, max: i64::MAX },
            ),
            REASON,
        ],
        default: || {
            json(CardActionSpec::AddTimeSecs {
                to: None,
                delta: -120,
                reason: None,
            })
        },
    },
    EntryDef {
        type_name: "draw_cards",
        label: "Draw cards",
        summary: "Deals cards from a deck to the team.",
        fits: ANY,
        fields: &[
            field("deck", "Deck", "", FieldKind::Deck),
            field("count", "How many", "", FieldKind::Int { min: 1, max: U16_MAX }),
        ],
        default: || {
            json(CardActionSpec::DrawCards {
                deck: CardKind::first_or_any(CardType::is_drawn),
                count: 1,
            })
        },
    },
    EntryDef {
        type_name: "grant_curse_card",
        label: "Grant a curse card",
        summary: "Gives the team a curse card to play.",
        fits: ANY,
        fields: &[
            field(
                "risk_free",
                "Risk-free",
                "On: the granted curse can't backfire on the team. Off: it backfires as often as one bought at the minimum spend.",
                FieldKind::Bool,
            ),
            optional(
                "rarity_min",
                "Lowest rarity",
                "1 to 100. Blank for no limit.",
                FieldKind::Int { min: 1, max: 100 },
            ),
            optional(
                "rarity_max",
                "Highest rarity",
                "1 to 100. Blank for no limit.",
                FieldKind::Int { min: 1, max: 100 },
            ),
        ],
        default: || {
            json(CardActionSpec::GrantCurseCard {
                risk_free: true,
                rarity_min: None,
                rarity_max: None,
            })
        },
    },
    EntryDef {
        type_name: "place_call",
        label: "Phone call",
        summary: "Rings the team and plays an audio clip.",
        fits: ANY,
        fields: &[
            TO,
            field(
                "clip",
                "Audio clip",
                "File name in the server's audio folder.",
                FieldKind::Text {
                    placeholder: "alert_tone.wav",
                },
            ),
            optional(
                "fallback_sms",
                "Text if the call fails (optional)",
                "",
                FieldKind::LongText,
            ),
        ],
        default: || {
            json(CardActionSpec::PlaceCall {
                to: None,
                clip: "alert_tone.wav".to_string(),
                fallback_sms: None,
            })
        },
    },
    EntryDef {
        type_name: "send_sms",
        label: "Text message",
        summary: "Sends the team a text.",
        fits: ANY,
        fields: &[TO, field("body", "Message", "", FieldKind::LongText)],
        default: || {
            json(CardActionSpec::SendSms {
                to: None,
                body: String::new(),
            })
        },
    },
    EntryDef {
        type_name: "custom",
        label: "Custom handler",
        summary: "Calls a custom handler with your parameters.",
        fits: ANY,
        fields: &[HANDLER, PARAMS],
        default: || {
            json(CardActionSpec::Custom {
                handler: String::new(),
                params: Default::default(),
            })
        },
    },
];

const INPUT_KEY: FieldDef = field(
    "key",
    "Key",
    "Effects refer to the input by this name.",
    FieldKind::Text { placeholder: "key" },
);
const INPUT_LABEL: FieldDef = field(
    "label",
    "Label",
    "What the player is asked.",
    FieldKind::Text { placeholder: "" },
);

fn play_input(key: &str, label: &str, input_type: PlayInputType) -> Value {
    json(PlayInputSpec {
        key: key.to_string(),
        label: label.to_string(),
        input_type,
        min: None,
        max: None,
    })
}

/// `[[cards.play_inputs]]`: what the player chooses when they play the card.
pub static PLAY_INPUTS: &[EntryDef] = &[
    EntryDef {
        type_name: "direction",
        label: "Direction",
        summary: "A compass bearing.",
        fits: PLAYED,
        fields: &[INPUT_KEY, INPUT_LABEL],
        default: || play_input("bearing_deg", "Direction", PlayInputType::Direction),
    },
    EntryDef {
        type_name: "distance",
        label: "Distance",
        summary: "A distance in metres.",
        fits: PLAYED,
        fields: &[
            INPUT_KEY,
            INPUT_LABEL,
            optional("min", "Minimum (m)", "", FieldKind::Float { min: 0.0 }),
            optional("max", "Maximum (m)", "", FieldKind::Float { min: 0.0 }),
        ],
        default: || play_input("distance_m", "Distance (m)", PlayInputType::Distance),
    },
    EntryDef {
        type_name: "location",
        label: "Map location",
        summary: "A spot on the map inside the game's sectors.",
        fits: PLAYED,
        fields: &[INPUT_KEY, INPUT_LABEL],
        default: || play_input("spot", "Target location", PlayInputType::Location),
    },
    EntryDef {
        type_name: "target_team",
        label: "Team",
        summary: "A team the player picks.",
        fits: PLAYED,
        fields: &[INPUT_KEY, INPUT_LABEL],
        default: || play_input("team", "Team", PlayInputType::TargetTeam),
    },
    EntryDef {
        type_name: "own_hand_card",
        label: "Card from hand",
        summary: "A card from the player's own hand.",
        fits: PLAYED,
        fields: &[INPUT_KEY, INPUT_LABEL],
        default: || play_input("challenge", "Challenge to assign", PlayInputType::OwnHandCard),
    },
    EntryDef {
        type_name: "text",
        label: "Text",
        summary: "Free text.",
        fits: PLAYED,
        fields: &[INPUT_KEY, INPUT_LABEL],
        default: || play_input("note", "Note", PlayInputType::Text),
    },
];

/// The registry row name of a play input type (its `type` in TOML).
pub fn play_input_type_name(t: PlayInputType) -> &'static str {
    match t {
        PlayInputType::Direction => "direction",
        PlayInputType::Distance => "distance",
        PlayInputType::Location => "location",
        PlayInputType::TargetTeam => "target_team",
        PlayInputType::OwnHandCard => "own_hand_card",
        PlayInputType::Text => "text",
    }
}

/// A new play input of type `t` whose key doesn't clash with `existing`.
pub fn new_play_input(t: PlayInputType, existing: &[PlayInputSpec]) -> PlayInputSpec {
    let mut spec: PlayInputSpec = find(PLAY_INPUTS, play_input_type_name(t))
        .and_then(|e| serde_json::from_value((e.default)()).ok())
        .expect("every play input type has a registry row");
    let base = spec.key.clone();
    let mut n = 2;
    while existing.iter().any(|i| i.key == spec.key) {
        spec.key = format!("{base}_{n}");
        n += 1;
    }
    spec
}

/// The first `null` inside a JSON value, as a dotted path. TOML can't store `null`.
pub fn find_null(value: &Value, path: &str) -> Option<String> {
    match value {
        Value::Null => Some(path.to_string()),
        Value::Array(items) => items
            .iter()
            .enumerate()
            .find_map(|(i, v)| find_null(v, &format!("{path}[{i}]"))),
        Value::Object(map) => map
            .iter()
            .find_map(|(k, v)| find_null(v, &format!("{path}.{k}"))),
        _ => None,
    }
}

/// A `null` in a card's custom handler parameters, which TOML can't store, as a message.
pub fn null_param(card: &CardDef) -> Option<String> {
    let effects = card.effects.iter().filter_map(|e| match e {
        CardEffectSpec::Custom { params, .. } => Some(("effects", params)),
        _ => None,
    });
    let actions = [
        ("on_play", &card.on_play),
        ("on_complete", &card.on_complete),
        ("on_violation", &card.on_violation),
        ("on_expire", &card.on_expire),
    ]
    .into_iter()
    .flat_map(|(hook, list)| {
        list.iter().filter_map(move |a| match a {
            CardActionSpec::Custom { params, .. } => Some((hook, params)),
            _ => None,
        })
    });
    effects.chain(actions).find_map(|(list, params)| {
        params.iter().find_map(|(k, v)| {
            find_null(v, &format!("params.{k}")).map(|path| {
                format!(
                    "Card '{}' {list}: {path} is null. TOML has no null; remove it or give it a value.",
                    card.id
                )
            })
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::Recipient;

    /// One of each variant. The `match` stops compiling when a variant is added, as a
    /// reminder to give it a registry row.
    fn every_effect() -> Vec<&'static str> {
        let all = EFFECTS
            .iter()
            .map(|e| serde_json::from_value::<CardEffectSpec>((e.default)()).unwrap());
        all.map(|e| match e {
            CardEffectSpec::BoxFragile { .. }
            | CardEffectSpec::BoxDontMove { .. }
            | CardEffectSpec::BoxSpeedLimit { .. }
            | CardEffectSpec::BoxProjection { .. }
            | CardEffectSpec::BoxDecoy { .. }
            | CardEffectSpec::Bearing { .. }
            | CardEffectSpec::Sector {}
            | CardEffectSpec::WithinRadius { .. }
            | CardEffectSpec::HotterColder { .. }
            | CardEffectSpec::NearestPlace { .. }
            | CardEffectSpec::SwapHands {}
            | CardEffectSpec::AssignChallenge { .. }
            | CardEffectSpec::Lethargy { .. }
            | CardEffectSpec::Stranded { .. }
            | CardEffectSpec::ReplaceHandCardBlocker { .. }
            | CardEffectSpec::Custom { .. } => e.type_name(),
        })
        .collect()
    }

    #[test]
    fn every_effect_variant_has_one_row() {
        let names = every_effect();
        // 16 variants: update with the match above.
        assert_eq!(names.len(), 16);
        for (row, name) in EFFECTS.iter().zip(&names) {
            assert_eq!(row.type_name, *name, "row type_name must match its default");
        }
        let mut sorted = names.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), names.len(), "duplicate effect rows");
    }

    #[test]
    fn every_action_variant_has_one_row() {
        let names: Vec<&str> = ACTIONS
            .iter()
            .map(|row| {
                let a: CardActionSpec = serde_json::from_value((row.default)()).unwrap();
                let name = match a {
                    CardActionSpec::AddCash { .. } => "add_cash",
                    CardActionSpec::AddTimeSecs { .. } => "add_time_secs",
                    CardActionSpec::DrawCards { .. } => "draw_cards",
                    CardActionSpec::GrantCurseCard { .. } => "grant_curse_card",
                    CardActionSpec::PlaceCall { .. } => "place_call",
                    CardActionSpec::SendSms { .. } => "send_sms",
                    CardActionSpec::Custom { .. } => "custom",
                };
                assert_eq!(row.type_name, name);
                name
            })
            .collect();
        assert_eq!(names.len(), 7);
    }

    #[test]
    fn every_play_input_type_has_one_row() {
        for t in [
            PlayInputType::Direction,
            PlayInputType::Distance,
            PlayInputType::Location,
            PlayInputType::TargetTeam,
            PlayInputType::OwnHandCard,
            PlayInputType::Text,
        ] {
            let row = find(PLAY_INPUTS, play_input_type_name(t)).unwrap();
            let spec: PlayInputSpec = serde_json::from_value((row.default)()).unwrap();
            assert_eq!(spec.input_type, t);
        }
        assert_eq!(PLAY_INPUTS.len(), 6);
    }

    #[test]
    fn fields_match_the_schema() {
        for row in EFFECTS.iter().chain(ACTIONS).chain(PLAY_INPUTS) {
            let default = (row.default)();
            let obj = default.as_object().unwrap();
            for f in row.fields {
                assert!(
                    f.optional || obj.contains_key(f.key),
                    "{}.{} is required but missing from the default",
                    row.type_name,
                    f.key
                );
            }
            for key in obj.keys().filter(|k| *k != "type") {
                assert!(
                    row.field(key).is_some(),
                    "{}.{key} has no editor field",
                    row.type_name
                );
            }
        }
    }

    #[test]
    fn recipient_values_cover_the_enum() {
        for r in [
            Recipient::SelfTeam,
            Recipient::Target,
            Recipient::Hunted,
            Recipient::AllHunters,
        ] {
            assert!(json(r).is_string());
        }
    }

    #[test]
    fn new_play_input_keys_are_unique() {
        let first = new_play_input(PlayInputType::Direction, &[]);
        let second = new_play_input(PlayInputType::Direction, &[first.clone()]);
        assert_eq!(first.key, "bearing_deg");
        assert_eq!(second.key, "bearing_deg_2");
    }

    #[test]
    fn find_null_reports_the_path() {
        let v = serde_json::json!({"a": [1, {"b": null}]});
        assert_eq!(find_null(&v, "params").as_deref(), Some("params.a[1].b"));
        assert_eq!(find_null(&serde_json::json!({"a": 1}), "params"), None);
    }

    #[cfg(feature = "ssr")]
    #[test]
    fn defaults_round_trip_through_toml() {
        use crate::schema::{CardsFile, TargetingSpec, TargetKind};
        let mut card: CardDef = serde_json::from_value(serde_json::json!({
            "id": "x", "kind": "powerup", "category": "c", "template": "t",
            "title": "T", "body": "B"
        }))
        .unwrap();
        card.targeting = Some(TargetingSpec {
            target: TargetKind::Hunted,
            deadline_secs: Some(60),
            ..TargetingSpec::default()
        });
        card.effects = EFFECTS
            .iter()
            .map(|e| serde_json::from_value((e.default)()).unwrap())
            .collect();
        card.on_play = ACTIONS
            .iter()
            .map(|a| serde_json::from_value((a.default)()).unwrap())
            .collect();
        card.play_inputs = PLAY_INPUTS
            .iter()
            .map(|p| serde_json::from_value((p.default)()).unwrap())
            .collect();
        let file = CardsFile { cards: vec![card] };
        let text = toml::to_string_pretty(&file).unwrap();
        let back: CardsFile = toml::from_str(&text).unwrap();
        assert_eq!(back, file);
    }
}
