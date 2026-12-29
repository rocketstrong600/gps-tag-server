//! The kinds of card a game has. The game describes them in a file (see
//! `docs/CARD_TYPES.md`), and everything here asks a type what it's like
//! instead of which one it is: whether it runs out, how a team gets it, whether
//! it's played on someone. A new type needs no code.
//!
//! A program runs one game, so it has one set of types for as long as it runs.
//! The server reads the file and calls [`install`] as it starts, and puts
//! [`CardTypesData`] in every page, where the browser's [`install_from_page`]
//! picks it up. Both come before anything reads a card.
use std::{fmt, ops::Deref, sync::OnceLock};

use leptos::prelude::*;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::rules::MysteryOdds;

/// How a team gets cards of a type, when no one gives it one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// Free, from the top of a pile.
    Draw,
    /// Bought unseen: what a team spends sets how rare the card is likely to
    /// be, and how likely it is to hit the buyer instead.
    Mystery,
    /// Bought face up, at the card's own price.
    Shop,
    /// Only as a reward or from the Gamemaster.
    Given,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stock {
    /// Each card has so many copies. Used ones go to a discard pile, which is
    /// shuffled back in once the draw pile runs out.
    Limited,
    /// There's always another.
    Unlimited,
}

/// What a team does with a card it holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Use {
    /// Does what it says and proves it, for a reward.
    Prove,
    /// Plays it, and its effects happen.
    Play,
}

/// Whether playing a card picks out another team.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TargetRule {
    Never,
    Optional,
    Required,
}

/// The colour a type's labels have.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Colour {
    Cyan,
    Rose,
    Amber,
    Emerald,
    Grey,
}

impl Colour {
    /// The class for a label in this colour.
    pub fn badge(self) -> &'static str {
        match self {
            Self::Cyan => "badge-cyan",
            Self::Rose => "badge-rose",
            Self::Amber => "badge-amber",
            Self::Emerald => "badge-emerald",
            Self::Grey => "badge-muted",
        }
    }
}

/// The colours of the plain cards a new pack starts with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StarterArt {
    /// Background, border and lines.
    pub front: [String; 3],
    /// Background and lines.
    pub back: [String; 2],
    pub category: String,
    pub badge: String,
}

impl Default for StarterArt {
    fn default() -> Self {
        let colour = |c: &str| c.to_string();
        Self {
            front: [colour("#0f172a"), colour("#475569"), colour("#94a3b8")],
            back: [colour("#0f172a"), colour("#64748b")],
            category: colour("#94a3b8"),
            badge: colour("#e2e8f0"),
        }
    }
}

/// One type of card, as the game's file describes it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CardType {
    /// The `kind` packs and the database know it by.
    pub id: String,
    pub name: String,
    pub plural: String,
    pub colour: Colour,
    #[serde(rename = "get")]
    pub source: Source,
    pub stock: Stock,
    #[serde(rename = "use")]
    pub usage: Use,
    pub target: TargetRule,
    /// Played against the team it lands on. Who played it stays secret until
    /// it ends, and other teams only see that something is going on.
    #[serde(default, skip_serializing_if = "is_false")]
    pub hostile: bool,
    /// Each card says which side can use it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub by_role: bool,
    /// Cards can belong to a channel, which limits how many run at once.
    #[serde(default, skip_serializing_if = "is_false")]
    pub channels: bool,
    /// A card can be in every team's hand for the whole game.
    #[serde(default, skip_serializing_if = "is_false")]
    pub can_stand: bool,
    /// Another card can hand one of these to another team.
    #[serde(default, skip_serializing_if = "is_false")]
    pub can_pass: bool,
    /// How many a team can hold before it can't get more, unless the
    /// Gamemaster sets another limit. `None` is no limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hand_limit: Option<i64>,
    /// How many each team is dealt at the start, unless the Gamemaster says.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub starting: i64,
    /// What throwing one away costs, unless the Gamemaster says. `None` means
    /// it can't be thrown away.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discard_fee: Option<i64>,
    /// What each spend is worth, for a mystery type.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub odds: Option<MysteryOdds>,
    #[serde(default)]
    pub art: StarterArt,
}

fn is_false(b: &bool) -> bool {
    !*b
}

fn is_zero(n: &i64) -> bool {
    *n == 0
}

impl CardType {
    /// Drawn free from a pile.
    pub fn is_drawn(&self) -> bool {
        self.source == Source::Draw
    }

    /// Bought unseen, by rarity.
    pub fn is_mystery(&self) -> bool {
        self.source == Source::Mystery
    }

