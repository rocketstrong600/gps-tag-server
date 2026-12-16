pub mod boxes;
pub mod comms;
pub mod game;
pub mod teams;

use leptos::prelude::*;
use leptos_router::components::A;

use crate::{
    api::{
        auth::{AdminLogin, AdminLogout},
        games::{get_admin_home, CreateGame},
    },
    models::{AdminHomeState, GameSession},
    ui::{
        admin::{boxes::AdminBoxPanel, comms::AdminCommsPanel},
        events::use_live_events,
        LiveIndicator,
    },
};

#[component]
pub fn AdminHeader(logout: ServerAction<AdminLogout>) -> impl IntoView {
    view! {
        <header class="page-header">
            <div class="flex items-center gap-3">
                <h1 class="page-title">"Gamemaster"</h1>
                <span class="badge-emerald">
                    <span class="status-dot-emerald"></span>
                    "Authorised"
                </span>
            </div>
            <div class="flex items-center gap-2 shrink-0">
                <LiveIndicator />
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
        <div class="pt-12">
            <section class="card space-y-5">
                <div>
                    <h1 class="section-title">"Gamemaster Sign In"</h1>
                    <p class="section-subtitle">
                        "Enter the server admin password to manage games."
                    </p>
                </div>

                <ActionForm action=login attr:class="space-y-4">
                    <label class="field-label">
                        "Admin Password"
                        <input
                            type="password"
                            name="password"
                            required
                            placeholder="••••••••"
                            class="input"
                        />
                    </label>

                    <Show when=wrong_password>
                        <div class="alert-error">"Incorrect password"</div>
                    </Show>

                    <button type="submit" disabled=login_pending class="btn-primary">
                        {move || if login_pending.get() { "Signing in..." } else { "Sign In" }}
                    </button>
                </ActionForm>
            </section>
        </div>
    }
}

#[component]
pub fn GameListUI(games: Vec<GameSession>) -> impl IntoView {
    view! {
        <section class="card space-y-4">
            <div class="flex items-center justify-between">
                <div>
                    <h2 class="section-title">"Games"</h2>
                    <p class="section-subtitle">"Select a game to manage"</p>
                </div>
            </div>

            {if games.is_empty() {
                view! {
                    <p class="empty-state">
                        "No games yet — create one above."
                    </p>
                }
                    .into_any()
            } else {
                view! {
                    <div class="scroll-list">
                        {games
                            .into_iter()
                            .map(|game| {
                                let id = game.id;
                                let is_active = game.is_active;

                                view! {
                                    <A
                                        href=format!("/admin/game/{id}")
                                        attr:class=if is_active {
                                            "list-item-active"
                                        } else {
                                            "list-item-interactive"
                                        }
                                    >
                                        <div class="min-w-0">
                                            <div class="flex items-center gap-2">
                                                <span class="truncate font-medium text-slate-100">
                                                    {game.game_name}
                                                </span>
                                                {is_active
                                                    .then(|| {
                                                        view! { <span class="badge-emerald">"Active"</span> }
                                                    })}
                                                <span class="badge-muted">
                                                    {format!("{:?}", game.status)}
                                                </span>
                                            </div>
                                            <p class="mt-0.5 meta-text">
                                                {format!(
                                                    "#{} · {:?} · max {} teams",
                                                    id,
                                                    game.team_alloc_rule,
                                                    game.max_teams_rule.map_or("∞".into(), |n| n.to_string()),
                                                )}
                                            </p>
                                        </div>
                                    </A>
                                }
                            })
                            .collect_view()}
                    </div>
                }
                    .into_any()
            }}
        </section>
    }
}

