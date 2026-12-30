//! What GPS Tag puts on Flow's pages.
use flow::ui::{Playing, ScoreRow, Screens, Words};
use leptos::prelude::*;
use proof::sheet::TeamCamera;
use ui_kit::plural;

use crate::{
    duration::format_duration,
    models::{BoxScore, GameStatus, Scoreboard, TeamPhotoStatus, TeamScore},
    ui::{player::CardTable, spectator::SpectatorBoxesCard},
};

pub struct GpsTagScreens;

impl Screens for GpsTagScreens {
    /// A team scores a second for each one it holds The Box.
    fn words(&self) -> Words {
        Words { game: "GPS Tag", scores: "Total time", score: "time" }
    }

    fn score_icon(&self) -> Option<AnyView> {
        let clock = view! {
            <svg aria-hidden="true" width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
                <circle cx="12" cy="12" r="9" /><path d="M12 6v6l4 2" />
            </svg>
        };
        Some(clock.into_any())
    }

    fn playing(&self, play: Playing) -> AnyView {
        view! { <CardTable play=play /> }.into_any()
    }

    fn team_camera(&self, photo: RwSignal<Option<TeamPhotoStatus>>) -> Option<AnyView> {
        Some(view! { <TeamCamera request=photo /> }.into_any())
    }

    fn watching(&self, game: i64, code: &str) -> Option<AnyView> {
        Some(view! { <SpectatorBoxesCard game_id=game code=code.to_string() /> }.into_any())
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