    /// Bought face up.
    pub fn is_sold(&self) -> bool {
        self.source == Source::Shop
    }

    /// Whether the table has a pile of them, face down.
    pub fn has_pile(&self) -> bool {
        self.is_drawn() || self.is_mystery()
    }

    /// Whether its cards run out.
    pub fn runs_out(&self) -> bool {
        self.stock == Stock::Limited
    }

    /// Done for a reward, by sending proof.
    pub fn is_proved(&self) -> bool {
        self.usage == Use::Prove
    }

    /// Played, to put its effects to work.
    pub fn is_played(&self) -> bool {
        self.usage == Use::Play
    }

    /// Played for the good of the team that holds it.
    pub fn is_helpful(&self) -> bool {
        self.is_played() && !self.hostile
    }

    /// Its name inside a sentence: "a curse".
    pub fn one(&self) -> String {
        self.name.to_lowercase()
    }

    /// Several of them inside a sentence: "no curses left".
    pub fn many(&self) -> String {
        self.plural.to_lowercase()
    }

    /// `n` of them: "1 curse", "2 curses".
    pub fn count(&self, n: usize) -> String {
        match n {
            1 => format!("1 {}", self.one()),
            n => format!("{n} {}", self.many()),
        }
    }

    /// Why a type can't work, for the author of the file.
    #[cfg(feature = "ssr")]
    fn check(&self) -> Result<(), &'static str> {
        let (played, runs_out) = (self.is_played(), self.runs_out());
        Err(match self {
            t if !crate::schema::is_valid_pack_id(&t.id) => "id must be lowercase letters, digits, - and _",
            t if t.name.trim().is_empty() || t.plural.trim().is_empty() => "needs a name and a plural",
            t if (t.is_drawn() || t.is_mystery()) && !runs_out => "a pile needs stock = \"limited\"",
            t if t.is_sold() && runs_out => "a shop needs stock = \"unlimited\"",
            t if t.is_mystery() != t.odds.is_some() => "needs odds if, and only if, get = \"mystery\"",
            t if !played && (t.hostile || t.can_stand || t.channels || t.by_role) => {
                "hostile, can_stand, channels and by_role are only for cards that are played"
            }
            t if !played && t.target != TargetRule::Never => "only cards that are played have a target",
            t if t.hostile && t.target != TargetRule::Required => "a hostile card needs target = \"required\"",
            t if t.channels && !t.hostile => "channels only limit hostile cards",
            t if runs_out && t.hand_limit.is_none() => "cards that run out need a hand_limit",
            t if t.hand_limit.is_some_and(|n| n < 1) => "hand_limit must be at least 1",
            t if t.starting != 0 && !t.is_drawn() => "only cards drawn from a pile can be dealt at the start",
            t if t.starting < 0 || t.hand_limit.is_some_and(|limit| t.starting > limit) => {
                "starting must be between 0 and hand_limit"
            }
            t if t.discard_fee.is_some_and(|fee| fee < 0) => "discard_fee can't be negative",
            _ => return Ok(()),
        })
    }
}

/// A game's card types, in the order piles, hands and lists show them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CardTypes {
    /// What the game is called, for page titles and plain card backs.
    pub game: String,
    pub types: Vec<CardType>,
}

impl CardTypes {
    #[cfg(feature = "ssr")]
    pub fn parse(text: &str) -> Result<Self, String> {
        let set: Self = toml::from_str(text).map_err(|e| e.to_string())?;
        set.check()?;
        Ok(set)
    }

    #[cfg(feature = "ssr")]
    fn check(&self) -> Result<(), String> {
        if self.types.is_empty() || self.types.len() > usize::from(u8::MAX) {
            return Err("A game needs between 1 and 255 card types".into());
        }
        for (i, t) in self.types.iter().enumerate() {
            t.check().map_err(|problem| format!("Card type '{}': {problem}", t.id))?;
            if let Some(odds) = &t.odds {
                odds.validate(t).map_err(|problem| format!("Card type '{}': {problem}", t.id))?;
            }
            if self.types[..i].iter().any(|other| other.id == t.id) {
                return Err(format!("There are two card types called '{}'", t.id));
            }
        }
        Ok(())
    }
}

static TYPES: OnceLock<CardTypes> = OnceLock::new();

/// Set the game's types, before anything reads a card. Only the first call
/// counts, so tests can each make it.
pub fn install(types: CardTypes) {
    TYPES.get_or_init(|| types);
}

