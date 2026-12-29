//! What each effect, action and play input type looks like to an editor: a label, a
//! one-line summary, the card types it belongs on, its typed fields and a starting
//! value. Card Studio draws its forms from these tables instead of asking for JSON.
//!
//! The effects come from the game (see [`crate::effect`]). Every variant of
//! [`CardActionSpec`] and [`PlayInputType`] needs a row here. The tests fail until a new
//! variant has one, and they check that every row's starting value round-trips through
//! JSON and TOML.
use std::{borrow::Cow, sync::LazyLock};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    card_type::{one_of, sentence_start, CardKind, CardType},
    effect::EffectKind,
    schema::{CardActionSpec, CardDef, PlayInputSpec, PlayInputType},
};

type Words = Cow<'static, str>;

/// What a field holds, which decides its editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldKind {
    /// Whole seconds: at least 1, unless `min` says otherwise.
    Seconds,
    /// A whole number.
    Integer,
    /// A decimal number.
    Number,
    YesNo,
    Text,
    LongText,
    /// Degrees from north, or `{ input = "key" }` to use the direction a player gives.
    Direction,
    /// Metres, or `{ input = "key" }` to use the distance a player gives.
    Distance,
    /// The key of a play input for a card from the player's own hand.
    HandCard,
    /// An action's `to`. Left unset, the hook's default recipient is used.
    Recipient,
    /// A deck that cards can be drawn from.
    Deck,
    /// Free-form handler parameters: a JSON object with no `null` (TOML has none).
    Params,
}

impl FieldKind {
    /// The play input that can give a number for it.
    pub fn number_input(self) -> Option<PlayInputType> {
        match self {
            Self::Direction => Some(PlayInputType::Direction),
            Self::Distance => Some(PlayInputType::Distance),
            _ => None,
        }
    }

    /// The play input it has to name.
    pub fn needs_input(self) -> Option<PlayInputType> {
        (self == Self::HandCard).then_some(PlayInputType::OwnHandCard)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FieldDef {
    pub key: Words,
    pub label: Words,
    #[serde(default)]
    pub help: Words,
    pub kind: FieldKind,
    /// The least and most a number can be.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    /// The key of another field that this one has to stay below.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub below: Option<Words>,
    /// What an empty text field shows.
    #[serde(default)]
    pub example: Words,
    /// It can be left blank. The card then leaves it out, as it does when the
    /// value is the `default`.
    #[serde(default)]
    pub optional: bool,
    /// What it is when a card leaves it out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
    /// What a new one starts as in Card Studio, if that isn't the `default`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<Value>,
}

impl FieldDef {
    pub(crate) fn new(key: &'static str, label: impl Into<Words>, help: impl Into<Words>, kind: FieldKind) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            help: help.into(),
            kind,
            min: None,
            max: None,
            below: None,
            example: "".into(),
            optional: false,
            default: None,
            start: None,
        }
    }

    pub(crate) fn optional(self) -> Self {
        Self { optional: true, ..self }
    }

    pub(crate) fn range(self, min: f64, max: impl Into<Option<f64>>) -> Self {
        Self { min: Some(min), max: max.into(), ..self }
    }

    pub(crate) fn example(self, example: &'static str) -> Self {
        Self { example: example.into(), ..self }
    }

    pub(crate) fn starts(self, start: impl Into<Value>) -> Self {
        Self { start: Some(start.into()), ..self }
    }

    /// The least and most its number can be.
    pub fn bounds(&self) -> (Option<f64>, Option<f64>) {
        let (min, max) = match self.kind {
            FieldKind::Seconds => (Some(1.0), Some(f64::from(u32::MAX))),
            FieldKind::Direction => (Some(0.0), Some(359.9)),
            FieldKind::Distance => (Some(1.0), Some(100_000.0)),
            _ => (None, None),
        };
        (self.min.or(min), self.max.or(max))
    }
}

/// The cards an effect or action belongs on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fits {
    Any,
    #[default]
    Played,
    /// Played on a team, against it.
    Hostile,
    /// Played for the good of the team that has it.
    Helpful,
}

