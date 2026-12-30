//! The Gamemaster's pages: the games there are, and everything about one of them.
use std::sync::Arc;

use leptos::prelude::*;
use leptos_router::components::A;
use serde_json::{Map, Value};
use ui_kit::{alert, failure};

use super::{screens::screens, LiveGame};
use crate::{
    api::auth::{AdminLogin, AdminLogout},
    model::{Game, GameStatus, TeamScore},
};

mod forms;
mod game;
mod home;
mod team_sheet;
mod teams;

pub use game::AdminGamePage;
pub use home::{AdminHome, CreateGameFields};
pub use teams::{AdminRoster, TeamPhotos};

/// The game's part of the Gamemaster's page for one game. It's made once when
/// the page opens, so what it reads and does lasts as long as the page. Each
/// part has a plain answer already, so a game only writes the ones it has
/// something for.
pub trait GmScreens: Send + Sync + 'static {
    /// Tabs for a game that has started, between the scores and the log.
    fn play_tabs(&self) -> Vec<Tab<GmPage>> {
        Vec::new()
    }

    /// Tabs after the setup one.
    fn more_tabs(&self) -> Vec<Tab<GmPage>> {
        Vec::new()
    }

    /// What went wrong with anything done from [`codes`](Self::codes).
    fn failures(&self) -> Option<AnyView> {
        None
    }

    /// A few words about `game` at the end of the line under its name.
    fn note(&self, _game: &Game) -> Option<String> {
        None
    }

    /// Its own codes, in rows of three: a label, the code and its buttons.
    /// They're only readable while `shown`. `private` is what
    /// `Rules::private` answered.
    fn codes(&self, _game: i64, _private: &Map<String, Value>, _shown: Signal<bool>) -> Option<AnyView> {
        None
    }

    /// What needs the Gamemaster during play, above the scores. `waiting` is
    /// how many there are, which the tab shows.
    fn above_scores(&self, _game: LiveGame, _waiting: RwSignal<usize>) -> Option<AnyView> {
        None
    }

    /// Its sections of the setup tab, by id, for the links at the top.
    fn setup_links(&self) -> SetupLinks {
        SetupLinks::default()
    }

    /// Its setup sections above the teams.
    fn before_teams(&self, _page: GmPage) -> Option<AnyView> {
        None
    }

    /// And those under them.
    fn after_teams(&self, _page: GmPage) -> Option<AnyView> {
        None
    }

    /// What it adds to a team's sheet, asked again whenever one opens.
    fn sheet(&self, _team: SheetTeam) -> SheetParts {
        SheetParts::default()
    }
}

/// Nothing beside Flow's own.
pub(super) struct Plain;

impl GmScreens for Plain {}

/// A tab on one of the Gamemaster's pages. `P` is what its panel is given.
#[derive(Clone)]
pub struct Tab<P: 'static> {
    /// Its name in the address, as `?tab=key`.
    pub key: &'static str,
    pub label: &'static str,
    /// It's only there while this is true.
    pub shown: Option<Signal<bool>>,
    /// Made with the page, not when the tab opens.
    pub panel: Arc<dyn Fn(P) -> AnyView + Send + Sync>,
}

impl<P> Tab<P> {
    pub fn new(key: &'static str, label: &'static str, panel: impl Fn(P) -> AnyView + Send + Sync + 'static) -> Self {
        Self { key, label, shown: None, panel: Arc::new(panel) }
    }

    pub fn only_if(self, shown: Signal<bool>) -> Self {
        Self { shown: Some(shown), ..self }
    }
}

/// The game a panel is about.
#[derive(Clone, Copy)]
pub struct GmPage {
    pub id: i64,
    /// It hasn't started, so its rules can still change.
    pub setup: bool,
    /// Its scores and log, once it has started.
    pub live: Option<LiveGame>,
    pub game: Signal<Game>,
    /// What `Rules::private` answered.
    pub private: Signal<Map<String, Value>>,
    /// The panel's tab is the open one.
    pub open: Signal<bool>,
}

/// Ids and labels of a game's own setup sections.
#[derive(Clone, Copy, Default)]
pub struct SetupLinks {
    pub before_teams: &'static [(&'static str, &'static str)],
    pub after_teams: &'static [(&'static str, &'static str)],
}

/// The team a sheet is open for.
#[derive(Clone, Copy)]
pub struct SheetTeam {
    pub game: LiveGame,
    pub id: i64,
    pub status: Memo<Option<GameStatus>>,
    /// Its line on the scoreboard, once that's here.
    pub score: Signal<Option<TeamScore>>,
    pub close: Callback<()>,
}

