//! The games there are, and what the Gamemaster keeps between them.
use leptos::prelude::*;
use leptos_router::{
    components::A,
    hooks::{use_navigate, use_query_map},
    NavigateOptions,
};
use ui_kit::{error_note, hydrated, ClientOnly};

use super::{AdminHeader, AdminLoginCard};
use crate::{
    api::{
        auth::{AdminLogin, AdminLogout},
        games::get_admin_home,
    },
    live::{use_live_events, FlowFeed},
    model::{AdminHomeState, Game, TeamAllocRule},
    ui::{allocation_label, screens::screens, team_limit_label, GameStatusBadge},
};

#[component]
fn GameListUI(games: Vec<Game>) -> impl IntoView {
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
                        "No games yet. Create one below."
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

/// The section every game has.
const GAMES: &str = "games";

/// The Gamemaster's front page (`/admin`).
#[component]
pub fn AdminHome() -> impl IntoView {
    let login = ServerAction::<AdminLogin>::new();
    let logout = ServerAction::<AdminLogout>::new();
    let live = use_live_events();

    live.watch_auth(login.value(), |success| *success);
    live.watch_auth(logout.value(), |_| true);

    let state = Resource::new(
        move || {
            (
                login.version().get(),
                logout.version().get(),
                live.version(FlowFeed::GameList),
            )
        },
        |_| get_admin_home(),
    );

    // Game list updates should leave the other sections' forms in place.
    let authorized =
        move || state.with(|result| matches!(result, Some(Ok(AdminHomeState::Authorized { .. }))));

    // One section at a time, kept in the address (`?tab=boxes`).
    let own = StoredValue::new(screens().gm_home());
    let query = use_query_map();
    let tab = Memo::new(move |_| {
        let asked = query.with(|q| q.get("tab"));
        own.with_value(|own| {
            let open = own.iter().find(|tab| asked.as_deref() == Some(tab.key) && tab.shown.is_none_or(|shown| shown.get()));
            open.map_or(GAMES, |tab| tab.key)
        })
    });
    let navigate = use_navigate();
    let select = move |key: &'static str| {
        navigate(
            &format!("/admin?tab={key}"),
            NavigateOptions { replace: true, scroll: false, ..Default::default() },
        )
    };
    // Wait for hydration before choosing (see `hydrated`).
    let ready = hydrated();
    let open = move |key: &'static str| ready.get() && tab.get() == key;
    let hidden = move |key: &'static str| move || !open(key);

    view! {
        <div class="page-dashboard">
            <Transition fallback=|| {
                view! { <p class="loading-text">"Loading…"</p> }
            }>
                <Show when=authorized fallback=move || {
                    state.get().map(|result| match result {
                        Ok(AdminHomeState::Unauthorized) => view! { <AdminLoginCard login=login /> }.into_any(),
                        Err(e) => error_note(&e),
                        _ => ().into_any(),
                    })
                }>
                    <div class="space-y-6">
                        <AdminHeader logout=logout />
                        <div class="gm-bar">
                            <div role="tablist" aria-label="Gamemaster sections" class="tab-bar">
                                {[(GAMES, "Games", None)]
                                    .into_iter()
                                    .chain(own.get_value().into_iter().map(|tab| (tab.key, tab.label, tab.shown)))
                                    .map(|(key, label, shown)| {
                                        let select = select.clone();
                                        view! {
                                            <button
                                                type="button"
                                                role="tab"
                                                aria-selected=move || open(key).to_string()
                                                class=move || if open(key) { "tab-active" } else { "tab" }
                                                hidden=move || shown.is_some_and(|shown| !(ready.get() && shown.get()))
                                                on:click=move |_| select(key)
                                            >
                                                {label}
                                            </button>
                                        }
                                    })
                                    .collect_view()}
                            </div>
                        </div>

                        <div class="space-y-6" hidden=hidden(GAMES)>
                            {move || state.get().and_then(|result| match result {
                                Ok(AdminHomeState::Authorized { games }) => Some(view! { <GameListUI games=games /> }),
                                _ => None,
                            })}
                            {screens().new_game()}
                        </div>
                        <ClientOnly>
                            {own.get_value().into_iter().map(|tab| view! { <div hidden=hidden(tab.key)>{(tab.panel)(())}</div> }).collect_view()}
                        </ClientOnly>
                    </div>
                </Show>
            </Transition>
        </div>
    }
}

/// The fields every new game has, for the form [`Screens::new_game`] makes.
/// They're named as `NewGame`'s are asked for: `game_name`, `team_alloc_rule`,
/// `max_teams_rule` and `starting_cash`. The game's own go in as children.
///
/// [`Screens::new_game`]: crate::ui::Screens::new_game
#[component]
pub fn CreateGameFields(#[prop(optional)] children: Option<Children>) -> impl IntoView {
    view! {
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

            {children.map(|children| children())}
        </div>
    }
}
