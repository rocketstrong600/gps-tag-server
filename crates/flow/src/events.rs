//! What the server tells every open page as it happens. A message says that
//! something changed and never what to, so nothing private travels in it: a
//! page reads again what it's allowed to see.
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::Value;

/// Where the stream is served.
pub const PATH: &str = "/api/events";

/// One message on the stream: JSON with its `type`. Each part of a game has
/// messages of its own and reads only those, so none has to know them all.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct LiveEvent(Value);

impl LiveEvent {
    /// `event` as a message. It has to be an enum with `#[serde(tag = "type")]`.
    pub fn new(event: &impl Serialize) -> Self {
        Self(serde_json::to_value(event).expect("a live event is plain data"))
    }

    /// The message as one of `E`'s, if it is one.
    pub fn read<E: DeserializeOwned>(&self) -> Option<E> {
        E::deserialize(&self.0).ok()
    }

    /// Its `type`.
    pub fn name(&self) -> &str {
        self.0["type"].as_str().unwrap_or("unknown")
    }

    /// It in short, for the developer tools: `game_changed(7)`.
    pub fn summary(&self) -> String {
        let fields = self.0.as_object().into_iter().flatten().filter(|(key, _)| *key != "type");
        let said: Vec<_> = fields
            .map(|(_, value)| value.as_str().map_or_else(|| value.to_string(), str::to_owned))
            .collect();
        match said.is_empty() {
            true => self.name().to_string(),
            false => format!("{}({})", self.name(), said.join(":")),
        }
    }
}

/// What changes in any game.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FlowEvent {
    /// A new game is available in the Gamemaster's list.
    GameCreated { game_id: i64 },
    /// A game was deleted or changed phase.
    GameChanged { game_id: i64 },
    /// Discovery also needs to reach browsers with no session yet.
    ActiveGameChanged { previous: Option<i64>, current: Option<i64> },
    SpectatorCodeChanged { game_id: i64 },
    /// A player needs to re-authorize or read a new assignment.
    PlayerChanged,
    /// A new team also changes the scoreboard and team selection lists.
    TeamsChanged { game_id: i64 },
    /// Players or teams in a game changed (signup, confirm, team create/delete, assignment).
    RosterChanged { game_id: i64 },
    /// Any team's score or cash changed.
    ScoresChanged { game_id: i64 },
    /// Timed effects created, paused/resumed, expired, or ended.
    EffectsChanged { game_id: i64 },
    /// Development-only end-to-end latency ping.
    DevPing { seq: u64, sent_at_ms: i64 },
    /// Receiver lagged behind the broadcast buffer: refetch current state.
    Resync,
}

impl From<FlowEvent> for LiveEvent {
    fn from(event: FlowEvent) -> Self {
        Self::new(&event)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_part_reads_only_its_own_messages() {
        #[derive(Debug, Serialize, Deserialize)]
        #[serde(tag = "type", rename_all = "snake_case")]
        enum Other {
            DoorOpened { door: String, game_id: i64 },
        }
        let ours = LiveEvent::from(FlowEvent::GameChanged { game_id: 7 });
        assert_eq!(serde_json::to_string(&ours).unwrap(), r#"{"game_id":7,"type":"game_changed"}"#);
        assert_eq!(ours.read(), Some(FlowEvent::GameChanged { game_id: 7 }));
        assert!(ours.read::<Other>().is_none());

        let theirs = LiveEvent::new(&Other::DoorOpened { door: "north".into(), game_id: 7 });
        assert_eq!(theirs.read::<FlowEvent>(), None);
        assert_eq!((theirs.name(), theirs.summary().as_str()), ("door_opened", "door_opened(north:7)"));
        assert_eq!(LiveEvent::from(FlowEvent::Resync).summary(), "resync");
    }
}
