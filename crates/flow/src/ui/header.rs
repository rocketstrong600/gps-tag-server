//! What's at the top of a page.
use leptos::prelude::*;

use crate::{
    api::auth::PlayerLogout,
    live::{use_live_events, ConnectionState},
    model::{Game, GameStatus, Player},
};

/// Says so while live updates are down. Put it above every page.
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

/// Nothing while a game is running.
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

/// The game's and the player's name, and the way out.
#[component]
pub fn PlayerHeader(
    game: Game,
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
