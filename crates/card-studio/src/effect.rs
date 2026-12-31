//! What a played card can do. The game names its effects in its file (see
//! `docs/CARD_GAME.md`), with the fields a pack fills in for each. The card
//! engine runs the ones that only move cards about ([`Does`]), and the game's
//! server has the code for the rest.
use std::{collections::BTreeMap, fmt, ops::Deref};

use serde::{
    de::{DeserializeOwned, Error},
    ser::SerializeMap,
    Deserialize, Deserializer, Serialize, Serializer,
};
use serde_json::{Map, Value};

use crate::{
    card_game::card_game,
    card_type::{one_of, sentence_start, CardKind},
    registry::{self, EntryDef, FieldDef, FieldKind, Fits},
};

/// One thing a card can do, as the game's file describes it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EffectDef {
    /// The `type` packs and the database know it by.
    pub id: String,
    pub label: String,
    pub summary: String,
    #[serde(default)]
    pub fits: Fits,
    /// What the card engine does for it. Without it, the game's server has the
    /// code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub does: Option<Does>,
    /// It works on the thing a team holds, so its card has to be a hostile one
    /// played on that team.
    #[serde(default)]
    pub on_holder: bool,
    /// The one side it's any use to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub helps: Option<Helps>,
    /// It sets a rule the target can break, which runs the card's
    /// `on_violation`. The Gamemaster can always say it was broken.
    #[serde(default)]
    pub breakable: bool,
    /// It measures from where the player is.
    #[serde(default)]
    pub reads_position: bool,
    /// It points the way with the phone's compass.
    #[serde(default)]
    pub compass: bool,
    /// What it finds shows on the map.
    #[serde(default)]
    pub on_map: bool,
    /// What a pack fills in. One that the card engine runs has its own.
    #[serde(default)]
    pub fields: Vec<FieldDef>,
}

/// The side an effect helps, for a warning when its card leaves it out.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Helps {
    /// The role's id.
    pub role: String,
    /// What the effect does for it: "moves the Hunted's signature".
    pub why: String,
}

/// What the card engine can do by itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Does {
    /// The two teams trade the cards that can be passed on.
    SwapHands,
    /// A card from the player's hand goes to the target, against the clock.
    PassCard,
    /// The target can't use cards of a type for a while.
    BlockCards(String),
    /// Takes the place of one of the target's cards until it's paid off.
    FillSlot,
    /// The Gamemaster does what it says.
    ByHand,
}

impl Does {
    fn fields(&self) -> Vec<FieldDef> {
        match self {
            Self::SwapHands => Vec::new(),
            Self::PassCard => vec![FieldDef::new(
                "input",
                sentence_start(&format!("{} picked by", one_of(|t| t.can_pass))),
                "A hand-card play input; the player picks the card when they play this one.",
                FieldKind::HandCard,
            )
            .starts(CardKind::first(|t| t.can_pass).map_or("card", |kind| kind.card_type().id.as_str()))],
            Self::BlockCards(_) => vec![FieldDef::new(
                "duration_secs",
                "Duration (seconds)",
                "How long the effect lasts.",
                FieldKind::Seconds,
            )
            .starts(300)],
            Self::FillSlot => {
                vec![FieldDef::new("remove_cost_cash", "Cost to discard ($)", "", FieldKind::Integer)
                    .range(0.0, None)
                    .starts(50)]
            }
            Self::ByHand => registry::handler_fields(),
        }
    }

    /// Whether the card has to be played on exactly one team.
    fn needs_one_team(&self) -> bool {
        matches!(self, Self::SwapHands | Self::PassCard | Self::FillSlot)
    }
}

