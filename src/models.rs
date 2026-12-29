use std::collections::BTreeMap;

use card_studio::{
    card_table::{CardFace, SharedProof},
    decision::CheckOutcome,
    gps::Heat,
    rules::MysteryOdds,
};
use serde::{Deserialize, Serialize};

use crate::card_packs::{
    CardDef, CardKind, CardTemplateDef, ChannelDef, ChannelScope, PackFontDef, PackSummary,
};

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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(sqlx::FromRow))]
pub struct GameSession {
    pub id: i64,
    pub game_name: String,
    pub is_active: bool,
    pub status: GameStatus,
    pub team_alloc_rule: TeamAllocRule,
    pub max_teams_rule: Option<i64>,
    pub hunted_team_id: Option<i64>,
    pub tag_immunity_secs: i64,
    pub starting_cash: i64,
    /// IANA zone for the game clock; `None` = `Config.toml` `time_zone`.
    pub time_zone: Option<String>,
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

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AdminGameRoster {
    /// Team ID to the version the Gamemaster can open.
    pub photos: BTreeMap<i64, i64>,
    pub teams: Vec<Team>,
    pub players: Vec<Player>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SessionState {
    NoActiveGame, // No active Game log in to admin page to create one.
    LoggedOut {
        game: GameSession,
    }, // Login or create a new player
    PhoneConfirm {
        game: GameSession,
        player: Player,
    }, // Player Created but not confirmed
    GameSetup {
        game: GameSession,
        player: Player,
    }, // Player Logged in but Game is in configuration stage
    GameRunning {
        game: GameSession,
        player: Player,
    }, // Player Logged in and game is running
    GameCompleted {
        game: GameSession,
        player: Option<Player>,
    }, // Game has completed show scores or extra info if logged in
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum AdminHomeState {
    Unauthorized,
    Authorized { games: Vec<GameSession> },
}

/// Setup-only controls for the GM. Keep the shop curve out of public game data.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GameSettings {
    pub time_zone: Option<String>,
    /// One for each of the game's card types, in its order.
    pub cards: Vec<CardTypeSettings>,
}

impl GameSettings {
    /// The game's numbers for one type.
    pub fn of(&self, kind: CardKind) -> CardTypeSettings {
        let set = self.cards.iter().find(|s| s.kind == kind);
        set.cloned().unwrap_or_else(|| CardTypeSettings::new(kind))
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

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum AdminGameState {
    Unauthorized,
    NotFound,
    Authorized {
        game: Box<GameSession>,
        settings: GameSettings,
        spectator_code: String,
        claim_code: String,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum ClaimPageState {
    NeedLogin {
        game_name: String,
    },
    NeedPhoneConfirm,
    InvalidOrExpired,
    GameNotRunning {
        game_name: String,
        status: GameStatus,
    },
    NotOnTeam,
    /// The team must finish `card` first, or pick a challenge while it's `None`.
    ChallengeLocked {
        card: Option<i64>,
        /// Name of a claim-blocking card/curse when not a mandatory challenge.
        #[serde(default)]
        reason: Option<String>,
        /// Destination summary (e.g. `"Harbour · 30 m"`) when the blocking card has a GPS target.
        #[serde(default)]
        destination: Option<String>,
    },
    AlreadyHunted {
        team_name: String,
    },
    ImmunityActive {
        server_now: i64,
        remaining_secs: i64,
    },
    ReadyToClaim {
        game_name: String,
        team_name: String,
        code: String,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SpectatorBoxInfo {
    pub box_id: String,
    pub online: bool,
    pub last_seen_unix: i64,
    pub fix: Option<box_proto::BoxGnssFix>,
    pub ribbon_pulled: bool,
    pub active_curse_ids: Vec<i64>,
    pub recent_events: Vec<box_proto::BoxEventEnvelope>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SpectatorState {
    NeedCode,
    InvalidCode,
    Authorized { game: GameSession, code: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(sqlx::Type))]
#[cfg_attr(feature = "ssr", sqlx(rename_all = "snake_case"))]
#[serde(rename_all = "snake_case")]
pub enum HoldStartReason {
    GameStart,
    Claim,
    Resume,
    AdminOverride,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(sqlx::Type))]
#[cfg_attr(feature = "ssr", sqlx(rename_all = "snake_case"))]
#[serde(rename_all = "snake_case")]
pub enum HoldEndReason {
    Claimed,
    Paused,
    Completed,
    AdminOverride,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(sqlx::FromRow))]
pub struct BoxHold {
    pub id: i64,
    pub game_id: i64,
    pub team_id: i64,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub start_reason: HoldStartReason,
    pub end_reason: Option<HoldEndReason>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamScore {
    pub team_id: i64,
    pub team_name: String,
    /// Total closed hold seconds already banked in `box_holds`.
    pub banked_secs: i64,
    /// Unix timestamp (`started_at`) if this team currently has an open hold span.
    pub holding_since: Option<i64>,
    /// Net bonus/penalty seconds from `team_ledger` (`currency = 'time_secs'`).
    pub bonus_secs: i64,
    /// Current team cash balance (`None` when hidden from opposing player teams).
    pub cash: Option<i64>,
    /// Count of currently active curses on this team (always visible, anonymised).
    pub active_curse_count: i64,
    pub is_hunted: bool,
    pub hold_count: i64,
}

impl TeamScore {
    pub fn total_secs(&self, now: i64) -> i64 {
        self.banked_secs
            .saturating_add(self.holding_since.map_or(0, |s| (now - s).max(0)))
            .saturating_add(self.bonus_secs)
            .max(0)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Scoreboard {
    pub immunity_remaining_secs: i64,
    pub game_id: i64,
    pub status: GameStatus,
    pub hunted_team_id: Option<i64>,
    /// Server Unix epoch seconds when this snapshot was built (for client clock-skew adjustment).
    pub server_now: i64,
    pub teams: Vec<TeamScore>,
    pub history: Vec<BoxHold>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(sqlx::Type))]
#[cfg_attr(feature = "ssr", sqlx(rename_all = "snake_case"))]
#[serde(rename_all = "snake_case")]
pub enum LedgerCurrency {
    Cash,
    TimeSecs,
}

/// What a ledger write actually did. Time penalties are capped at the team's live
/// score (no time debt), so `applied` can be smaller than `requested`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedgerAdjustment {
    pub currency: LedgerCurrency,
    pub requested: i64,
    pub applied: i64,
}

/// What a ledger entry was for, stored and sent as one word: the ones below,
/// or a card type's id.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum LedgerSourceType {
    StartingCash,
    Radar,
    Shop,
    Discard,
    Admin,
    /// A card of this type did it.
    Card(CardKind),
}

impl LedgerSourceType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::StartingCash => "starting_cash",
            Self::Radar => "radar",
            Self::Shop => "shop",
            Self::Discard => "discard",
            Self::Admin => "admin",
            Self::Card(kind) => &kind.card_type().id,
        }
    }

    /// The entry's badge in the log.
    pub fn label(self) -> &'static str {
        match self {
            Self::StartingCash => "Start",
            Self::Radar => "Radar",
            Self::Shop => "Shop",
            Self::Discard => "Discard",
            Self::Admin => "Gamemaster",
            Self::Card(kind) => &kind.card_type().name,
        }
    }
}

impl From<LedgerSourceType> for String {
    fn from(source: LedgerSourceType) -> Self {
        source.as_str().into()
    }
}

impl TryFrom<String> for LedgerSourceType {
    type Error = String;
    fn try_from(word: String) -> Result<Self, String> {
        let fixed = [Self::StartingCash, Self::Radar, Self::Shop, Self::Discard, Self::Admin];
        let mut known = fixed.into_iter().chain(CardKind::all().map(Self::Card));
        known.find(|source| source.as_str() == word).ok_or_else(|| format!("Unknown ledger source '{word}'"))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(sqlx::FromRow))]
pub struct TeamLedgerEntry {
    pub id: i64,
    pub game_id: i64,
    pub team_id: i64,
    pub currency: LedgerCurrency,
    pub delta: i64,
    pub reason: String,
    #[cfg_attr(feature = "ssr", sqlx(try_from = "String"))]
    pub source_type: LedgerSourceType,
    pub source_id: Option<i64>,
    pub created_at: i64,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(sqlx::Type))]
#[cfg_attr(feature = "ssr", sqlx(rename_all = "lowercase"))]
#[serde(rename_all = "lowercase")]
pub enum TimedEffectStatus {
    Active,
    Expired,
    Violated,
    Cancelled,
}

/// Role-filtered view of a `timed_effects` row.
/// Respects Curse Anonymity Until Expiry: while `kind == Curse && status == Active`,
/// `source_team_*` is stripped for the cursed target, and both curse identity and caster
/// are redacted for other teams/spectators until the curse ends.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimedEffectView {
    pub id: i64,
    pub game_id: i64,
    pub kind: TimedEffectKind,
    pub effect_type: String,
    pub label: String,
    pub instructions: Option<String>,
    pub consequence: Option<String>,
    pub channel_key: Option<String>,
    pub target_team_id: Option<i64>,
    pub target_team_name: Option<String>,
    pub source_team_id: Option<i64>,
    pub source_team_name: Option<String>,
    pub duration_secs: i64,
    pub remaining_secs: i64,
    /// Set when actively counting down (`GameStatus::Running`); `None` when paused or ended.
    pub started_at: Option<i64>,
    pub status: TimedEffectStatus,
    pub created_at: i64,
    pub ended_at: Option<i64>,
    /// True when the curse identity was redacted for this viewer (active curse on another team).
    pub is_identity_redacted: bool,
    /// True when the caster was redacted for this viewer (active curse).
    pub is_caster_redacted: bool,
    /// This viewer already sees the effect as a seal in their hand.
    #[serde(default)]
    pub on_card: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GameLogCategory {
    Hold,
    Economy,
    Effect,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GameLogEntry {
    pub key: String,
    pub timestamp: i64,
    pub category: GameLogCategory,
    pub badge: String,
    pub title: String,
    pub detail: String,
    pub tone: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GameLogSnapshot {
    pub game_id: i64,
    pub status: GameStatus,
    pub server_now: i64,
    pub teams: Vec<Team>,
    pub active_effects: Vec<TimedEffectView>,
    pub entries: Vec<GameLogEntry>,
}

/// Wire events pushed from `/api/events` (SSE) to connected browsers.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerEvent {
    /// A new game is available in the GM list.
    GameCreated {
        game_id: i64,
    },
    /// A game was deleted or changed phase.
    GameChanged {
        game_id: i64,
    },
    /// Discovery also needs to reach browsers with no session yet.
    ActiveGameChanged {
        previous: Option<i64>,
        current: Option<i64>,
    },
    /// The holder and rolling claim code changed together.
    Handoff {
        game_id: i64,
    },
    /// Invalidation only. Never send an access code on the stream.
    ClaimCodeChanged {
        game_id: i64,
    },
    SpectatorCodeChanged {
        game_id: i64,
    },
    PacksChanged {
        game_id: i64,
    },
    /// A player needs to re-authorize or read a new assignment.
    PlayerChanged,
    /// A new team also changes the scoreboard and team selection lists.
    TeamsChanged {
        game_id: i64,
    },
    CommsChanged,
    /// Players or teams in a game changed (signup, confirm, team create/delete, assignment).
    RosterChanged {
        game_id: i64,
    },
    /// Box ownership, hold ledger, or economy ledger changed.
    ScoresChanged {
        game_id: i64,
    },
    /// Timed effects (curses, power-ups, cooldowns) created, paused/resumed, expired, or ended.
    EffectsChanged {
        game_id: i64,
    },
    /// A team's cards, checkpoints or mandatory lock changed. Sent to that team and
    /// the Gamemasters only; the cards themselves come back through an authorized read.
    HandChanged {
        game_id: i64,
        team_id: i64,
    },
    /// A team learned something from a card (a reading, a sighting, a
    /// teammate's proof). Sent to that team and the Gamemasters only.
    IntelChanged {
        game_id: i64,
        team_id: i64,
    },
    /// Pending manual work for the Gamemasters only.
    CardNoticesChanged {
        game_id: i64,
    },
    /// Evidence entered or left the Gamemasters' review queue. Gamemasters only.
    ReviewQueueChanged {
        game_id: i64,
    },
    /// The Gamemaster drew, renamed, restacked or removed an *Echo* sector.
    SectorsChanged {
        game_id: i64,
    },
    /// Cards left or rejoined the shared draw piles, so every team's pile counts
    /// and shop odds may have moved.
    DecksChanged {
        game_id: i64,
    },
    /// A hardware box updated its status, telemetry, or emitted an event (Admins + active game Spectators).
    BoxUpdated {
        box_id: String,
    },
    /// Development-only end-to-end latency ping (`dev_mode = true`).
    DevPing {
        seq: u64,
        sent_at_ms: i64,
    },
    /// Receiver lagged behind the broadcast buffer — refetch current state.
    Resync,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(sqlx::Type))]
#[cfg_attr(feature = "ssr", sqlx(rename_all = "lowercase"))]
#[serde(rename_all = "lowercase")]
pub enum CommsChannel {
    Sms,
    Call,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(sqlx::Type))]
#[cfg_attr(feature = "ssr", sqlx(rename_all = "lowercase"))]
#[serde(rename_all = "lowercase")]
pub enum CommsStatus {
    Pending,
    Sending,
    Sent,
    Failed,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(sqlx::FromRow))]
