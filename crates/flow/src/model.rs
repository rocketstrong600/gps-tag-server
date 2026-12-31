//! What the server and the browser both know about a game and who's in it.
use std::collections::BTreeMap;

use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{Map, Value};

/// `fields` as something the rules can add to one of the types here, which
/// have an `extra` for it.
pub fn to_extra(fields: &impl Serialize) -> Map<String, Value> {
    match serde_json::to_value(fields) {
        Ok(Value::Object(fields)) => fields,
        _ => Map::new(),
    }
}

/// What the rules added, back in a type of their own. Empty when it isn't all
/// there.
pub fn from_extra<T: DeserializeOwned + Default>(extra: &Map<String, Value>) -> T {
    serde_json::from_value(Value::Object(extra.clone())).unwrap_or_default()
}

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
    /// The signed-in player's own team's.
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
    LoggedOut {
        /// Only a browser with the game's invite is told which it is.
        game: Option<Game>,
        /// New players can still sign up.
        open: bool,
        /// It has an invite, but to another game or from before the code was changed.
        wrong_invite: bool,
    },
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

/// A game on the Gamemaster's page.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum AdminGameState {
    Unauthorized,
    NotFound,
    Authorized {
        game: Box<Game>,
        invite_code: String,
        spectator_code: String,
        /// What the rules show the Gamemaster only, sent beside the fields above.
        #[serde(flatten)]
        private: Map<String, Value>,
    },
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

/// How a game stands, as one viewer may see it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Scoreboard {
    pub game_id: i64,
    pub status: GameStatus,
    /// The server's time when it was read, in Unix seconds, to set clocks by.
    pub server_now: i64,
    /// The highest score first.
    pub teams: Vec<TeamScore>,
    /// What the rules add to it, sent beside the fields above.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// A team's line on the scoreboard.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TeamScore {
    pub team_id: i64,
    pub team_name: String,
    /// From the ledger and from play, up to `rising_since` if that's set.
    pub points: i64,
    /// When play began giving it a point a second, if it's doing so now.
    pub rising_since: Option<i64>,
    /// `None` when it's not for this viewer to know.
    pub cash: Option<i64>,
    /// What the rules add to it, sent beside the fields above.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl TeamScore {
    /// Its score at `now`. Never below zero.
    pub fn total(&self, now: i64) -> i64 {
        let rise = self.rising_since.map_or(0, |since| (now - since).max(0));
        self.points.saturating_add(rise).max(0)
    }
}

/// What something means, for the colour it's shown in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tone {
    #[default]
    Muted,
    Cyan,
    Emerald,
    Amber,
    Rose,
}

/// Something that happened in a game, in words for whoever reads it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogEntry {
    /// No other entry in the game has it. Puts those of one second in order.
    pub key: String,
    pub timestamp: i64,
    /// Which of the log's filters it's under: [`ECONOMY`], [`EFFECT`], or a
    /// word of the rules' own.
    pub category: String,
    /// The team its title names, whose photo goes beside it.
    pub team_id: Option<i64>,
    pub badge: String,
    pub title: String,
    pub detail: String,
    pub tone: Tone,
}

/// Cash and points.
pub const ECONOMY: &str = "economy";
/// Timers.
pub const EFFECT: &str = "effect";

/// Where a timer is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(sqlx::Type))]
#[cfg_attr(feature = "ssr", sqlx(rename_all = "lowercase"))]
#[serde(rename_all = "lowercase")]
pub enum TimerStatus {
    Active,
    Expired,
    /// The team it was on broke its rule.
    Violated,
    Cancelled,
}

impl TimerStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Expired => "expired",
            Self::Violated => "violated",
            Self::Cancelled => "cancelled",
        }
    }
}

/// A timer, as one viewer may see it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(sqlx::FromRow))]
pub struct TimerView {
    pub id: i64,
    /// What sort of timer it is, and which of that sort: the game's own words.
    pub kind: String,
    pub effect_type: String,
    pub label: String,
    pub instructions: Option<String>,
    pub consequence: Option<String>,
    /// The team it's on, or everyone.
    pub target_team_id: Option<i64>,
    pub target_team_name: Option<String>,
    /// The team it came from.
    pub source_team_id: Option<i64>,
    /// 0 for one that only ends when something ends it.
    pub duration_secs: i64,
    /// What it had left at `started_at`, or has while it's stopped.
    pub remaining_secs: i64,
    pub started_at: Option<i64>,
    pub status: TimerStatus,
    pub created_at: i64,
    pub ended_at: Option<i64>,
    #[cfg_attr(feature = "ssr", sqlx(skip))]
    pub badge: String,
    #[cfg_attr(feature = "ssr", sqlx(skip))]
    pub tone: Tone,
    /// Who it came from, such as "from Blue".
    #[cfg_attr(feature = "ssr", sqlx(skip))]
    pub origin: Option<String>,
    /// The Gamemaster can say that the team broke its rule.
    #[cfg_attr(feature = "ssr", sqlx(skip))]
    pub breakable: bool,
    /// This viewer's page shows it somewhere better, so the list of what's on
    /// their team leaves it out.
    #[cfg_attr(feature = "ssr", sqlx(skip))]
    pub elsewhere: bool,
}

/// What happened in a game, and the timers going, as one viewer may see them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameLog {
    pub game_id: i64,
    pub status: GameStatus,
    pub server_now: i64,
    pub active_effects: Vec<TimerView>,
    /// The newest first.
    pub entries: Vec<LogEntry>,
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

    #[test]
    fn a_score_can_rise_by_itself_but_never_shows_below_zero() {
        let team = |points, rising_since| TeamScore {
            team_id: 1,
            team_name: "Red".into(),
            points,
            rising_since,
            cash: None,
            extra: Map::new(),
        };
        assert_eq!(team(40, None).total(1000), 40);
        assert_eq!(team(-30, None).total(1000), 0);
        assert_eq!(team(-30, Some(900)).total(1000), 70);
        // This page's clock is behind the server's.
        assert_eq!(team(5, Some(1001)).total(1000), 5);
    }
}
