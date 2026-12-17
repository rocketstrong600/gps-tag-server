pub mod admin;
pub mod card_view;
pub mod claim;
pub mod dev_bar;
pub mod events;
pub mod game_log;
pub mod player;
pub mod scoreboard;
pub mod spectator;
pub mod swipe_tabs;

use leptos::prelude::*;

use crate::{
    api::auth::PlayerLogout,
    models::{GameSession, GameStatus, Player},
    ui::events::use_live_events,
};

#[component]
pub fn LiveIndicator() -> impl IntoView {
    let live = use_live_events();

    view! {
        {move || {
            if live.connected.get() {
                view! {
                    <span class="badge-emerald" title="Connected to live updates">
                        <span class="status-dot-emerald animate-pulse"></span>
                        "Live"
                    </span>
                }
                    .into_any()
            } else {
                view! {
                    <span class="badge-muted" title="Connecting to live updates">
                        <span class="status-dot-muted"></span>
                        "Syncing"
                    </span>
                }
                    .into_any()
            }
        }}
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
        GameStatus::Running => view! {
            <span class="badge-emerald">
                <span class="status-dot-emerald animate-pulse"></span>
                "Live"
            </span>
        }
        .into_any(),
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
                    // Hide the static "Live" game-status badge while Running so the header
                    // shows only one real SSE-driven LiveIndicator (Setup/Paused/Completed still show).
                    {(game.status != GameStatus::Running).then(|| view! {
                        <GameStatusBadge status=game.status />
                    })}
                </div>
                <p class="mt-0.5 truncate meta-text">{player.player_name}</p>
            </div>
            <div class="flex items-center gap-2 shrink-0">
                <LiveIndicator />
                <ActionForm action=logout>
                    <button type="submit" disabled=logout.pending() class="btn-danger-ghost">
                        "Log out"
                    </button>
                </ActionForm>
            </div>
        </header>
    }
}