/// Why these effects can't work, for the author of the file.
#[cfg(feature = "ssr")]
pub(crate) fn check(effects: &[EffectDef], types: &[crate::card_type::CardType], roles: &[crate::role::RoleDef]) -> Result<(), String> {
    if effects.len() > usize::from(u8::MAX) {
        return Err("A game can have up to 255 effects".into());
    }
    for (i, effect) in effects.iter().enumerate() {
        let has_type = |id: &String| types.iter().any(|t| t.id == *id && t.is_played());
        let problem: String = match effect {
            e if !crate::schema::is_valid_pack_id(&e.id) => "id must be lowercase letters, digits, - and _".into(),
            e if effects[..i].iter().any(|other| other.id == e.id) => "there are two with that id".into(),
            e if e.label.trim().is_empty() => "needs a label".into(),
            e if e.does.is_some() && !e.fields.is_empty() => {
                "the card engine does this one, so it has its own fields".into()
            }
            EffectDef { does: Some(Does::BlockCards(id)), .. } if !has_type(id) => {
                format!("block_cards needs a type that's played, and '{id}' isn't one")
            }
            e if e.on_holder && !roles.iter().any(|role| role.holds.is_some()) => {
                "on_holder needs a role that holds something".into()
            }
            e if e.helps.as_ref().is_some_and(|h| roles.iter().all(|role| role.id != h.role)) => {
                "helps names a role the game doesn't have".into()
            }
            e => match e.fields.iter().find_map(|f| Some((f, field_problem(f, &e.fields)?))) {
                Some((field, problem)) => format!("field '{}' {problem}", field.key),
                None => continue,
            },
        };
        return Err(format!("Effect '{}': {problem}", effect.id));
    }
    Ok(())
}

/// Why a field of an effect can't work.
#[cfg(feature = "ssr")]
fn field_problem(field: &FieldDef, all: &[FieldDef]) -> Option<&'static str> {
    let fits = |value: &Option<Value>| value.as_ref().is_none_or(|v| normal(field.kind, v.clone()).is_some());
    match field {
        f if f.key == "type" || !crate::schema::is_valid_pack_id(&f.key) => {
            Some("needs a key of lowercase letters, digits, - and _ (and not type)")
        }
        f if all.iter().filter(|other| other.key == f.key).count() > 1 => Some("is there twice"),
        f if matches!(f.kind, FieldKind::Recipient | FieldKind::Deck) => Some("has a kind that's only for actions"),
        f if !f.optional && f.default.is_none() && f.start.is_none() => {
            Some("needs a start or a default, or to be optional")
        }
        f if !fits(&f.default) || !fits(&f.start) => Some("has a start or default of the wrong kind"),
        f if f.below.as_ref().is_some_and(|key| all.iter().all(|other| other.key != *key)) => {
            Some("has to stay below a field that isn't there")
        }
        _ => None,
    }
}

/// One of the game's effects, written as its id. It reads as the
/// [`EffectDef`] it stands for.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EffectKind(u8);

impl EffectKind {
    /// Every effect, in the game's order.
    pub fn all() -> impl Iterator<Item = Self> {
        (0..card_game().effects.len()).map(|i| Self(i as u8))
    }

    pub fn find(id: &str) -> Option<Self> {
        Self::all().find(|kind| kind.id == id)
    }

    /// The first one that stops teams using cards of `kind`.
    pub fn blocking(kind: CardKind) -> impl Iterator<Item = Self> {
        Self::all().filter(move |effect| matches!(&effect.does, Some(Does::BlockCards(id)) if *id == kind.id))
    }

    fn def(self) -> &'static EffectDef {
        &card_game().effects[usize::from(self.0)]
    }

    /// Its row in the registry.
    pub(crate) fn entry(self) -> EntryDef {
        let def = self.def();
        let mut fields = def.does.as_ref().map_or_else(|| def.fields.clone(), Does::fields);
        let mut start = Map::from_iter([("type".to_string(), Value::from(def.id.clone()))]);
        for field in &mut fields {
            field.default = field.default.take().and_then(|v| normal(field.kind, v));
            let first = field.start.clone().and_then(|v| normal(field.kind, v)).or_else(|| field.default.clone());
            if let Some(first) = first {
                start.insert(field.key.to_string(), first);
            }
        }
        EntryDef {
            type_name: def.id.as_str().into(),
            label: def.label.as_str().into(),
            summary: def.summary.as_str().into(),
            fits: def.fits,
            fields,
            start: Value::Object(start),
        }
    }

    /// What a pack fills in for it.
    pub fn fields(self) -> &'static [FieldDef] {
        &registry::effects()[usize::from(self.0)].fields
    }

    /// Whether its card has to be played on exactly one team.
    pub fn needs_one_team(self) -> bool {
        self.does.as_ref().is_some_and(Does::needs_one_team)
    }
}

