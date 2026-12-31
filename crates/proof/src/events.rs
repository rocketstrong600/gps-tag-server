//! What pages are told about proof, and what each message makes stale.
use flow::{events::LiveEvent, live::FeedKey};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ProofEvent {
    /// Evidence entered or left the Gamemasters' review queue. Gamemasters only.
    ReviewQueueChanged { game_id: i64 },
}

impl From<ProofEvent> for LiveEvent {
    fn from(event: ProofEvent) -> Self {
        Self::new(&event)
    }
}

/// What the pages about proof read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProofFeed {
    /// What waits for the Gamemaster in a game.
    ReviewQueue(i64),
}

impl From<ProofFeed> for FeedKey {
    fn from(feed: ProofFeed) -> Self {
        match feed {
            ProofFeed::ReviewQueue(game) => Self("review_queue", game, 0),
        }
    }
}

/// What `event` makes stale. A game adds this to what it gives
/// [`provide_live_events`](flow::live::provide_live_events).
pub fn stale(event: &LiveEvent) -> Vec<FeedKey> {
    match event.read() {
        Some(ProofEvent::ReviewQueueChanged { game_id }) => vec![ProofFeed::ReviewQueue(game_id).into()],
        None => vec![],
    }
}
