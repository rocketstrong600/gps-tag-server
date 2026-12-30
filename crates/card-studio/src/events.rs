//! What pages are told about cards, and what each message makes stale.
use flow::{
    events::{FlowEvent, LiveEvent},
    live::FeedKey,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CardEvent {
    /// The packs a game plays with changed, or what a pack says did.
    PacksChanged { game_id: i64 },
    /// A team's cards, what they've proved or the card they have to finish
    /// changed. Sent to that team and the Gamemasters only; the cards
    /// themselves come back through an authorized read.
    HandChanged { game_id: i64, team_id: i64 },
    /// A team learned something from a card. Sent to that team and the
    /// Gamemasters only.
    IntelChanged { game_id: i64, team_id: i64 },
    /// Pending manual work for the Gamemasters only.
    CardNoticesChanged { game_id: i64 },
    /// Cards left or rejoined the shared draw piles, so every team's pile
    /// counts and shop odds may have moved.
    DecksChanged { game_id: i64 },
}

impl From<CardEvent> for LiveEvent {
    fn from(event: CardEvent) -> Self {
        Self::new(&event)
    }
}

/// What the card screens read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardFeed {
    Packs(i64),
    /// One team's cards. The Gamemaster's view keys each team panel on its own
    /// team.
    Hand { game_id: i64, team_id: i64 },
    /// Anything every table in a game reads: the shared piles, roles, locks,
    /// card-backed effects and the game phase.
    Decks(i64),
    CardNotices(i64),
    /// What one team has learned from its cards.
    Intel { game_id: i64, team_id: i64 },
    /// What any team in a game has.
    GameIntel(i64),
}

impl From<CardFeed> for FeedKey {
    fn from(feed: CardFeed) -> Self {
        match feed {
            CardFeed::Packs(game) => Self("packs", game, 0),
            CardFeed::Hand { game_id, team_id } => Self("hand", game_id, team_id),
            CardFeed::Decks(game) => Self("decks", game, 0),
            CardFeed::CardNotices(game) => Self("card_notices", game, 0),
            CardFeed::Intel { game_id, team_id } => Self("intel", game_id, team_id),
            CardFeed::GameIntel(game) => Self("game_intel", game, 0),
        }
    }
}

/// What `event` makes stale on the card screens. A game adds this to what it
/// gives [`provide_live_events`](flow::live::provide_live_events).
pub fn stale(event: &LiveEvent) -> Vec<FeedKey> {
    let ours = event.read().map(ours).unwrap_or_default();
    let of_flows = event.read().map(of_flows).unwrap_or_default();
    [ours, of_flows].concat().into_iter().map(FeedKey::from).collect()
}

fn ours(event: CardEvent) -> Vec<CardFeed> {
    use CardFeed::*;
    match event {
        CardEvent::PacksChanged { game_id } => vec![Packs(game_id)],
        CardEvent::HandChanged { game_id, team_id } => vec![Hand { game_id, team_id }],
        CardEvent::IntelChanged { game_id, team_id } => vec![Intel { game_id, team_id }, GameIntel(game_id)],
        CardEvent::CardNoticesChanged { game_id } => vec![CardNotices(game_id)],
        CardEvent::DecksChanged { game_id } => vec![Decks(game_id)],
    }
}

fn of_flows(event: FlowEvent) -> Vec<CardFeed> {
    use CardFeed::*;
    match event {
        FlowEvent::ActiveGameChanged { previous, current } => [previous, current].into_iter().flatten().map(Decks).collect(),
        // An effect ending also takes its card off the table.
        FlowEvent::GameChanged { game_id } | FlowEvent::EffectsChanged { game_id } => vec![Decks(game_id)],
        _ => vec![],
    }
}
