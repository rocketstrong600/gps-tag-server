//! What the server and the browser both know about a game and who's in it.
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Who puts players on teams.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(sqlx::Type))]
#[cfg_attr(feature = "ssr", sqlx(rename_all = "lowercase"))]
#[serde(rename_all = "lowercase")]
pub enum TeamAllocRule {
    User,
    Admin,
    Auto,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(sqlx::Type))]
#[cfg_attr(feature = "ssr", sqlx(rename_all = "lowercase"))]
#[serde(rename_all = "lowercase")]
pub enum GameStatus {
    Setup,
    Running,
    Paused,
    Completed,
}

impl GameStatus {
    /// Started and not over.
    pub fn under_way(self) -> bool {
        matches!(self, Self::Running | Self::Paused)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(sqlx::FromRow))]
pub struct Game {
    pub id: i64,
    pub game_name: String,
    pub is_active: bool,
    pub status: GameStatus,
    pub team_alloc_rule: TeamAllocRule,
    pub max_teams_rule: Option<i64>,
    pub starting_cash: i64,
    /// IANA zone for the game's clock; `None` = the server's own.
    pub time_zone: Option<String>,
    /// What the rules add to it for everyone to see, sent beside the fields above.
    #[serde(flatten)]
    #[cfg_attr(feature = "ssr", sqlx(skip))]
    pub extra: Map<String, Value>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(sqlx::FromRow))]
pub struct Player {
    pub id: i64,
    pub game_id: i64,
    pub team_id: Option<i64>,
    pub player_name: String,
    pub phone_number: String,
    pub number_confirmed: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(sqlx::FromRow))]
pub struct PublicPlayer {
    pub id: i64,
    pub team_id: Option<i64>,
    pub player_name: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(sqlx::FromRow))]
pub struct Team {
    pub id: i64,
    pub game_id: i64,
    pub team_name: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LobbyRoster {
    pub teams: Vec<Team>,
    pub players: Vec<PublicPlayer>,
    /// Only the signed-in player's own team, never the photo itself.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub photo: Option<TeamPhotoStatus>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(sqlx::FromRow))]
pub struct TeamPhotoStatus {
    pub game_id: i64,
    pub team_id: i64,
    pub version: i64,
    pub ready: bool,
}

/// Long edge a team photo is scaled down to before upload.
pub const TEAM_PHOTO_MAX_EDGE: u32 = 1600;
/// The largest upload taken for one.
pub const TEAM_PHOTO_MAX_BYTES: usize = 6_000_000;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AdminGameRoster {
    /// Team ID to the version the Gamemaster can open.
    pub photos: BTreeMap<i64, i64>,
    pub teams: Vec<Team>,
    pub players: Vec<Player>,
}

/// Where the browser's player is in the active game.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SessionState {
    /// The Gamemaster has to create or activate one.
    NoActiveGame,
    LoggedOut { game: Game },
    /// Signed up, but the phone number isn't confirmed yet.
    PhoneConfirm { game: Game, player: Player },
    GameSetup { game: Game, player: Player },
    /// Running or paused.
    GameRunning { game: Game, player: Player },
    GameCompleted { game: Game, player: Option<Player> },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum AdminHomeState {
    Unauthorized,
    Authorized { games: Vec<Game> },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SpectatorState {
    NeedCode,
    InvalidCode,
    Authorized { game: Game, code: String },
}

/// Explicit presentation role passed by each page so shared browser cookies
/// (e.g., a Gamemaster opening `/spectate/:code` or a player with a stale spectator cookie)
/// never silently escalate or downgrade the projected view.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ViewerMode {
    Admin,
    Spectator,
    Player,
}

/// What a ledger entry adds to or takes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(sqlx::Type))]
#[cfg_attr(feature = "ssr", sqlx(rename_all = "snake_case"))]
#[serde(rename_all = "snake_case")]
pub enum LedgerCurrency {
    Cash,
    /// Points, in whatever the rules count. Stored and sent under the first
    /// game's name for them, whose points are seconds.
    #[cfg_attr(feature = "ssr", sqlx(rename = "time_secs"))]
    #[serde(rename = "time_secs")]
    Score,
}

/// What a ledger write actually did. Score penalties are capped at the team's
/// live score (no debt), so `applied` can be smaller than `requested`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedgerAdjustment {
    pub currency: LedgerCurrency,
    pub requested: i64,
    pub applied: i64,
}

/// One message the server sent, for the Gamemaster's developer tools.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DevBusEventRecord {
    pub seq: u64,
    pub unix_secs: i64,
    pub audience: String,
    pub event_type: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_rules_add_to_a_game_is_sent_beside_its_own_fields() {
        let json = serde_json::json!({
            "id": 3, "game_name": "Night one", "is_active": true, "status": "running",
            "team_alloc_rule": "auto", "max_teams_rule": null, "starting_cash": 50,
            "time_zone": "UTC", "targets_left": 4,
        });
        let game: Game = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(game.extra["targets_left"], 4);
        assert_eq!(serde_json::to_value(&game).unwrap(), json);
    }
}