#[component]
pub fn AdminHome() -> impl IntoView {
    let login = ServerAction::<AdminLogin>::new();
    let logout = ServerAction::<AdminLogout>::new();
    let create_game = ServerAction::<CreateGame>::new();
    let pending = create_game.pending();
    let live = use_live_events();

    Effect::new(move |_| {
        if login.version().get() + logout.version().get() > 0 {
            live.reconnect();
        }
    });

    let state = Resource::new(
        move || {
            (
                login.version().get(),
                logout.version().get(),
                create_game.version().get(),
                live.game_tick.get(),
            )
        },
        |_| get_admin_home(),
    );

    view! {
        <div class="page-narrow">
            <Suspense fallback=|| {
                view! { <p class="loading-text">"Loading..."</p> }
            }>
                {move || {
                    state
                        .get()
                        .map(|res| match res {
                            Ok(AdminHomeState::Unauthorized) => {
                                view! { <AdminLoginCard login=login /> }.into_any()
                            }
                            Ok(AdminHomeState::Authorized { games }) => {
                                view! {
                                    <div class="space-y-6">
                                        <AdminHeader logout=logout />

                                        <section class="card space-y-5">
                                            <div>
                                                <h2 class="section-title">"Create New Game"</h2>
                                                <p class="section-subtitle">
                                                    "Configure lobby rules before activating."
                                                </p>
                                            </div>

                                            <ActionForm action=create_game attr:class="space-y-4">
                                                <label class="field-label">
                                                    "Game Name"
                                                    <input
                                                        type="text"
                                                        name="game_name"
                                                        required
                                                        placeholder="Funsy Game"
                                                        class="input"
                                                    />
                                                </label>

                                                <div class="grid grid-cols-1 gap-4 sm:grid-cols-3">
                                                    <label class="field-label sm:col-span-2">
                                                        "Team Allocation"
                                                        <select name="team_alloc_rule" class="input">
                                                            <option value="user" selected>
                                                                "Players pick teams"
                                                            </option>
                                                            <option value="admin">"Gamemaster assigns"</option>
                                                            <option value="auto">"Auto-assign randomly"</option>
                                                        </select>
                                                    </label>

                                                    <label class="field-label">
                                                        "Max Teams"
                                                        <input
                                                            type="number"
                                                            name="max_teams_rule"
                                                            min="1"
                                                            value="2"
                                                            class="input font-mono"
                                                        />
                                                    </label>
                                                </div>

                                                <div class="grid grid-cols-1 gap-4 sm:grid-cols-2">
                                                    <label class="field-label">
                                                        "Points / Minute Held"
                                                        <input
                                                            type="number"
                                                            name="points_per_minute"
                                                            min="0"
                                                            value="60"
                                                            class="input font-mono"
                                                        />
                                                    </label>

                                                    <label class="field-label">
                                                        "Starting Cash ($)"
                                                        <input
                                                            type="number"
                                                            name="starting_cash"
                                                            min="0"
                                                            value="0"
                                                            class="input font-mono"
                                                        />
                                                    </label>
                                                </div>

                                                <div class="grid grid-cols-1 gap-4 sm:grid-cols-2">
                                                    <label class="field-label">
                                                        "Post-Tag Immunity (sec, optional)"
                                                        <input
                                                            type="number"
                                                            name="tag_immunity_secs"
                                                            min="0"
                                                            placeholder="0 (disabled)"
                                                            class="input font-mono"
                                                        />
                                                    </label>

                                                    <label class="field-label">
                                                        "Photo-Tag Freeze (sec, optional)"
                                                        <input
                                                            type="number"
                                                            name="photo_tag_freeze_secs"
                                                            min="1"
                                                            placeholder="Off (leave blank)"
                                                            class="input font-mono"
                                                        />
                                                    </label>
                                                </div>

                                                <button type="submit" disabled=pending class="btn-primary">
                                                    {move || {
                                                        if pending.get() { "Creating..." } else { "Create Game" }
                                                    }}
                                                </button>

                                                {move || match create_game.value().get() {
                                                    None => ().into_any(),
                                                    Some(Ok(game)) => {
                                                        view! {
                                                            <div class="alert-success">
                                                                {format!("Created '{}' (ID {})", game.game_name, game.id)}
                                                            </div>
                                                        }
                                                            .into_any()
                                                    }
                                                    Some(Err(e)) => {
                                                        view! {
                                                            <div class="alert-error">{format!("Failed: {e}")}</div>
                                                        }
                                                            .into_any()
                                                    }
                                                }}
                                            </ActionForm>
                                        </section>

                                        <GameListUI games=games />
                                        <AdminBoxPanel />
                                        <AdminCommsPanel />
                                    </div>
                                }
                                    .into_any()
                            }
                            Err(e) => {
                                view! { <div class="alert-error">{format!("Error: {e}")}</div> }
                                    .into_any()
                            }
                        })
                }}
            </Suspense>
        </div>
    }
}