impl Deref for EffectKind {
    type Target = EffectDef;
    fn deref(&self) -> &EffectDef {
        self.def()
    }
}

impl fmt::Debug for EffectKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.id)
    }
}

/// A fixed number, or the value the player gives for a play input
/// (`{ input = "key" }`): a direction or a distance.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum NumberOrInput {
    Number(f64),
    Input { input: String },
}

/// `value` as a field of this kind stores it, or `None` if it's something else.
fn normal(kind: FieldKind, value: Value) -> Option<Value> {
    use FieldKind::*;
    let input = |value: &Value| Some(serde_json::json!({ "input": value.get("input")?.as_str()? }));
    match kind {
        Seconds | Integer => value.as_i64().map(Value::from),
        Number => value.as_f64().map(Value::from),
        Direction | Distance => value.as_f64().map(Value::from).or_else(|| input(&value)),
        YesNo => Some(value).filter(Value::is_boolean),
        Params => Some(value).filter(Value::is_object),
        Text | LongText | HandCard | Recipient | Deck => Some(value).filter(Value::is_string),
    }
}

/// What a value has to be, for someone who wrote something else.
fn wanted(kind: FieldKind) -> &'static str {
    use FieldKind::*;
    match kind {
        Seconds | Integer => "a whole number",
        Number => "a number",
        Direction | Distance => "a number, or { input = \"key\" }",
        YesNo => "true or false",
        Params => "a table",
        Text | LongText | HandCard | Recipient | Deck => "text",
    }
}

/// An effect on a card: which one, and what the pack filled in.
#[derive(Clone, Debug, PartialEq)]
pub struct CardEffectSpec {
    pub kind: EffectKind,
    /// Every field with a value, by its key. A field the card leaves out has
    /// its default here.
    values: BTreeMap<&'static str, Value>,
}

impl CardEffectSpec {
    /// Its fields that have a value, in the game's order.
    pub fn fields(&self) -> impl Iterator<Item = (&'static FieldDef, &Value)> {
        let fields = self.kind.fields().iter();
        fields.filter_map(|field| Some((field, self.values.get(&*field.key)?)))
    }

    pub fn number(&self, key: &str) -> Option<f64> {
        self.values.get(key)?.as_f64()
    }

    pub fn whole(&self, key: &str) -> Option<i64> {
        self.values.get(key)?.as_i64()
    }

    pub fn text(&self, key: &str) -> Option<&str> {
        self.values.get(key)?.as_str()
    }

    /// The effect as the game's own type for it: an enum with a variant for
    /// each, tagged by `type`.
    pub fn read<T: DeserializeOwned>(&self) -> serde_json::Result<T> {
        let kind = [("type".to_string(), Value::from(self.kind.id.clone()))];
        let values = self.values.iter().map(|(key, value)| (key.to_string(), value.clone()));
        serde_json::from_value(Value::Object(kind.into_iter().chain(values).collect()))
    }

