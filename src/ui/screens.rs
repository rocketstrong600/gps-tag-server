//! What GPS Tag puts on Flow's pages.
use flow::ui::{ScoreRow, Screens};
use leptos::prelude::*;
use ui_kit::plural;

use crate::{
    duration::format_duration,
    models::{BoxScore, GameStatus, Scoreboard, TeamScore},
};

pub struct GpsTagScreens;

impl Screens for GpsTagScreens {
    /// A team scores a second for each one it holds The Box.
    fn score_name(&self) -> &'static str {
        "Total time"
    }

    fn score(&self, points: i64) -> String {
        format_duration(points)
    }

    fn score_row(&self, board: &Scoreboard, team: &TeamScore) -> ScoreRow {
        let BoxScore { is_hunted, hold_count, active_curse_count, bonus_secs } = BoxScore::of(team);
        let over = board.status == GameStatus::Completed;
        let hunted = is_hunted && !over;
        let dot = match board.status {
            GameStatus::Running => "status-dot-amber animate-pulse",
            _ => "status-dot-amber",
        };
        let bonus = match bonus_secs {
            0 => String::new(),
            1.. => format!(" · +{} bonus", format_duration(bonus_secs)),
            _ => format!(" · -{} penalty", format_duration(bonus_secs.abs())),
        };
        ScoreRow {
            bright: hunted,
            first: hunted.then(|| view! { <span class="badge-amber"><span class=dot></span>"Hunted"</span> }.into_any()),
            last: (active_curse_count > 0 && !over).then(|| {
                view! {
                    <span class="badge-rose" title="Curse details are anonymised until expiry">
                        {plural(active_curse_count as usize, "curse", "curses")}
                    </span>
                }
                .into_any()
            }),
            note: Some(plural(hold_count as usize, "hold", "holds") + &bonus),
        }
    }

    fn log_filters(&self) -> &'static [(&'static str, &'static str)] {
        &[("hold", "Box")]
    }
}
