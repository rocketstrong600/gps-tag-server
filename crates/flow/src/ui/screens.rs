//! What a game puts on Flow's pages.
use std::sync::Arc;

use leptos::prelude::*;

use super::player::{PlainGame, Playing};
use crate::model::{Scoreboard, TeamPhotoStatus, TeamScore};

/// The game's part of Flow's pages. Each has a plain answer already, so a game
/// only writes the ones it has something for.
pub trait Screens: Send + Sync + 'static {
    fn words(&self) -> Words {
        Words::default()
    }

    /// A score, or a change to one, which is never negative.
    fn score(&self, points: i64) -> String {
        points.to_string()
    }

    /// A picture beside the player's own score.
    fn score_icon(&self) -> Option<AnyView> {
        None
    }

    /// The whole page of a game that's running or paused, for one of its
    /// players. [`GameHud`](super::GameHud) can be the top of it.
    fn playing(&self, play: Playing) -> AnyView {
        view! { <PlainGame play=play /> }.into_any()
    }

    /// The camera for a photo of each team before the start, which opens when
    /// `photo` says which one. Without it, teams aren't asked for one.
    fn team_camera(&self, _photo: RwSignal<Option<TeamPhotoStatus>>) -> Option<AnyView> {
        None
    }

    /// What spectators see between the scoreboard and the log of `game`, while
    /// it's running or paused. `code` is the one they came with.
    fn watching(&self, _game: i64, _code: &str) -> Option<AnyView> {
        None
    }

    /// What `team`'s line on the scoreboard has beside its name, cash and score.
    fn score_row(&self, _board: &Scoreboard, _team: &TeamScore) -> ScoreRow {
        ScoreRow::default()
    }

    /// The log's own filters for what the rules add to it: the category of
    /// entry each keeps, and its label.
    fn log_filters(&self) -> &'static [(&'static str, &'static str)] {
        &[]
    }
}

/// The words on Flow's pages that depend on the game.
#[derive(Clone, Copy, Debug)]
pub struct Words {
    /// The game's name.
    pub game: &'static str,
    /// What the scoreboard counts, as its heading.
    pub scores: &'static str,
    /// The same inside a sentence.
    pub score: &'static str,
}

impl Default for Words {
    fn default() -> Self {
        Self { game: "Wide game", scores: "Points", score: "points" }
    }
}

/// What a game adds to a team's line on the scoreboard.
#[derive(Default)]
pub struct ScoreRow {
    /// It stands out from the rest.
    pub bright: bool,
    /// After the team's name.
    pub first: Option<AnyView>,
    /// After everything else beside it.
    pub last: Option<AnyView>,
    /// Under it.
    pub note: Option<String>,
}

/// Say what the game puts on the pages below here. Call once, in the app.
pub fn provide_screens(screens: impl Screens) {
    provide_context::<Arc<dyn Screens>>(Arc::new(screens));
}

pub(crate) fn screens() -> Arc<dyn Screens> {
    expect_context()
}

pub(crate) fn words() -> Words {
    screens().words()
}
