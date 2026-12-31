//! The sides a team can be on, which the game names in its file (see
//! `docs/CARD_GAME.md`), and what packs choose with them: who can use a card,
//! whom it's played on, who an action pays. The game's server says which team
//! is on which side.
use std::{fmt, ops::Deref};

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::card_game::card_game;

/// One side a team can be on, as the game's file describes it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoleDef {
    /// What packs and the database call it.
    pub id: String,
    pub name: String,
    pub plural: String,
    /// The thing that gives a team this role. Only one team has it at a time,
    /// so playing a card on that role leaves no team to choose.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub holds: Option<String>,
    /// The `kind` of a GPS rule that measures to that thing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub near: Option<String>,
    /// What protects a team for a while after it takes that thing, which a
    /// card can be made to wait out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub immunity: Option<String>,
}

/// Words that packs use beside the roles' own.
#[cfg(feature = "ssr")]
const TAKEN: [&str; 7] = ["none", "any", "any_team", "all", "self", "target", "caster"];

/// Why these roles can't work, for the author of the file.
#[cfg(feature = "ssr")]
pub(crate) fn check(roles: &[RoleDef]) -> Result<(), String> {
    if roles.is_empty() || roles.len() > usize::from(u8::MAX) {
        return Err("A game needs between 1 and 255 roles".into());
    }
    for (i, role) in roles.iter().enumerate() {
        let problem = match role {
            r if !crate::schema::is_valid_pack_id(&r.id) => "id must be lowercase letters, digits, - and _",
            r if TAKEN.contains(&r.id.as_str()) => "packs already use that id for something else",
            r if roles[..i].iter().any(|other| other.id == r.id) => "there are two with that id",
            r if r.name.trim().is_empty() || r.plural.trim().is_empty() => "needs a name and a plural",
            r if r.holds.is_none() && (r.near.is_some() || r.immunity.is_some()) => {
                "near and immunity are only for a role that holds something"
            }
            r if r.holds.is_some() && roles[..i].iter().any(|other| other.holds.is_some()) => {
                "only one role can hold something"
            }
            _ => continue,
        };
        return Err(format!("Role '{}': {problem}", role.id));
    }
    Ok(())
}

/// One of the game's roles. It's written as the role's id, and reads as the
/// [`RoleDef`] it stands for.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Role(u8);

impl Role {
    /// Every role, in the game's order.
    pub fn all() -> impl Iterator<Item = Self> {
        (0..card_game().roles.len()).map(|i| Self(i as u8))
    }

    /// The role that comes from holding something, if the game has one.
    pub fn holder() -> Option<Self> {
        Self::all().find(|role| role.is_holder())
    }

    /// The side of a team that does or doesn't hold the game's thing.
    pub fn of_team(holds: bool) -> Self {
        Self::all().find(|role| role.is_holder() == holds).unwrap_or(Self(0))
    }

    /// Whether only one team has it at a time.
    pub fn is_holder(self) -> bool {
        self.holds.is_some()
    }

    /// The roles any number of teams have.
    fn shared() -> impl Iterator<Item = Self> {
        Self::all().filter(|role| !role.is_holder())
    }

    pub fn name(self) -> &'static str {
        &self.def().name
    }

    /// What its team holds.
    pub fn thing(self) -> &'static str {
        let role = self.def();
        role.holds.as_deref().unwrap_or(&role.name)
    }

    /// The message variable for the name of the team in this role.
    pub fn team_name_var(self) -> String {
        format!("{}_team_name", self.id)
    }

    fn def(self) -> &'static RoleDef {
        &card_game().roles[usize::from(self.0)]
    }
}

/// What the game's holder holds, for a sentence: "The Box".
pub fn held_thing() -> &'static str {
    Role::holder().map_or("it", Role::thing)
}

impl Deref for Role {
    type Target = RoleDef;
    fn deref(&self) -> &RoleDef {
        self.def()
    }
}

impl fmt::Debug for Role {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.id)
    }
}

/// Something a pack says in one word. Some of the words come from the game's
/// roles, so what there is to choose from depends on the game.
pub trait Choice: Copy + PartialEq + Sized {
    /// Everything to choose from, in the order Card Studio offers it.
    fn all() -> Vec<Self>;

    /// The word for it in packs and the database.
    fn id(self) -> String;

    /// What Card Studio calls it.
    fn label(self) -> String;

    fn find(id: &str) -> Option<Self> {
        Self::all().into_iter().find(|choice| choice.id() == id)
    }
}

/// The words for these in a sentence: `"hunter", "hunted" or "any"`.
pub fn any_of<T: Choice>(choices: &[T]) -> String {
    let ids: Vec<_> = choices.iter().map(|choice| format!("\"{}\"", choice.id())).collect();
    match ids.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} or {last}", rest.join(", ")),
        _ => ids.concat(),
    }
}