impl SheetTeam {
    /// The game has started and isn't over.
    pub fn in_play(&self) -> bool {
        matches!(self.status.get(), Some(GameStatus::Running | GameStatus::Paused))
    }
}

/// What a game adds to a team's sheet.
#[derive(Default)]
pub struct SheetParts {
    /// Beside the team's name.
    pub marks: Option<AnyView>,
    /// After its score and cash.
    pub note: Option<Signal<Option<String>>>,
    /// Buttons above the forms.
    pub actions: Option<AnyView>,
    /// What went wrong with one of them.
    pub failure: Option<AnyView>,
    /// Forms before Flow's own, each with the label of its tab.
    pub forms: Vec<(&'static str, ViewFn)>,
}

/// The words on the Gamemaster's pages that depend on the game.
#[derive(Clone, Copy, Debug)]
pub struct GmWords {
    /// What the start of the game does.
    pub starting: &'static str,
    /// What's looked at before the start, after "Checking".
    pub checked: &'static str,
    /// What goes when a game is deleted, after "Its".
    pub belongings: &'static str,
    /// Why cash or score changed, as an example.
    pub reason: &'static str,
    /// Typing in a score. `Screens::read_score` reads it.
    pub score_unit: &'static str,
    pub score_example: &'static str,
    pub score_wrong: &'static str,
    /// The kinds of timer the Gamemaster can start, each with its label. The
    /// first is picked to begin with.
    pub timer_kinds: &'static [(&'static str, &'static str)],
    /// Who a timer came from.
    pub timer_by: &'static str,
    /// Examples of a timer's name, what the team must do, and what happens if
    /// they don't.
    pub timer_name: &'static str,
    pub timer_rule: &'static str,
    pub timer_broken: &'static str,
    /// What the timer won't do by itself.
    pub timer_hint: &'static str,
    /// What saying that a team broke a timer's rule does.
    pub breaking: &'static str,
}

impl Default for GmWords {
    fn default() -> Self {
        Self {
            starting: "Teams and settings lock, and the clocks start.",
            checked: "teams and players",
            belongings: "teams, players and log",
            reason: "e.g. Best photo",
            score_unit: "Points",
            score_example: "e.g. 5",
            score_wrong: "Enter a whole number.",
            timer_kinds: &[("other", "Timer")],
            timer_by: "From",
            timer_name: "e.g. Head start",
            timer_rule: "e.g. Stay where you are.",
            timer_broken: "e.g. Lose a point.",
            timer_hint: "Apply any penalty by hand. The timer only counts down.",
            breaking: "It ends, and they take its penalty.",
        }
    }
}

pub(super) fn gm_words() -> GmWords {
    screens().gm_words()
}

/// The head of a Gamemaster's page. With children, they take the place of the
/// game's links.
#[component]
pub fn AdminHeader(
    logout: ServerAction<AdminLogout>,
    #[prop(default = "Gamemaster")] title: &'static str,
    #[prop(optional)] children: Option<Children>,
) -> impl IntoView {
    view! {
        <header class="page-header">
            <h1 class="page-title">{title}</h1>
            <div class="flex items-center gap-2 shrink-0">
                {match children {
                    Some(children) => children(),
                    None => {
                        let links = screens().gm_links().iter();
                        links.map(|(href, label)| view! { <A href=*href attr:class="btn-ghost">{*label}</A> }).collect_view().into_any()
                    }
                }}
                <ActionForm action=logout>
                    <button type="submit" class="btn-danger-ghost">
                        "Log out"
                    </button>
                </ActionForm>
            </div>
        </header>
    }
}

#[component]
pub fn AdminLoginCard(login: ServerAction<AdminLogin>) -> impl IntoView {
    let login_pending = login.pending();
    let wrong_password = move || matches!(login.value().get(), Some(Ok(false)));

    view! {
        <div class="mx-auto max-w-md pt-12">
            <section class="card space-y-5">
                <div>
                    <h1 class="section-title">"Gamemaster sign in"</h1>
                    <p class="section-subtitle">
                        "Enter the server admin password to manage games."
                    </p>
                </div>

                <ActionForm action=login attr:class="space-y-4">
                    <label class="field-label">
                        "Admin password"
                        <input
                            type="password"
                            name="password"
                            autocomplete="current-password"
                            required
                            placeholder="••••••••"
                            class="input"
                        />
                    </label>

                    {move || wrong_password().then(|| alert("Incorrect password"))}
                    {failure(login.value())}

                    <button type="submit" disabled=login_pending class="btn-primary">
                        {move || if login_pending.get() { "Signing in…" } else { "Sign in" }}
                    </button>
                </ActionForm>
            </section>
        </div>
    }
}
