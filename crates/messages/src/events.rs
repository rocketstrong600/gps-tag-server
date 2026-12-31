//! What pages are told about messages, and what each makes stale.
use flow::{events::LiveEvent, live::FeedKey};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum MessageEvent {
    /// A message was queued, sent or given up on. Gamemasters only.
    CommsChanged,
}

impl From<MessageEvent> for LiveEvent {
    fn from(event: MessageEvent) -> Self {
        Self::new(&event)
    }
}

/// What the pages about messages read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageFeed {
    /// The queue, every game's.
    Comms,
}

impl From<MessageFeed> for FeedKey {
    fn from(feed: MessageFeed) -> Self {
        match feed {
            MessageFeed::Comms => Self("comms", 0, 0),
        }
    }
}

/// What `event` makes stale. A game adds this to what it gives
/// [`provide_live_events`](flow::live::provide_live_events).
pub fn stale(event: &LiveEvent) -> Vec<FeedKey> {
    match event.read() {
        Some(MessageEvent::CommsChanged) => vec![MessageFeed::Comms.into()],
        None => vec![],
    }
}