impl Fits {
    pub fn allows(self, t: &CardType) -> bool {
        match self {
            Self::Any => true,
            Self::Played => t.is_played(),
            Self::Hostile => t.hostile,
            Self::Helpful => t.is_helpful(),
        }
    }
}

#[derive(Debug)]
pub struct EntryDef {
    /// The `type` value in TOML.
    pub type_name: Words,
    pub label: Words,
    pub summary: Words,
    pub fits: Fits,
    pub fields: Vec<FieldDef>,
    /// A valid starting value, as the card's JSON.
    pub start: Value,
}

impl EntryDef {
    pub fn field(&self, key: &str) -> Option<&FieldDef> {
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

/// `[[cards.effects]]`: what a played card does while it is active, in the
/// order of [`EffectKind::all`].
pub fn effects() -> &'static [EntryDef] {
    static EFFECTS: LazyLock<Vec<EntryDef>> = LazyLock::new(|| EffectKind::all().map(EffectKind::entry).collect());
    &EFFECTS
}

/// `[[cards.on_*]]` lists: one-off things that happen at a moment in the card's life.
pub fn actions() -> &'static [EntryDef] {
    static ACTIONS: LazyLock<Vec<EntryDef>> = LazyLock::new(action_rows);
    &ACTIONS
}

/// `[[cards.play_inputs]]`: what the player chooses when they play the card.
pub fn play_inputs() -> &'static [EntryDef] {
    static PLAY_INPUTS: LazyLock<Vec<EntryDef>> = LazyLock::new(|| PlayInputType::ALL.map(play_input).into());
    &PLAY_INPUTS
}

/// The name of a custom handler and what it's given, for an effect or an action.
pub(crate) fn handler_fields() -> Vec<FieldDef> {
    vec![
        FieldDef::new("handler", "Handler", "Name of the custom handler to call.", FieldKind::Text)
            .example("my_handler")
            .starts(""),
        FieldDef {
            default: Some(Value::Object(Default::default())),
            ..FieldDef::new("params", "Parameters (JSON object)", "Passed to the handler as-is.", FieldKind::Params)
                .optional()
        },
    ]
}

fn action_rows() -> Vec<EntryDef> {
    use FieldKind::*;
    let row = |label: Words, summary: Words, fields: Vec<FieldDef>, start: CardActionSpec| {
        let start = json(start);
        EntryDef { type_name: type_of(&start).to_string().into(), label, summary, fits: Fits::Any, fields, start }
    };
    let to = || {
        FieldDef::new("to", "Goes to", "Leave on the default unless the action should reach someone else.", Recipient)
            .optional()
    };
    let reason = || {
        FieldDef::new("reason", "Reason (optional)", "Shown in the game log.", Text).optional().example("Broke the rule")
    };
    let mut rows = vec![
        row(
            "Add cash".into(),
            "Pays or fines a team.".into(),
            vec![to(), FieldDef::new("delta", "Amount ($)", "Negative takes cash away.", Integer), reason()],
            CardActionSpec::AddCash { to: None, delta: 50, reason: None },
        ),
        row(
            "Add time".into(),
            "Adds or removes score time.".into(),
            vec![to(), FieldDef::new("delta", "Seconds", "Negative is a time penalty.", Integer), reason()],
            CardActionSpec::AddTimeSecs { to: None, delta: -120, reason: None },
        ),
        row(
            "Draw cards".into(),
            "Deals cards from a deck to the team.".into(),
            vec![
                FieldDef::new("deck", "Deck", "", Deck),
                FieldDef::new("count", "How many", "", Integer).range(1.0, f64::from(u16::MAX)),
            ],
            CardActionSpec::DrawCards { deck: CardKind::first_or_any(CardType::is_drawn), count: 1 },
        ),
    ];
    for deck in CardKind::all().filter(|kind| kind.is_mystery()) {
        let one = deck.one();
        let rarity = |key, label| FieldDef::new(key, label, "1 to 100. Blank for no limit.", Integer).optional().range(1.0, 100.0);
        rows.push(row(
            format!("Grant a {one} card").into(),
            format!("Gives the team a {one} card to play.").into(),
            vec![
                FieldDef::new(
                    "risk_free",
                    "Risk-free",
                    format!("On: the granted {one} can't backfire on the team. Off: it backfires as often as one bought at the minimum spend."),
                    YesNo,
                ),
                rarity("rarity_min", "Lowest rarity"),
                rarity("rarity_max", "Highest rarity"),
            ],
            CardActionSpec::GrantCard { deck, risk_free: true, rarity_min: None, rarity_max: None },
        ));
    }
    rows.extend([
        row(
            "Phone call".into(),
            "Rings the team and plays an audio clip.".into(),
            vec![
                to(),
                FieldDef::new("clip", "Audio clip", "File name in the server's audio folder.", Text).example("alert_tone.wav"),
                FieldDef::new("fallback_sms", "Text if the call fails (optional)", "", LongText).optional(),
            ],
            CardActionSpec::PlaceCall { to: None, clip: "alert_tone.wav".to_string(), fallback_sms: None },
        ),
        row(
            "Text message".into(),
            "Sends the team a text.".into(),
            vec![to(), FieldDef::new("body", "Message", "", LongText)],
            CardActionSpec::SendSms { to: None, body: String::new() },
        ),
        row(
            "Custom handler".into(),
            "Calls a custom handler with your parameters.".into(),
            handler_fields(),
            CardActionSpec::Custom { handler: String::new(), params: Default::default() },
        ),
    ]);
    rows
}

