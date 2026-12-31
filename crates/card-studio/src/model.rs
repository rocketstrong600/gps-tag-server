//! What the server and its pages say to each other about a game's cards.
use std::{
    collections::BTreeMap,
    ops::{Deref, DerefMut},
};

use flow::model::GameStatus;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    card_table::{CardFace, InstanceId},
    rules::MysteryOdds,
    schema::{
        CardDef, CardKind, CardTemplateDef, ChannelDef, ChannelScope, PackFontDef, PackSummary,
    },
};

/// Largest hand limit the Gamemaster can set.
pub const MAX_HAND_LIMIT: i64 = 50;

/// What the Gamemaster sets for a game's cards. Only they see it, so the odds
/// of a type bought unseen stay out of what every page gets.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GameSettings {
    /// The one cards tell the time in, or the server's own when it's empty.
    pub time_zone: Option<String>,
    pub cards: CardSettings,
}

/// One game's numbers for each of its card types, in their order.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CardSettings(Vec<CardTypeSettings>);

impl CardSettings {
    /// The game's numbers for one type.
    pub fn of(&self, kind: CardKind) -> CardTypeSettings {
        let set = self.iter().find(|s| s.kind == kind);
        set.cloned().unwrap_or_else(|| CardTypeSettings::new(kind))
    }
}

impl FromIterator<CardTypeSettings> for CardSettings {
    fn from_iter<I: IntoIterator<Item = CardTypeSettings>>(types: I) -> Self {
        Self(types.into_iter().collect())
    }
}

impl IntoIterator for CardSettings {
    type Item = CardTypeSettings;
    type IntoIter = std::vec::IntoIter<CardTypeSettings>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

impl Deref for CardSettings {
    type Target = [CardTypeSettings];
    fn deref(&self) -> &[CardTypeSettings] {
        &self.0
    }
}

impl DerefMut for CardSettings {
    fn deref_mut(&mut self) -> &mut [CardTypeSettings] {
        &mut self.0
    }
}

/// One game's numbers for one card type. They start as the type's own.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CardTypeSettings {
    pub kind: CardKind,
    /// `None` = no limit.
    pub hand_limit: Option<i64>,
    /// How many each team is dealt as the game starts.
    pub starting: i64,
    /// What throwing one away costs. -1 turns that off for the game, `None`
    /// means the type never can be.
    pub discard_fee: Option<i64>,
    /// What each spend is worth, for a type bought unseen.
    pub odds: Option<MysteryOdds>,
}

impl CardTypeSettings {
    pub fn new(kind: CardKind) -> Self {
        Self {
            kind,
            hand_limit: kind.hand_limit,
            starting: kind.starting,
            discard_fee: kind.discard_fee,
            odds: kind.odds.clone(),
        }
    }

    /// What throwing one away costs, if it can go at all.
    pub fn fee(&self) -> Option<i64> {
        self.discard_fee.filter(|&fee| fee >= 0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(sqlx::Type))]
#[cfg_attr(feature = "ssr", sqlx(rename_all = "snake_case"))]
#[serde(rename_all = "snake_case")]
pub enum TimedEffectKind {
    /// From a card played against the team it's on. Who played it stays
    /// secret until it ends.
    #[cfg_attr(feature = "ssr", sqlx(rename = "curse"))]
    #[serde(rename = "curse")]
    Hostile,
    /// From a card its own team is using.
    #[cfg_attr(feature = "ssr", sqlx(rename = "powerup"))]
    #[serde(rename = "powerup")]
    Helpful,
    ChannelCooldown,
    Immunity,
    Other,
}

impl TimedEffectKind {
    /// What `card`'s own effects are.
    pub fn of(card: CardKind) -> Self {
        if card.hostile { Self::Hostile } else { Self::Helpful }
    }

    /// The one stored and sent as `word`.
    pub fn find(word: &str) -> Option<Self> {
        let all = [Self::Hostile, Self::Helpful, Self::ChannelCooldown, Self::Immunity, Self::Other];
        all.into_iter().find(|kind| kind.as_str() == word)
    }