pub struct CommsItem {
    pub is_verification: bool,
    pub id: i64,
    pub game_id: Option<i64>,
    pub channel: CommsChannel,
    pub to_number: String,
    pub body: String,
    pub fallback_sms: Option<String>,
    pub status: CommsStatus,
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
pub struct CommsList {
    pub now: i64,
    pub entries: Vec<CommsEntry>,
}

/// A text or call and who it's to, while they're still in the game.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(sqlx::FromRow))]
pub struct CommsEntry {
    #[cfg_attr(feature = "ssr", sqlx(flatten))]
    #[serde(flatten)]
    pub item: CommsItem,
    pub player_name: Option<String>,
    pub team_name: Option<String>,
}

/// One text the Gamemaster sent to a team, with each player's delivery.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamMessage {
    pub body: String,
    pub created_at: i64,
    pub recipients: Vec<TeamMessageRecipient>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamMessageRecipient {
    pub comms_id: i64,
    pub player_name: String,
    pub status: CommsStatus,
    pub last_error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioClipInfo {
    pub name: String,
    pub sha256: String,
    pub size_bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameChannelConfig {
    pub channel_key: String,
    pub name: String,
    pub description: String,
    pub icon: Option<String>,
    pub color: String,
    pub applies_to: ChannelScope,
    pub max_active: u8,
    pub cooldown_secs: u32,
    /// End this channel's curses and reset its cooldown when The Box changes hands.
    pub clears_on_handoff: bool,
    pub merge_into: Option<String>,
    pub source_packs: Vec<String>,
    pub is_overridden: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GamePackSetupState {
    pub game_id: i64,
    pub status: GameStatus,
    pub available_packs: Vec<PackSummary>,
    pub enabled_pack_ids: Vec<String>,
    pub channels: Vec<GameChannelConfig>,
    /// The enabled packs' standing cards, which the game can leave out.
    pub standing_cards: Vec<StandingCardSetup>,
}

/// A standing card in an enabled pack: every team holds it all game, unless
/// the Gamemaster leaves it out of this game.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StandingCardSetup {
    pub pack_id: String,
    pub card_id: String,
    pub title: String,
    pub body: String,
    pub included: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SnapshottedCardItem {
    pub id: i64,
    pub pack_id: String,
    pub card: CardDef,
    pub template: CardTemplateDef,
    pub fonts: BTreeMap<String, PackFontDef>,
    pub channel: Option<ChannelDef>,
}

/// What refreshing a running game's packs changed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackRefresh {
    pub updated: usize,
    pub added: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GamePackSnapshot {
    pub game_id: i64,
    pub pack_ids: Vec<String>,
    /// How many cards it has of each type.
    pub kinds: BTreeMap<CardKind, usize>,
    pub channels: Vec<GameChannelConfig>,
    pub cards: Vec<SnapshottedCardItem>,
}

/// Explicit presentation role passed by each page so shared browser cookies
/// (e.g., GM opening `/spectate/:code` or a player with a stale spectator cookie)
/// never silently escalate or downgrade the projected view.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ViewerMode {
    Admin,
    Spectator,
    Player,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DevCheckStatus {
    Pass,
    Warn,
    Fail,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DevInvariantCheck {
    pub name: String,
    pub status: DevCheckStatus,
    pub detail: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DevBusEventRecord {
    pub seq: u64,
    pub unix_secs: i64,
    pub audience: String,
    pub event_type: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DevDiagnosticsSnapshot {
    pub server_now: i64,
    pub sse_subscribers: usize,
    pub sse_emitted_total: u64,
    pub sse_lagged_total: u64,
    pub db_pool_size: u32,
    pub db_pool_idle: usize,
    pub checks: Vec<DevInvariantCheck>,
    pub recent_bus_events: Vec<DevBusEventRecord>,
}

/// Something a team learned from a card: a bearing, a reading, a place, or
/// proof another team sent for a card this one played. Only that team and
/// the Gamemasters can read it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct IntelReport {
    pub id: i64,
    pub title: String,
    /// What the team was told, in words.
    pub summary: String,
    pub created_at: i64,
    /// The same thing as something to draw on the card.
    pub finding: Finding,
    /// The card it came from, to draw it on. `None` once the card is gone
    /// from the game.
    pub face: Option<CardFace>,
}

/// Which way The Box's signature is, for the compass on a *Dowsing* in play.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BearingReading {
    /// In degrees from true north.
    pub bearing_deg: f64,
    /// How far east of true north a compass points here.
    pub declination_deg: f64,
    pub text: String,
}

/// What a report says, for drawing it. The words are always in the report's
/// `summary`, so a payload an older version wrote falls back to those.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Finding {
    /// *Dowsing*'s first bearing, in degrees from true north.
    Bearing { bearing_deg: f64 },
    /// *Thermometer*: every reading so far, of `total`.
    Temperature { heats: Vec<Heat>, total: u16 },
    /// *Farsighted* and *Nearsighted*.
    WithinRadius {
        radius_m: f64,
        #[serde(default)]
        outcome: Option<CheckOutcome>,
    },
    /// *Take-Out*, from OpenStreetMap.
    NearestPlace { name: String },
    /// *Take-Out*, from Google Maps. The report doesn't keep the place, so it's
    /// only here when the card has just been played.
    GooglePlace {
        #[serde(default)]
        place: Option<GooglePlace>,
    },
    /// *Echo*.
    Sector {
        /// The sectors that held the signature, as they were drawn then.
        /// Empty when it was outside them all.
        sectors: Vec<Sector>,
        /// Every sector as it was drawn then.
        #[serde(default)]
        drawn: Vec<Sector>,
    },
    /// Proof another team sent (*Scrying*, *Radar*).
    SharedEvidence(SharedProof),
    /// Only words.
    #[serde(other)]
    Words,
}

/// A place as Google Maps has it, to show with its credit and never keep.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GooglePlace {
    pub name: String,
    /// Whoever else's data it came from, to credit beside Google Maps.
    pub providers: Vec<String>,
}

/// How a radius check came out, as its summary starts.
pub fn range_label(outcome: CheckOutcome) -> &'static str {
    match outcome {
        CheckOutcome::Pass => "Yes",
        CheckOutcome::Fail => "No",
        CheckOutcome::Unsure => "Too close to call",
    }
}

/// A named part of the game's map, drawn by the Gamemaster for *Echo*.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sector {
    pub id: i64,
    pub name: String,
    /// `[lon, lat]` corners; the last joins back to the first.
    pub outline: Vec<card_studio::gps::LonLat>,
    /// Goes up with each change, so an edit made from an older copy is
    /// refused.
    #[serde(default)]
    pub revision: i64,
    /// Stacking order: where sectors overlap, the higher one is on top.
    #[serde(default)]
    pub layer: i64,
}

/// The longest a sector's name may be.
pub const MAX_SECTOR_NAME: usize = 40;

/// Everything one viewer may see on the game map right now.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MapView {
    pub sectors: Vec<Sector>,
    pub indicators: Vec<MapIndicator>,
    /// Server unix timestamp when this snapshot was built.
    pub server_now: i64,
    /// True when the view contains live-moving indicators (The Box or an active
    /// *Decoy* / *Projection*) that benefit from periodic refreshes while open.
    pub live_tracking: bool,
}

