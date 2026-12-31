//! Pages and pieces of page that any game has. What only the game knows, it
//! gives them through [`Screens`].
mod gm;
mod header;
mod live_game;
mod log;
mod player;
mod scoreboard;
mod screens;
mod spectator;
mod teams;

pub use gm::{
    AdminGamePage, AdminHeader, AdminHome, AdminLoginCard, AdminRoster, CreateGameFields, GmPage, GmScreens, GmWords, SetupLinks, SheetParts,
    SheetTeam, Tab, TeamPhotos,
};
pub use header::{ConnectionWarning, GameStatusBadge, PlayerHeader};
pub use live_game::{same_game_page, server_clock, LiveGame, LiveGames, ServerClock, Viewer};
pub use log::{effect_timer, EffectRules, GameLogUI};
pub use player::{AccountMenu, GameHud, HomePage, HudParts, LoginUI, Playing};
pub use scoreboard::ScoreboardUI;
pub use screens::{provide_screens, ScoreRow, Screens, Words};
pub use spectator::SpectatorPage;
pub use teams::{
    allocation_label, provide_team_photos, team_count_label, team_limit_label, TeamBubble, TeamMembers, TeamNameField, TeamPicture,
};