/// The game's types.
pub fn card_types() -> &'static CardTypes {
    #[cfg(test)]
    let types = TYPES.get_or_init(tests::sample);
    #[cfg(not(test))]
    let types = TYPES
        .get()
        .expect("card types are read before card_type::install was called");
    types
}

const PAGE_DATA: &str = "card-types";

/// The game's types for the browser. Goes in the page's `<head>`.
#[component]
pub fn CardTypesData() -> impl IntoView {
    // `<` would end the script early if a name had `</script>` in it.
    let json = serde_json::to_string(card_types())
        .expect("card types serialize")
        .replace('<', "\\u003c");
    view! { <script type="application/json" id=PAGE_DATA inner_html=json></script> }
}

/// Take the types from the page. Call it before hydrating.
#[cfg(feature = "hydrate")]
pub fn install_from_page() {
    let types = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.get_element_by_id(PAGE_DATA))
        .and_then(|el| el.text_content())
        .and_then(|json| serde_json::from_str(&json).ok())
        .expect("the page has the game's card types");
    install(types);
}

/// One of the game's card types. It's a card's `kind`, written as the type's
/// id, and reads as the [`CardType`] it stands for. A card of a type the game
/// doesn't have can't be read at all.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CardKind(u8);

impl CardKind {
    /// Every type, in the game's order.
    pub fn all() -> impl DoubleEndedIterator<Item = Self> + ExactSizeIterator {
        (0..card_types().types.len()).map(|i| Self(i as u8))
    }

    pub fn find(id: &str) -> Option<Self> {
        Self::all().find(|kind| kind.id == id)
    }

    /// The game's first type like this.
    pub fn first(like: impl Fn(&CardType) -> bool) -> Option<Self> {
        Self::all().find(|kind| like(kind))
    }

    /// The same, or the very first type when none is.
    pub fn first_or_any(like: impl Fn(&CardType) -> bool) -> Self {
        Self::first(like).unwrap_or(Self(0))
    }

    /// The element that holds its pile or shop on the table, which cards fly
    /// from: the visible back or faces.
    pub fn pile_id(self) -> String {
        format!("{}-stack", self.id)
    }

    pub fn card_type(self) -> &'static CardType {
        &card_types().types[usize::from(self.0)]
    }
}

/// The types like this inside a sentence: "curses and power-ups".
pub fn those(like: impl Fn(&CardType) -> bool) -> String {
    list(like, CardType::many, "and")
}

/// Any of the types like this inside a sentence: "curse or trap".
pub fn one_of(like: impl Fn(&CardType) -> bool) -> String {
    list(like, CardType::one, "or")
}

/// The same words at the start of a sentence: "Curse or trap".
pub fn sentence_start(words: &str) -> String {
    let mut letters = words.chars();
    letters.next().map_or_else(String::new, |first| first.to_uppercase().chain(letters).collect())
}

fn list(like: impl Fn(&CardType) -> bool, name: fn(&CardType) -> String, joined_by: &str) -> String {
    let names: Vec<_> = CardKind::all().filter(|kind| like(kind)).map(|kind| name(&kind)).collect();
    match names.split_last() {
        None => "no cards in this game".into(),
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} {joined_by} {last}", rest.join(", ")),
    }
}

impl Deref for CardKind {
    type Target = CardType;
    fn deref(&self) -> &CardType {
        self.card_type()
    }
}

impl fmt::Debug for CardKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.id)
    }
}

impl Serialize for CardKind {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.id)
    }
}

