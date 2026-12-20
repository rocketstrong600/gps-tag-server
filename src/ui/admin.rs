pub mod boxes;
pub mod comms;
pub mod controls;
pub mod dev;
pub mod game;
pub mod game_packs;
pub mod game_settings;
pub mod hands;
pub mod packs;
pub mod review;
pub mod team_sheet;
pub mod teams;

use leptos::prelude::*;
use leptos_router::{components::A, hooks::{use_navigate, use_query_map}, NavigateOptions};

use crate::{
    api::{
        auth::{AdminLogin, AdminLogout},
        dev::get_dev_mode,
        games::{get_admin_home, CreateGame},
    },
    models::{AdminHomeState, GameSession, TeamAllocRule},
    ui::{
        admin::{boxes::AdminBoxPanel, comms::AdminCommsPanel, dev::AdminDevDiagnosticsPanel},
        events::{use_live_events, Feed},
        teams::{allocation_label, team_limit_label},
        hydrated, GameStatusBadge,
    },
};

#[component]
pub fn AdminHeader(
    logout: ServerAction<AdminLogout>,
    #[prop(default = false)] in_studio: bool,
) -> impl IntoView {
    view! {
        <header class="page-header">
            <h1 class="page-title">{if in_studio { "Card Studio" } else { "Gamemaster" }}</h1>
            <div class="flex items-center gap-2 shrink-0">
                {if in_studio {
                    // Let the browser run the workspace's unsaved changes guard.
                    view! { <a href="/admin" rel="external" class="btn-ghost">"← Back to games"</a> }.into_any()
                } else {
                    view! { <A href="/admin/packs" attr:class="btn-ghost">"Card Studio"</A> }.into_any()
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
                    <h1 class="section-title">"Gamemaster Sign In"</h1>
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
                                            "panel-row-active"
                                        } else {
                                            "panel-row-interactive"
                                        }
                                    >
                                        <div class="min-w-0">
                                            <div class="flex flex-wrap items-center gap-2">
                                                <span class="truncate font-medium text-slate-100">
                                                    {game.game_name}
                                                </span>
                                                {is_active
                                                    .then(|| {
                                                        view! { <span class="badge-emerald">"Active"</span> }
                                                    })}
                                                <GameStatusBadge status=game.status />
                                            </div>
                                            <p class="mt-0.5 meta-text">
                                                {format!(
                                                    "#{} · {} · {}",
                                                    id,
                                                    allocation_label(game.team_alloc_rule),
                                                    team_limit_label(game.max_teams_rule),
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

/// The Gamemaster home page's sections: key and label.
const HOME_TABS: [(&str, &str); 4] =
    [("games", "Games"), ("boxes", "Boxes"), ("messages", "Messages"), ("dev", "Dev")];

#[component]
pub fn AdminHome() -> impl IntoView {
    let login = ServerAction::<AdminLogin>::new();
    let logout = ServerAction::<AdminLogout>::new();
    let create_game = ServerAction::<CreateGame>::new();
    let pending = create_game.pending();
    let live = use_live_events();

    live.watch_auth(login.value(), |success| *success);
    live.watch_auth(logout.value(), |_| true);

    Effect::new(move |_| {
        if let Some(Ok(game)) = create_game.value().get() {
            live.written(crate::models::ServerEvent::GameCreated { game_id: game.id });
        }
    });
    let state = Resource::new(
        move || {
            (
                login.version().get(),
                logout.version().get(),
                live.version(Feed::GameList),
            )
        },
        |_| get_admin_home(),
    );

    // Game list updates should leave the creation and communications forms in place.
    let authorized =
        move || state.with(|result| matches!(result, Some(Ok(AdminHomeState::Authorized { .. }))));

    // One section at a time, kept in the address (`?tab=boxes`).
    let dev_mode = Resource::new(|| (), |_| get_dev_mode());
    let dev = Signal::derive(move || matches!(dev_mode.get(), Some(Ok(true))));
    let query = use_query_map();
    let tab = Memo::new(move |_| {
        query
            .with(|q| q.get("tab"))
            .filter(|key| HOME_TABS.iter().any(|(k, _)| k == key) && (key != "dev" || dev.get()))
            .unwrap_or_else(|| "games".to_string())
    });
    let navigate = use_navigate();
    let select = move |key: &str| {
        navigate(
            &format!("/admin?tab={key}"),
            NavigateOptions { replace: true, scroll: false, ..Default::default() },
        )
    };
    // Wait for hydration before choosing (see `hydrated`).
    let ready = hydrated();
    let open = move |key: &str| ready.get() && tab.with(|t| t == key);
    let hidden = move |key: &'static str| move || !open(key);

    view! {
        <div class="page-dashboard">
            <Transition fallback=|| {
                view! { <p class="loading-text">"Loading..."</p> }
            }>
                <Show when=authorized fallback=move || {
                    state.get().map(|result| match result {
                        Ok(AdminHomeState::Unauthorized) => view! { <AdminLoginCard login=login /> }.into_any(),
                        Err(e) => view! { <div class="alert-error" role="alert">{e.to_string()}</div> }.into_any(),
                        _ => ().into_any(),
                    })
                }>
                    <div class="space-y-6">
                        <AdminHeader logout=logout />
                        <div class="gm-bar">
                            <div role="tablist" aria-label="Gamemaster sections" class="tab-bar">
                                {HOME_TABS
                                    .into_iter()
                                    .map(|(key, label)| {
                                        let select = select.clone();
                                        view! {
                                            <button
                                                type="button"
                                                role="tab"
                                                aria-selected=move || open(key).to_string()
                                                class=move || if open(key) { "tab-active" } else { "tab" }
                                                hidden=move || key == "dev" && !(ready.get() && dev.get())
                                                on:click=move |_| select(key)
                                            >
                                                {label}
                                            </button>
                                        }
                                    })
                                    .collect_view()}
                            </div>
                        </div>

                        <div class="space-y-6" hidden=hidden("games")>
                            {move || state.get().and_then(|result| match result {
                                Ok(AdminHomeState::Authorized { games }) => Some(view! { <GameListUI games=games /> }),
                                _ => None,
                            })}
                            <section class="card space-y-5">
                                <div>
                                    <h2 class="section-title">"Create New Game"</h2>
                                    <p class="section-subtitle">
                                        "Configure lobby rules before activating."
                                    </p>
                                </div>

                                <ActionForm action=create_game attr:class="space-y-4">
                                    <label class="field-label">
                                        "Game name"
                                        <input
                                            type="text"
                                            name="game_name"
                                            required
                                            placeholder="e.g. Harbour Chase"
                                            class="input"
                                        />
                                    </label>

                                    <div class="grid grid-cols-1 items-end gap-3 sm:grid-cols-3">
                                        <label class="field-label sm:col-span-2">
                                            "Team allocation"
                                            <select name="team_alloc_rule" class="input">
                                                <option value="user" selected>
                                                    {allocation_label(TeamAllocRule::User)}
                                                </option>
                                                <option value="admin">{allocation_label(TeamAllocRule::Admin)}</option>
                                                <option value="auto">{allocation_label(TeamAllocRule::Auto)}</option>
                                            </select>
                                        </label>

                                        <label class="field-label">
                                            "Team limit"
                                            <input
                                                type="number"
                                                name="max_teams_rule"
                                                min="1"
                                                value="2"
                                                placeholder="Unlimited"
                                                class="input font-mono"
                                            />
                                        </label>
                                    </div>

                                    <div class="grid grid-cols-1 items-end gap-3 sm:grid-cols-3">
                                        <label class="field-label">
                                            "Starting cash ($)"
                                            <input
                                                type="number"
                                                name="starting_cash"
                                                min="0"
                                                value="0"
                                                class="input font-mono"
                                            />
                                        </label>

                                        <label class="field-label">
                                            "Tag immunity (seconds)"
                                            <input
                                                type="number"
                                                name="tag_immunity_secs"
                                                min="0"
                                                placeholder="Off"
                                                class="input font-mono"
                                            />
                                        </label>

                                        <label class="field-label">
                                            "Photo tag freeze (seconds)"
                                            <input
                                                type="number"
                                                name="photo_tag_freeze_secs"
                                                min="1"
                                                placeholder="Off"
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

                        </div>
                        <div hidden=hidden("boxes")><AdminBoxPanel /></div>
                        <div hidden=hidden("messages")><AdminCommsPanel /></div>
                        <div hidden=hidden("dev")><AdminDevDiagnosticsPanel /></div>
                    </div>
                </Show>
            </Transition>
        </div>
    }
}