macro_rules! one_word {
    ($($choice:ty),*) => {$(
        impl Serialize for $choice {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(&self.id())
            }
        }

        impl<'de> Deserialize<'de> for $choice {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let id = std::borrow::Cow::<'de, str>::deserialize(deserializer)?;
                Self::find(&id).ok_or_else(|| {
                    let known = any_of(&<Self as Choice>::all());
                    serde::de::Error::custom(format!("\"{id}\" isn't one of the game's choices here ({known})"))
                })
            }
        }
    )*};
}

one_word!(UsedBy, TargetKind, Recipient, EvidenceShareMode, ChannelScope, Near);

/// Which side can use a card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UsedBy {
    Role(Role),
    Any,
}

impl UsedBy {
    pub fn allows(self, role: Role) -> bool {
        match self {
            Self::Any => true,
            Self::Role(only) => only == role,
        }
    }
}

impl Choice for UsedBy {
    fn all() -> Vec<Self> {
        Role::all().map(Self::Role).chain([Self::Any]).collect()
    }

    fn id(self) -> String {
        match self {
            Self::Any => "any".into(),
            Self::Role(role) => role.id.clone(),
        }
    }

    fn label(self) -> String {
        match self {
            Self::Any => "Either side".into(),
            Self::Role(role) if role.is_holder() => format!("The {}", role.name),
            Self::Role(role) => role.plural.clone(),
        }
    }
}

/// Which team a card is played on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TargetKind {
    /// No target team: the card only helps the player's own.
    #[default]
    None,
    /// A team in this role: the one that has it, or one the player chooses.
    Role(Role),
    /// Any other team the player chooses.
    AnyTeam,
    /// Every team in a role at once.
    Every(Role),
}

impl TargetKind {
    /// Whether it's whoever holds the game's thing.
    pub fn is_holder(self) -> bool {
        matches!(self, Self::Role(role) if role.is_holder())
    }

    /// Whether the player picks the team.
    pub fn is_picked(self) -> bool {
        match self {
            Self::Role(role) => !role.is_holder(),
            Self::AnyTeam => true,
            Self::None | Self::Every(_) => false,
        }
    }

    /// Whether it's always exactly one team.
    pub fn is_one_team(self) -> bool {
        self.is_holder() || self.is_picked()
    }

    /// Whether it can be a team in `role`.
    pub fn includes(self, role: Role) -> bool {
        match self {
            Self::None => false,
            Self::Role(only) | Self::Every(only) => only == role,
            Self::AnyTeam => true,
        }
    }

    /// The choices for a card that has to be played on one team, the usual
    /// one first.
    pub fn one_team() -> Vec<Self> {
        let roles = Role::holder().into_iter().chain(Role::shared()).map(Self::Role);
        roles.chain([Self::AnyTeam]).collect()
    }
}

impl Choice for TargetKind {
    fn all() -> Vec<Self> {
        let mut all = vec![Self::None];
        all.extend(Self::one_team());
        all.extend(Role::shared().map(Self::Every));
        all
    }

    fn id(self) -> String {
        match self {
            Self::None => "none".into(),
            Self::Role(role) => role.id.clone(),
            Self::AnyTeam => "any_team".into(),
            Self::Every(role) => every(role),
        }
    }

    fn label(self) -> String {
        match self {
            Self::None => "Nobody (helps the player's team)".into(),
            Self::Role(role) if role.is_holder() => format!("The {}", role.name),
            Self::Role(role) => format!("A {} team (player picks)", role.name),
            Self::AnyTeam => "Any other team (player picks)".into(),
            Self::Every(role) => format!("Every {} team", role.name),
        }
    }
}

/// The word for every team in a role: `all_hunters`.
fn every(role: Role) -> String {
    format!("all_{}", role.plural.to_lowercase().replace(' ', "_"))
}

/// Who an action pays or penalises, relative to the play rather than to whoever
/// holds a role when it resolves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Recipient {
    /// The team that holds, completed or played the card.
    SelfTeam,
    /// The team the card was played on (each one, if it's played on several).
    Target,
    /// Every team in a role when the action runs.
    Role(Role),
}

impl Recipient {
    /// The team in words, as in "Pay $50 to the target".
    pub fn describe(self) -> String {
        match self {
            Self::SelfTeam => "the team".into(),
            Self::Target => "the target".into(),
            Self::Role(role) if role.is_holder() => format!("the {}", role.name),
            Self::Role(role) => format!("every {}", role.name),
        }
    }
}

impl Choice for Recipient {
    fn all() -> Vec<Self> {
        let roles = Role::holder().into_iter().chain(Role::shared()).map(Self::Role);
        [Self::SelfTeam, Self::Target].into_iter().chain(roles).collect()
    }

