//! What a game puts on Flow's pages.
use std::sync::Arc;

use leptos::prelude::*;

use crate::model::{Scoreboard, TeamScore};

/// The game's part of Flow's pages. Each has a plain answer already, so a game
/// only writes the ones it has something for.
pub trait Screens: Send + Sync + 'static {
    /// What the scoreboard counts.
    fn score_name(&self) -> &'static str {
        "Points"
    }

    /// A score, or a change to one, which is never negative.
    fn score(&self, points: i64) -> String {
        points.to_string()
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
