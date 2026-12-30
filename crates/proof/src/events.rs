//! What pages are told about proof.
use flow::events::LiveEvent;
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