impl<'de> Deserialize<'de> for CardKind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let id = std::borrow::Cow::<'de, str>::deserialize(deserializer)?;
        Self::find(&id).ok_or_else(|| {
            let known: Vec<_> = Self::all().map(|kind| kind.card_type().id.as_str()).collect();
            serde::de::Error::custom(format!(
                "this game has no card type '{id}' (it has {})",
                known.join(", ")
            ))
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The types this crate's own tests use: GPS Tag's.
    pub(crate) fn sample() -> CardTypes {
        CardTypes::parse(include_str!("../../../card-types.toml")).expect("card-types.toml")
    }

    pub(crate) fn kind(id: &str) -> CardKind {
        CardKind::find(id).unwrap()
    }

    /// The sample with one line of it changed.
    fn changed(from: &str, to: &str) -> Result<CardTypes, String> {
        let file = include_str!("../../../card-types.toml");
        assert!(file.contains(from), "{from}");
        CardTypes::parse(&file.replacen(from, to, 1))
    }

    #[test]
    fn types_are_known_by_their_id() {
        let kinds: Vec<_> = CardKind::all().map(|k| k.card_type().id.as_str()).collect();
        assert_eq!(kinds, ["challenge", "curse", "powerup"]);
        let curse = kind("curse");
        assert_eq!(serde_json::to_string(&curse).unwrap(), "\"curse\"");
        assert_eq!(serde_json::from_str::<CardKind>("\"curse\"").unwrap(), curse);
        let unknown = serde_json::from_str::<CardKind>("\"contract\"").unwrap_err().to_string();
        assert!(unknown.contains("no card type 'contract' (it has challenge, curse, powerup)"), "{unknown}");
    }

    #[test]
    fn types_have_names_for_sentences() {
        let powerup = kind("powerup");
        assert_eq!((powerup.count(1), powerup.count(2)), ("1 power-up".into(), "2 power-ups".into()));
        assert_eq!(those(CardType::is_played), "curses and power-ups");
        assert_eq!(those(CardType::is_mystery), "curses");
        assert_eq!(those(|_| true), "challenges, curses and power-ups");
        assert_eq!(those(|_| false), "no cards in this game");
        assert_eq!(one_of(CardType::is_played), "curse or power-up");
        assert_eq!(sentence_start(&one_of(CardType::is_played)), "Curse or power-up");
    }

    #[test]
    fn a_type_that_makes_no_sense_is_refused() {
        for (from, to, problem) in [
            ("stock = \"limited\"", "stock = \"unlimited\"", "a pile needs stock"),
            ("id = \"curse\"", "id = \"challenge\"", "two card types called 'challenge'"),
            ("id = \"curse\"", "id = \"Curse!\"", "id must be"),
            ("get = \"mystery\"", "get = \"draw\"", "needs odds if, and only if"),
            ("target = \"never\"", "target = \"optional\"", "only cards that are played have a target"),
            ("target = \"required\"", "target = \"optional\"", "a hostile card needs"),
            ("hand_limit = 5", "", "need a hand_limit"),
            ("starting = 3", "starting = 6", "starting must be"),
            ("spend = 50", "spend = 100", "different spend"),
            ("by_role = true", "by_rôle = true", ""),
            ("by_role = true", "by_team = true", "unknown field"),
            ("by_role = true", "channels = true", "channels only limit hostile"),
        ] {
            let error = changed(from, to).unwrap_err();
            assert!(error.contains(problem), "{to}: {error}");
        }
    }

    /// What a card can do still names some types: `docs/MODULES.md` step 2
    /// makes those settings of the effects.
    const STILL_NAMED: [&str; 9] = [
        "GrantCurseCard",
        "grant_curse_card",
        "AssignChallenge",
        "assign_challenge",
        "assigns_challenge",
        "is_box_curse",
        "a Box curse or stranded",
        "Interferes with power-ups",
        "active-curse",
    ];

    #[test]
    fn the_card_code_names_no_type_of_a_game() {
        let mut named = Vec::new();
        let mut dirs = vec![std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src")];
        while let Some(dir) = dirs.pop() {
            for path in std::fs::read_dir(dir).unwrap().map(|entry| entry.unwrap().path()) {
                if path.is_dir() {
                    dirs.push(path);
                    continue;
                }
                // The effects and what Card Studio says about them.
                if path.ends_with("src/registry.rs") {
                    continue;
                }
                let mut test_code = false;
                for (at, line) in std::fs::read_to_string(&path).unwrap().lines().enumerate() {
                    if test_code {
                        test_code = line != "}";
                        continue;
                    }
                    test_code = line == "#[cfg(test)]";
                    let code = line.split("//").next().unwrap();
                    let code = STILL_NAMED.iter().fold(code.to_string(), |code, name| code.replace(name, ""));
                    let code = code.to_lowercase().replace(['-', '_', ' '], "");
                    let words = card_types().types.iter().flat_map(|t| [&t.id, &t.name]);
                    if words.map(|w| w.to_lowercase().replace('-', "")).any(|word| code.contains(&word)) {
                        named.push(format!("{}:{}: {}", path.display(), at + 1, line.trim()));
                    }
                }
            }
        }
        assert!(named.is_empty(), "ask the type what it's like instead:\n{}", named.join("\n"));
    }

    #[test]
    fn the_browser_gets_the_same_types() {
        let json = serde_json::to_string(&sample()).unwrap();
        assert_eq!(serde_json::from_str::<CardTypes>(&json).unwrap(), sample());
    }
}
