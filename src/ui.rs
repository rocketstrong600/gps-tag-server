pub mod admin;
pub mod buttons;
pub mod camera;
mod compass;
pub mod card_motion;
pub mod card_view;
pub mod claim;
pub mod dev_bar;
pub mod drawer;
pub mod events;
pub mod game_log;
pub mod hand;
pub mod intel;
pub mod live_game;
pub mod map;
mod photo;
pub mod play;
pub mod player;
pub mod scoreboard;
pub mod spectator;
pub mod teams;

pub use card_studio::errors::{alert, error_note, error_text, failure};
use leptos::prelude::*;

use crate::{
    api::auth::PlayerLogout,
    models::{GameSession, GameStatus, Player},
    ui::events::{use_live_events, ConnectionState},
};

/// `false` on the server and while the page hydrates, then `true`. Anything
/// that depends on data the server may have rendered differently (an
/// attribute such as `hidden`) should wait for it: hydration keeps the
/// server's attributes, so a value the browser computes differently from the
/// start would never be applied.
pub fn hydrated() -> Signal<bool> {
    let mounted = RwSignal::new(false);
    Effect::new(move |_| mounted.set(true));
    mounted.into()
}

/// Renders `children` only in the browser, once the page has hydrated, and
/// `fallback` until then. For views that read a `LocalResource`: one never
/// resolves on the server, so reading it there would make the nearest
/// `Suspense` fall back over the whole page.
///
/// Also for a view that makes its own `Resource` inside a `Suspense`, when it's
/// hidden until the page hydrates anyway. The server renders those children
/// more than once and drops the first copy, whose reads can then fail with
/// "missing from context". The browser starts from that first copy, so it
/// panics as it hydrates and the page stops responding. A view that must
/// render on the server makes its reads outside instead, as `LiveGames` does.
#[component]
pub fn ClientOnly(#[prop(optional, into)] fallback: ViewFn, children: ChildrenFn) -> impl IntoView {
    let mounted = hydrated();
    move || match mounted.get() {
        true => children().into_any(),
        false => fallback.run(),
    }
}

#[component]
pub fn ConnectionWarning() -> impl IntoView {
    let live = use_live_events();

    view! {
        <div role="status" class="sticky top-0 z-50 bg-slate-950">
            <Show when=move || live.connection.get() == ConnectionState::Disconnected>
                <p class="alert-warning text-center">"Live updates disconnected. Reconnecting…"</p>
            </Show>
        </div>
    }
}

#[component]
pub fn GameStatusBadge(status: GameStatus) -> impl IntoView {
    match status {
        GameStatus::Setup => view! {
            <span class="badge-muted">
                <span class="status-dot-muted"></span>
                "Setup"
            </span>
        }
        .into_any(),
        GameStatus::Running => ().into_any(),
        GameStatus::Paused => view! {
            <span class="badge-amber">
                <span class="status-dot-amber"></span>
                "Paused"
            </span>
        }
        .into_any(),
        GameStatus::Completed => view! {
            <span class="badge-muted">
                <span class="status-dot-muted"></span>
                "Completed"
            </span>
        }
        .into_any(),
    }
}

#[component]
pub fn PlayerHeader(
    game: GameSession,
    player: Player,
    logout: ServerAction<PlayerLogout>,
) -> impl IntoView {
    view! {
        <header class="page-header">
            <div class="min-w-0">
                <div class="flex items-center gap-2">
                    <h1 class="truncate section-title">{game.game_name}</h1>
                    <GameStatusBadge status=game.status />
                </div>
                <p class="mt-0.5 truncate meta-text">{player.player_name}</p>
            </div>
            <ActionForm action=logout attr:class="shrink-0">
                <button type="submit" disabled=logout.pending() class="btn-danger-ghost">
                    "Log out"
                </button>
            </ActionForm>
        </header>
    }
}