/// The registry row of a play input type.
fn play_input(input_type: PlayInputType) -> EntryDef {
    use PlayInputType::*;
    // A card to pass on is named after the types that can be.
    let passed = one_of(|t| t.can_pass);
    let passed_key = CardKind::first(|t| t.can_pass).map_or("card", |kind| kind.card_type().id.as_str());
    let (label, summary, key, asks): (_, _, _, Words) = match input_type {
        Direction => ("Direction", "A compass bearing.", "bearing_deg", "Direction".into()),
        Distance => ("Distance", "A distance in metres.", "distance_m", "Distance (m)".into()),
        Location => ("Map location", "A spot on the map inside the game's sectors.", "spot", "Target location".into()),
        TargetTeam => ("Team", "A team the player picks.", "team", "Team".into()),
        OwnHandCard => (
            "Card from hand",
            "A card from the player's own hand.",
            passed_key,
            sentence_start(&format!("{passed} to assign")).into(),
        ),
        Text => ("Text", "Free text.", "note", "Note".into()),
    };
    let mut fields = vec![
        FieldDef::new("key", "Key", "Effects refer to the input by this name.", FieldKind::Text).example("key"),
        FieldDef::new("label", "Label", "What the player is asked.", FieldKind::Text),
    ];
    if input_type == Distance {
        let limit = |key, label| FieldDef::new(key, label, "", FieldKind::Number).optional().range(0.0, None);
        fields.extend([limit("min", "Minimum (m)"), limit("max", "Maximum (m)")]);
    }
    let start = json(PlayInputSpec { key: key.into(), label: asks.into(), input_type, min: None, max: None });
    EntryDef {
        type_name: input_type.id().into(),
        label: label.into(),
        summary: summary.into(),
        fits: Fits::Played,
        fields,
        start,
    }
}

