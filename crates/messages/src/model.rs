//! Messages as pages and the server know them.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(sqlx::Type))]
#[cfg_attr(feature = "ssr", sqlx(rename_all = "lowercase"))]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    Sms,
    Call,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(sqlx::Type))]
#[cfg_attr(feature = "ssr", sqlx(rename_all = "lowercase"))]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Pending,
    Sending,
    Sent,
    Failed,
}

/// A text or call, as the queue keeps it.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(sqlx::FromRow))]
pub struct Item {
    pub is_verification: bool,
    pub id: i64,
    pub game_id: Option<i64>,
    pub channel: Channel,
    pub to_number: String,
    /// The text, or the name of the voice clip.
    pub body: String,
    pub fallback_sms: Option<String>,
    pub status: Status,
    pub attempts: i64,
    pub max_attempts: i64,
    pub created_at: i64,
    pub sent_at: Option<i64>,
    pub last_error: Option<String>,
}

/// Why a sign-up code still waiting to be sent was dropped: the number has
/// been confirmed, or the player asked for another.
pub const CODE_NOT_NEEDED: &str = "Verification no longer needed";

/// The newest texts and calls, with the server's time to work out their age.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Recent {
    pub now: i64,
    pub entries: Vec<Entry>,
}

/// A text or call and who it's to, while they're still in the game.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(sqlx::FromRow))]
pub struct Entry {
    #[cfg_attr(feature = "ssr", sqlx(flatten))]
    #[serde(flatten)]
    pub item: Item,
    pub player_name: Option<String>,
    pub team_name: Option<String>,
}

/// One text the Gamemaster sent to a team, with each player's delivery.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamMessage {
    pub body: String,
    pub created_at: i64,
    pub recipients: Vec<Recipient>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recipient {
    pub comms_id: i64,
    pub player_name: String,
    pub status: Status,
    pub last_error: Option<String>,
}

/// The longest text to a team: three SMS segments.
pub const TEAM_MESSAGE_MAX: usize = 450;
/// Put before a text to a team, so players know who sent it: it comes from a
/// number they won't have saved.
pub const TEAM_MESSAGE_PREFIX: &str = "Gamemaster: ";