/// One indicator drawn over the game map (The Box, a spoof, a Radar pin, or
/// card intel). Computed server-side per viewer so nothing restricted leaks.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MapIndicator {
    pub id: String,
    pub kind: IndicatorKind,
    pub label: String,
    #[serde(default)]
    pub detail: String,
    /// Unix timestamp when a temporary indicator disappears (`None` = persistent
    /// for the hold/game, or frozen while paused).
    #[serde(default)]
    pub expires_at: Option<i64>,
    /// Unix timestamp when the fix or reading was recorded.
    #[serde(default)]
    pub at_unix: Option<i64>,
    pub shape: IndicatorShape,
}

/// Semantic kind of a [`MapIndicator`], controlling colour and layering.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IndicatorKind {
    /// The Box's live position (Hunted + Gamemaster only).
    Box,
    /// Active *Projection* or *Decoy* signature (Hunted + Gamemaster only).
    Spoof,
    /// *Radar* or other shared team location pin.
    TeamPin,
    /// *Echo* sector highlight.
    Echo,
    /// *Farsighted* / *Nearsighted* — inside the radius.
    RadiusIn,
    /// *Farsighted* / *Nearsighted* — outside the radius.
    RadiusOut,
    /// *Farsighted* / *Nearsighted* — too close to call.
    RadiusUnsure,
    /// *Dowsing* bearing ray.
    Bearing,
    /// *Thermometer* reading dot.
    Heat(Heat),
    /// Required GPS destination for an active card (e.g. a map-pinned curse).
    TargetSpot,
}

/// Geometry of a [`MapIndicator`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum IndicatorShape {
    /// A single point, with optional GPS accuracy circle in metres.
    Point {
        at: card_studio::gps::Position,
        #[serde(default)]
        accuracy_m: f64,
    },
    /// A line/ray with a highlighted point (e.g. Box→Projection, Decoy track
    /// with live position, or Dowsing origin→ray).
    Path {
        points: Vec<card_studio::gps::LonLat>,
        marker: card_studio::gps::Position,
    },
    /// A polygon or circle outline with an optional centre dot.
    Area {
        outline: Vec<card_studio::gps::LonLat>,
        #[serde(default)]
        centre: Option<card_studio::gps::Position>,
    },
}
