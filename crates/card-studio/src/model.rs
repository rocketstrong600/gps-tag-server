//! What the server and its pages say to each other about a game's cards.
use std::ops::{Deref, DerefMut};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{card_table::CardFace, rules::MysteryOdds, schema::CardKind};

/// Largest hand limit the Gamemaster can set.
pub const MAX_HAND_LIMIT: i64 = 50;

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
