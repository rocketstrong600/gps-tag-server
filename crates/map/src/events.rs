//! What pages are told about the map, and what each message makes stale.
use flow::{events::LiveEvent, live::FeedKey};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum MapEvent {
    /// The Gamemaster drew, renamed, restacked or removed a sector.
    SectorsChanged { game_id: i64 },
}

impl From<MapEvent> for LiveEvent {
    fn from(event: MapEvent) -> Self {
        Self::new(&event)
    }
}

/// What the pages with a map read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MapFeed {
    /// A game's sectors.
    Sectors(i64),
}

impl From<MapFeed> for FeedKey {
    fn from(feed: MapFeed) -> Self {
        match feed {
            MapFeed::Sectors(game) => Self("sectors", game, 0),
        }
    }
}

/// What `event` makes stale. A game adds this to what it gives
/// [`provide_live_events`](flow::live::provide_live_events).
pub fn stale(event: &LiveEvent) -> Vec<FeedKey> {
    match event.read() {
        Some(MapEvent::SectorsChanged { game_id }) => vec![MapFeed::Sectors(game_id).into()],
        None => vec![],
    }
}