    fn id(self) -> String {
        match self {
            Self::SelfTeam => "self".into(),
            Self::Target => "target".into(),
            Self::Role(role) if role.is_holder() => role.id.clone(),
            Self::Role(role) => every(role),
        }
    }

    fn label(self) -> String {
        match self {
            Self::SelfTeam => "Your team".into(),
            Self::Target => "The target team".into(),
            Self::Role(role) if role.is_holder() => format!("Whoever holds {}", role.thing()),
            Self::Role(role) => format!("Every {} team", role.name),
        }
    }
}

/// Who sees a card's proof beside the team that sent it and the Gamemaster.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum EvidenceShareMode {
    #[default]
    None,
    Caster,
    Every(Role),
}

impl Choice for EvidenceShareMode {
    fn all() -> Vec<Self> {
        [Self::None, Self::Caster].into_iter().chain(Role::shared().map(Self::Every)).collect()
    }

    fn id(self) -> String {
        match self {
            Self::None => "none".into(),
            Self::Caster => "caster".into(),
            Self::Every(role) => every(role),
        }
    }

    fn label(self) -> String {
        match self {
            Self::None => "Team and Gamemaster only".into(),
            Self::Caster => "Forward to caster (scrying)".into(),
            Self::Every(role) => format!("All {}", role.plural),
        }
    }
}

/// The teams a channel's limits protect.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ChannelScope {
    /// Every team in the game.
    #[default]
    All,
    /// Only the one team in this role.
    Holder(Role),
    /// None: the channel has no cap and no cooldown.
    None,
}

impl ChannelScope {
    /// Whether it protects a team in `role`.
    pub fn protects(self, role: Role) -> bool {
        match self {
            Self::All => true,
            Self::Holder(only) => only == role,
            Self::None => false,
        }
    }
}

impl Choice for ChannelScope {
    fn all() -> Vec<Self> {
        let holder = Role::holder().map(Self::Holder);
        [Self::All].into_iter().chain(holder).chain([Self::None]).collect()
    }

    fn id(self) -> String {
        match self {
            Self::All => "all".into(),
            Self::Holder(role) => role.id.clone(),
            Self::None => "none".into(),
        }
    }

    fn label(self) -> String {
        match self {
            Self::All => "Everyone".into(),
            Self::Holder(role) => format!("{} only", role.name),
            Self::None => "Nobody (no limit)".into(),
        }
    }
}

/// A GPS rule that measures to what a role holds, where it really is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Near(pub Role);

impl Choice for Near {
    fn all() -> Vec<Self> {
        Role::all().filter(|role| role.near.is_some()).map(Self).collect()
    }

    fn id(self) -> String {
        self.0.near.clone().unwrap_or_default()
    }

    fn label(self) -> String {
        self.0.thing().into()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::card_game::tests::changed;

    pub(crate) fn role(id: &str) -> Role {
        Role::all().find(|role| role.id == id).unwrap()
    }

    fn ids<T: Choice>() -> Vec<String> {
        T::all().into_iter().map(Choice::id).collect()
    }

    #[test]
    fn packs_choose_from_the_games_roles() {
        assert_eq!(ids::<UsedBy>(), ["hunter", "hunted", "any"]);
        assert_eq!(ids::<TargetKind>(), ["none", "hunted", "hunter", "any_team", "all_hunters"]);
        assert_eq!(ids::<Recipient>(), ["self", "target", "hunted", "all_hunters"]);
        assert_eq!(ids::<EvidenceShareMode>(), ["none", "caster", "all_hunters"]);
        assert_eq!(ids::<ChannelScope>(), ["all", "hunted", "none"]);
        assert_eq!(ids::<Near>(), ["within_box_m"]);
        let every = TargetKind::Every(role("hunter"));
        assert_eq!(serde_json::to_string(&every).unwrap(), "\"all_hunters\"");
        assert_eq!(serde_json::from_str::<TargetKind>("\"all_hunters\"").unwrap(), every);
        let unknown = serde_json::from_str::<ChannelScope>("\"hunter\"").unwrap_err().to_string();
        assert!(unknown.contains("(\"all\", \"hunted\" or \"none\")"), "{unknown}");
    }

    #[test]
    fn a_role_that_makes_no_sense_is_refused() {
        for (from, to, problem) in [
            ("id = \"hunter\"", "id = \"any\"", "already use that id"),
            ("id = \"hunter\"", "id = \"hunted\"", "two with that id"),
            ("plural = \"Hunters\"", "plural = \"Hunters\"\nholds = \"A map\"", "only one role can hold"),
            ("holds = \"The Box\"", "", "only for a role that holds something"),
        ] {
            let error = changed(from, to).unwrap_err();
            assert!(error.contains(problem), "{to}: {error}");
        }
    }
}