    /// As stored and sent.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hostile => "curse",
            Self::Helpful => "powerup",
            Self::ChannelCooldown => "channel_cooldown",
            Self::Immunity => "immunity",
            Self::Other => "other",
        }
    }

    /// Its badge: the name of the game's type for such cards, if it has one.
    pub fn label(self) -> &'static str {
        let named = |kind: Option<CardKind>| kind.map_or("Effect", |kind| &kind.card_type().name);
        match self {
            Self::Hostile => named(CardKind::first(|t| t.hostile)),
            Self::Helpful => named(CardKind::first(|t| t.is_helpful())),
            Self::ChannelCooldown => "Cooldown",
            Self::Immunity => "Reminder",
            Self::Other => "Effect",
        }
    }
}

/// Something a team learned from a card. Only that team and the Gamemasters
/// can read it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub id: i64,
    pub title: String,
    /// What the team was told, in words.
    pub summary: String,
    pub created_at: i64,
    /// The same thing to draw on the card: what the game's rules say of it. A
    /// team's proof is [`SHARED_PROOF`] in `kind`, beside a
    /// [`SharedProof`](crate::card_table::SharedProof).
    pub finding: Value,
    /// The card it came from, to draw it on. `None` once the card is gone
    /// from the game.
    pub face: Option<CardFace>,
}

/// The kind of a [`Report`] that's proof another team sent.
pub const SHARED_PROOF: &str = "shared_evidence";

/// One attempt waiting for the Gamemaster, and the card it's for.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CardReview {
    pub attempt: proof::model::ReviewItem,
    /// Who had the thing one team holds at the time, even if it has since
    /// changed hands.
    pub holder: Option<i64>,
    /// The card as the team holds it.
    pub face: CardFace,
    pub card_title: String,
    /// The checkpoint's label, on a card with several.
    pub step: Option<String>,
}

/// A channel in one game: its pack's, with what the Gamemaster changed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameChannelConfig {
    pub channel_key: String,
    pub name: String,
    pub description: String,
    pub icon: Option<String>,
    pub color: String,
    pub applies_to: ChannelScope,
    pub max_active: u8,
    pub cooldown_secs: u32,
    /// End this channel's cards and reset its cooldown when what one team
    /// holds changes hands.
    pub clears_on_handoff: bool,
    pub merge_into: Option<String>,
    pub source_packs: Vec<String>,
    pub is_overridden: bool,
}

/// What the Gamemaster picks a game's packs from, before it starts.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GamePackSetupState {
    pub game_id: i64,
    pub status: GameStatus,
    pub available_packs: Vec<PackSummary>,
    pub enabled_pack_ids: Vec<String>,
    pub channels: Vec<GameChannelConfig>,
    /// The enabled packs' standing cards, which the game can leave out.
    pub standing_cards: Vec<StandingCardSetup>,
}

/// A standing card in an enabled pack: every team holds it all game, unless
/// the Gamemaster leaves it out of this game.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StandingCardSetup {
    pub pack_id: String,
    pub card_id: String,
    pub title: String,
    pub body: String,
    pub included: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SnapshottedCardItem {
    pub id: i64,
    pub pack_id: String,
    pub card: CardDef,
    pub template: CardTemplateDef,
    pub fonts: BTreeMap<String, PackFontDef>,
    pub channel: Option<ChannelDef>,
}

/// What refreshing a running game's packs changed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackRefresh {
    pub updated: usize,
    pub added: Vec<String>,
}

/// The cards a started game plays with.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GamePackSnapshot {
    pub game_id: i64,
    pub pack_ids: Vec<String>,
    /// How many cards it has of each type.
    pub kinds: BTreeMap<CardKind, usize>,
    pub channels: Vec<GameChannelConfig>,
    pub cards: Vec<SnapshottedCardItem>,
}

/// A card in a game's snapshot that the Gamemaster can grant.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GameCard {
    pub game_card_id: i64,
    pub pack_id: String,
    pub card: CardDef,
    /// Copies in the deck or discard pile, for a type that runs out.
    pub available: u32,
}

/// A backfire still in play on the team that bought it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackfireAlert {
    pub team_id: i64,
    pub instance_id: InstanceId,
    pub title: String,
}
