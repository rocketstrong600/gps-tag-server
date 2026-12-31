//! One pair of authorized reads per game view. Status, rankings and the feed
//! share their snapshots and a single clock, including after a tab wakes up.
use leptos::{prelude::*, reactive::owner::Owner};

use crate::{
    api::{log::get_game_log, scores::get_scoreboard},
    live::{use_live_events, FlowFeed},
    model::{Game, GameLog, Scoreboard, ViewerMode},
};

/// Whether a page for `a` can stay up for `b`. What the rules add to a game is
/// on the scoreboard too, so only another game or phase needs a new page.
pub fn same_game_page(a: &Game, b: &Game) -> bool {
    a.id == b.id && a.game_name == b.game_name && a.is_active == b.is_active && a.status == b.status
}

/// Whose page it is.
#[derive(Clone, PartialEq)]
pub enum Viewer {
    Admin,
    Player,
    /// With the game's spectator code.
    Spectator(String),
}

/// A game's scoreboard and log, kept up to date, and the clock they run by.
#[derive(Clone, Copy)]
pub struct LiveGame {
    pub id: i64,
    pub admin: bool,
    pub scores: Resource<Result<Scoreboard, ServerFnError>>,
    pub log: Resource<Result<GameLog, ServerFnError>>,
    pub now: RwSignal<i64>,
}

impl LiveGame {
    pub fn new(id: i64, viewer: Viewer) -> Self {
        let live = use_live_events();
        let (mode, code) = match viewer {
            Viewer::Admin => (ViewerMode::Admin, None),
            Viewer::Player => (ViewerMode::Player, None),
            Viewer::Spectator(code) => (ViewerMode::Spectator, Some(code)),
        };
        let admin = mode == ViewerMode::Admin;
        // Player and spectator pages get a fresh view on a phase transition.
        // The GM keeps the same editors mounted through pause, resume and end.
        let source = move || {
            (
                live.version(FlowFeed::Play(id)),
                admin.then(|| live.version(FlowFeed::Phase(id))),
            )
        };
        let score_code = code.clone();
        let scores = Resource::new(source, move |_| {
            get_scoreboard(id, mode, score_code.clone())
        });
        let log = Resource::new(source, move |_| {
            get_game_log(id, mode, code.clone(), Some(80))
        });
        let now = server_clock();
        Effect::new(move |_| {
            let sample = scores.with(|r| r.as_ref()?.as_ref().ok().map(|s| s.server_now));
            let log_sample = log.with(|r| r.as_ref()?.as_ref().ok().map(|s| s.server_now));
            if let Some(server_now) = sample.max(log_sample) {
                now.sync(server_now);
            }
        });
        Self {
            id,
            admin,
            scores,
            log,
            now: now.seconds,
        }
    }
}

/// A page's `LiveGame`, made once per game the page shows.
///
/// On the server, Leptos renders a `Suspense`'s children more than once: it
/// walks them to find nested reads, then renders them for real. A view that
/// called `LiveGame::new` inside one would fetch twice. The browser would then
/// hydrate the second render's HTML with the first fetch's data, which panics
/// whenever the two differ, for example when a timer runs out between them.
/// So the page makes this outside its `Transition`, and every render of the
/// game gets the same reads from it.
#[derive(Clone, Copy)]
pub struct LiveGames {
    page: StoredValue<Owner>,
    current: StoredValue<Option<Shown>>,
    /// The game shown before, kept until the next change so that the view
    /// being replaced never reads disposed reads.
    previous: StoredValue<Option<Owner>>,
}

/// The game a page shows, to whom, and the owner of its reads.
struct Shown {
    game: (i64, Viewer),
    owner: Owner,
    live: LiveGame,
}

impl LiveGames {
    /// Call in the page component's body, outside any `Suspense`.
    pub fn for_page() -> Self {
        Self {
            page: StoredValue::new(Owner::current().expect("a page has a reactive owner")),
            current: StoredValue::new(None),
            previous: StoredValue::new(None),
        }
    }

    /// The reads for game `id`, made the first time the page shows that game
    /// to this viewer.
    pub fn get(self, id: i64, viewer: Viewer) -> LiveGame {
        let game = (id, viewer);
        let kept = self.current.with_value(|current| {
            current
                .as_ref()
                .and_then(|shown| (shown.game == game).then_some(shown.live))
        });
        if let Some(live) = kept {
            return live;
        }
        let owner = self.page.with_value(Owner::child);
        let live = owner.with(|| LiveGame::new(id, game.1.clone()));
        let shown = Shown { game, owner, live };
        let replaced = self
            .current
            .try_update_value(|current| current.replace(shown))
            .flatten();
        // Dropping an owner disposes its reads and clock.
        self.previous.set_value(replaced.map(|shown| shown.owner));
        live
    }
}

/// The server's time, once a second.
#[derive(Clone, Copy)]
pub struct ServerClock {
    pub seconds: RwSignal<i64>,
    #[cfg(feature = "hydrate")]
    offset: StoredValue<i64>,
}

impl ServerClock {
    pub fn sync(self, server_now: i64) {
        #[cfg(feature = "hydrate")]
        self.offset.set_value(server_now - local_seconds());
        self.seconds.set(server_now);
    }
}

#[cfg(feature = "hydrate")]
fn local_seconds() -> i64 {
    (js_sys::Date::now() / 1000.0) as i64
}

pub fn server_clock() -> ServerClock {
    let seconds = RwSignal::new(0i64);
    #[cfg(feature = "hydrate")]
    let offset = StoredValue::new(0i64);
    #[cfg(feature = "hydrate")]
    if let Ok(timer) = set_interval_with_handle(
        move || {
            seconds.set(local_seconds() + offset.get_value());
        },
        std::time::Duration::from_secs(1),
    ) {
        on_cleanup(move || timer.clear());
    }
    ServerClock {
        seconds,
        #[cfg(feature = "hydrate")]
        offset,
    }
}