    fn parse(mut given: Map<String, Value>) -> Result<Self, String> {
        let Some(Value::String(id)) = given.remove("type") else {
            return Err("an effect needs a type".into());
        };
        let kind = EffectKind::find(&id).ok_or_else(|| {
            let known: Vec<_> = EffectKind::all().map(|kind| kind.id.clone()).collect();
            format!("there's no effect \"{id}\" in this game, which has {}", known.join(", "))
        })?;
        let mut values = BTreeMap::new();
        for field in kind.fields() {
            let value = match given.remove(&*field.key).filter(|v| !v.is_null()) {
                Some(value) => {
                    Some(normal(field.kind, value).ok_or_else(|| format!("{id} {} must be {}", field.key, wanted(field.kind)))?)
                }
                None if field.optional || field.default.is_some() => field.default.clone(),
                None => return Err(format!("{id} needs {}", field.key)),
            };
            values.extend(value.map(|value| (&*field.key, value)));
        }
        Ok(Self { kind, values })
    }
}

impl Serialize for CardEffectSpec {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("type", &self.kind.id)?;
        for (field, value) in self.fields() {
            if !(field.optional && field.default.as_ref() == Some(value)) {
                map.serialize_entry(&*field.key, value)?;
            }
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for CardEffectSpec {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::parse(Map::deserialize(deserializer)?).map_err(D::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::card_game::tests::changed;
    use serde_json::json;

    fn effect(value: Value) -> Result<CardEffectSpec, String> {
        serde_json::from_value(value).map_err(|e| e.to_string())
    }

    #[test]
    fn a_card_fills_in_the_games_fields() {
        // Left out, a field has its default. What the game doesn't know is dropped.
        let still = effect(json!({ "type": "box_dont_move", "duration_secs": 60, "trail": 3 })).unwrap();
        assert_eq!(
            serde_json::to_string(&still).unwrap(),
            r#"{"type":"box_dont_move","warmup_secs":0,"duration_secs":60,"max_accel_mg":250,"max_gyro_dps":45,"ends_on_violation":true}"#
        );
        // An optional one at its default isn't written.
        let road = effect(json!({ "type": "stranded", "duration_secs": 60, "get_back_secs": 0 })).unwrap();
        assert_eq!(road.whole("get_back_secs"), Some(0));
        assert_eq!(serde_json::to_value(&road).unwrap(), json!({ "type": "stranded", "duration_secs": 60 }));
        // A direction is a number or the name of an input.
        for bearing in [json!(90.0), json!({ "input": "way" })] {
            let spoof = json!({ "type": "box_projection", "duration_secs": 60, "bearing_deg": bearing, "distance_m": 300.0 });
            assert_eq!(serde_json::to_value(effect(spoof.clone()).unwrap()).unwrap(), spoof);
        }
    }

    #[test]
    fn an_effect_that_makes_no_sense_is_refused() {
        for (value, problem) in [
            (json!({ "type": "teleport" }), "no effect \"teleport\""),
            (json!({ "type": "bearing" }), "bearing needs duration_secs"),
            (json!({ "type": "bearing", "duration_secs": 1.5 }), "duration_secs must be a whole number"),
            (json!({ "type": "nearest_place", "place_type": 4 }), "place_type must be text"),
        ] {
            let error = effect(value).unwrap_err();
            assert!(error.contains(problem), "{error}");
        }
    }

    #[test]
    fn the_games_effects_are_checked_as_it_starts() {
        for (from, to, problem) in [
            ("id = \"box_fragile\"", "id = \"lethargy\"", "two with that id"),
            ("{ block_cards = \"powerup\" }", "{ block_cards = \"challenge\" }", "'challenge' isn't one"),
            ("does = \"swap_hands\"", "does = \"swap_hands\"\nfields = [{ key = \"x\", label = \"X\", kind = \"text\" }]", "has its own fields"),
            ("role = \"hunted\", why", "role = \"thief\", why", "a role the game doesn't have"),
            ("below = \"coldest_m\"", "below = \"warmest_m\"", "a field that isn't there"),
            ("start = \"restaurant\"", "start = 5", "wrong kind"),
            ("start = \"restaurant\"", "min = 1", "needs a start"),
        ] {
            let error = changed(from, to).unwrap_err();
            assert!(error.contains(problem), "{to}: {error}");
        }
    }
}
