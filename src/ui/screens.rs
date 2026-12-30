//! What GPS Tag puts on Flow's pages.
use std::sync::{Arc, LazyLock};

use flow::ui::{GmScreens, GmWords, Playing, ScoreRow, Screens, Tab, Words};
use leptos::prelude::*;
use proof::sheet::TeamCamera;
use ui_kit::plural;

use crate::{
    duration::{format_duration, parse_minutes},
    models::{BoxScore, GameStatus, Scoreboard, TeamPhotoStatus, TeamScore, TimedEffectKind},
    ui::{
        admin::{home_tabs, GpsTagGm, NewGame},
        player::CardTable,
        spectator::SpectatorBoxesCard,
    },
};

/// The kinds of timer the Gamemaster can start. Tag immunity isn't one: it
/// starts with a capture.
static TIMER_KINDS: LazyLock<[(&str, &str); 3]> = LazyLock::new(|| {
    let named = |kind: TimedEffectKind| (kind.as_str(), kind.label());
    [named(TimedEffectKind::Hostile), named(TimedEffectKind::Helpful), (TimedEffectKind::Other.as_str(), "Other")]
});

pub struct GpsTagScreens;

impl Screens for GpsTagScreens {
    /// A team scores a second for each one it holds The Box.
    fn words(&self) -> Words {
        Words { game: "GPS Tag", scores: "Total time", score: "time" }
    }

    fn phone_hint(&self) -> &'static str {
        "We’ll text it a code now, and alerts during the game."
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

    fn read_score(&self, text: &str) -> Option<i64> {
        parse_minutes(text)
    }

    fn gm_words(&self) -> GmWords {
        GmWords {
            starting: "Settings, packs and cards lock, every team gets its cards, and a random team gets The Box.",
            checked: "teams, players and The Box",
            belongings: "teams, players, cards, proof and log",
            reason: "e.g. Challenge reward",
            score_unit: "Minutes",
            score_example: "e.g. 5 or 1:30",
            score_wrong: "Enter minutes, like 5 or 1:30.",
            timer_kinds: &*TIMER_KINDS,
            timer_by: "Cast by",
            timer_name: "e.g. Fragile Box",
            timer_rule: "e.g. Walk only while carrying The Box.",
            timer_broken: "e.g. Lose a minute for running.",
            timer_hint: "Apply any penalty by hand, from Cash & time. Only the game's tag immunity blocks claims.",
            breaking: "It ends, and they take the penalty on the card.",
        }
    }

    fn gm_links(&self) -> &'static [(&'static str, &'static str)] {
        &[("/admin/packs", "Card Studio")]
    }

    fn new_game(&self) -> AnyView {
        view! { <NewGame /> }.into_any()
    }

    fn gm_home(&self) -> Vec<Tab<()>> {
        home_tabs()
    }

    fn gamemaster(&self, game: Signal<Option<i64>>) -> Arc<dyn GmScreens> {
        Arc::new(GpsTagGm::new(game))
    }
}