/// A new play input of type `t` whose key doesn't clash with `existing`.
pub fn new_play_input(t: PlayInputType, existing: &[PlayInputSpec]) -> PlayInputSpec {
    let mut spec: PlayInputSpec = find(play_inputs(), t.id())
        .and_then(|e| serde_json::from_value(e.start.clone()).ok())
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
    let effects = card
        .effects
        .iter()
        .flat_map(|effect| effect.fields())
        .filter(|(field, _)| field.kind == FieldKind::Params)
        .filter_map(|(field, params)| Some(("effects", find_null(params, &field.key)?)));
    let actions = [
        ("on_play", &card.on_play),
        ("on_complete", &card.on_complete),
        ("on_violation", &card.on_violation),
        ("on_expire", &card.on_expire),
    ]
    .into_iter()
    .flat_map(|(hook, list)| {
        list.iter().filter_map(move |a| match a {
            CardActionSpec::Custom { params, .. } => {
                Some((hook, params.iter().find_map(|(k, v)| find_null(v, &format!("params.{k}")))?))
            }
            _ => None,
        })
    });
    effects.chain(actions).next().map(|(list, path)| {
        format!("Card '{}' {list}: {path} is null. TOML has no null; remove it or give it a value.", card.id)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::CardEffectSpec;

    #[test]
    fn every_action_variant_has_one_row() {
        let names: Vec<_> = actions()
            .iter()
            .map(|row| {
                let a: CardActionSpec = serde_json::from_value(row.start.clone()).unwrap();
                // Stops compiling when a variant is added, as a reminder to give it a row.
                match a {
                    CardActionSpec::AddCash { .. } => "add_cash",
                    CardActionSpec::AddTimeSecs { .. } => "add_time_secs",
                    CardActionSpec::DrawCards { .. } => "draw_cards",
                    CardActionSpec::GrantCard { .. } => "grant_curse_card",
                    CardActionSpec::PlaceCall { .. } => "place_call",
                    CardActionSpec::SendSms { .. } => "send_sms",
                    CardActionSpec::Custom { .. } => "custom",
                }
            })
            .collect();
        assert_eq!(names, actions().iter().map(|row| &row.type_name).collect::<Vec<_>>());
        assert_eq!(names.len(), 7);
    }

    #[test]
    fn fields_match_the_schema() {
        for row in effects().iter().chain(actions()).chain(play_inputs()) {
            let start = row.start.as_object().unwrap();
            for f in &row.fields {
                assert!(
                    f.optional || start.contains_key(&*f.key),
                    "{}.{} is required but missing from the starting value",
                    row.type_name,
                    f.key
                );
            }
            for key in start.keys().filter(|k| *k != "type") {
                assert!(row.field(key).is_some(), "{}.{key} has no editor field", row.type_name);
            }
        }
    }

    #[test]
    fn new_play_input_keys_are_unique() {
        let first = new_play_input(PlayInputType::Direction, &[]);
        let second = new_play_input(PlayInputType::Direction, &[first.clone()]);
        assert_eq!(first.key, "bearing_deg");
        assert_eq!(second.key, "bearing_deg_2");
        assert_eq!(new_play_input(PlayInputType::OwnHandCard, &[]).key, "challenge");
    }

    #[test]
    fn find_null_reports_the_path() {
        let v = serde_json::json!({"a": [1, {"b": null}]});
        assert_eq!(find_null(&v, "params").as_deref(), Some("params.a[1].b"));
        assert_eq!(find_null(&serde_json::json!({"a": 1}), "params"), None);
        let card = crate::rules::test_card(serde_json::json!({
            "kind": "powerup", "effects": [{ "type": "custom", "handler": "h", "params": { "a": null } }]
        }));
        assert!(null_param(&card).unwrap().contains("effects: params.a is null"));
    }

    #[cfg(feature = "ssr")]
    #[test]
    fn starting_values_round_trip_through_toml() {
        use crate::schema::{CardsFile, TargetKind, TargetingSpec};
        fn typed<T: serde::de::DeserializeOwned>(rows: &[EntryDef]) -> Vec<T> {
            rows.iter().map(|row| serde_json::from_value(row.start.clone()).unwrap()).collect()
        }
        let mut card = crate::rules::test_card(serde_json::json!({ "kind": "powerup" }));
        card.targeting = Some(TargetingSpec {
            target: TargetKind::one_team()[0],
            deadline_secs: Some(60),
            ..TargetingSpec::default()
        });
        card.effects = typed::<CardEffectSpec>(effects());
        card.on_play = typed(actions());
        card.play_inputs = typed(play_inputs());
        let file = CardsFile { cards: vec![card] };
        let text = toml::to_string_pretty(&file).unwrap();
        let back: CardsFile = toml::from_str(&text).unwrap();
        assert_eq!(back, file);
    }
}
