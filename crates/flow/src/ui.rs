//! Pages and pieces of page that any game has. What only the game knows, it
//! gives them through [`Screens`].
mod live_game;
mod log;
mod scoreboard;
mod screens;
mod teams;

pub use live_game::{same_game_page, server_clock, LiveGame, LiveGames, ServerClock, Viewer};
pub use log::{effect_timer, EffectRules, GameLogUI};
pub use scoreboard::ScoreboardUI;
pub use screens::{provide_screens, ScoreRow, Screens};
pub use teams::{provide_team_bubbles, TeamBubble};
