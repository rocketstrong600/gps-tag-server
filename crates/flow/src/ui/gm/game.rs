//! One game, from setting it up to its final scores.
use std::sync::Arc;

use leptos::{html, prelude::*};
use leptos_router::{
    components::A,
    hooks::{use_navigate, use_params_map, use_query_map},
    NavigateOptions,
};
use serde_json::{Map, Value};
use ui_kit::{alert, error_note, failure, hydrated, ClientOnly, Confirm, Unsaved};

use super::{
    gm_words, team_sheet::TeamSheet, teams::AdminTeamAllocationUI, AdminHeader, AdminLoginCard, GmPage, GmScreens, Tab,
};
use crate::{
    api::{
        auth::{AdminLogin, AdminLogout},
        games::{
            admin_start_check, get_admin_game, AdminCompleteGame, AdminPauseGame, AdminResumeGame,
            AdminRotateInviteCode, AdminStartGame, DeleteGame, SetActiveGame,
        },
        spectator::AdminRotateSpectatorCode,
        teams::get_admin_roster,
    },
    events::FlowEvent,
    live::{use_live_events, FlowFeed},
    model::{AdminGameState, Game, GameStatus},
    ui::{
        allocation_label,
        screens::screens,
        team_limit_label, GameLogUI, GameStatusBadge, LiveGames, ScoreboardUI, Viewer,
    },
};

/// A tab, and whether there's anything on it now. The page shows one at a time
/// under the sticky bar, and the address keeps which (`?tab=log`), so a reload
/// stays there.
#[derive(Clone, Copy)]
struct TabButton {
    key: &'static str,
    label: &'static str,
    shown: Signal<bool>,
    /// It's left out until the page hydrates.
    late: bool,
}

/// The review queue and the scoreboard.
const LIVE: &str = "live";
const LOG: &str = "log";
/// Settings, teams, codes, and ending or deleting the game.
const SETUP: &str = "setup";

/// The Gamemaster's page for one game (`/admin/game/:id`).
#[component]
pub fn AdminGamePage() -> impl IntoView {
    Unsaved::provide();
    let params = use_params_map();
    let game_id = move || params.read().get("id").and_then(|s| s.parse::<i64>().ok());

    let login = ServerAction::<AdminLogin>::new();
    let logout = ServerAction::<AdminLogout>::new();
    let set_active = ServerAction::<SetActiveGame>::new();
    let delete_game = ServerAction::<DeleteGame>::new();
    let start_game = ServerAction::<AdminStartGame>::new();
    let pause_game = ServerAction::<AdminPauseGame>::new();
    let resume_game = ServerAction::<AdminResumeGame>::new();
    let complete_game = ServerAction::<AdminCompleteGame>::new();
    let rotate_invite = ServerAction::<AdminRotateInviteCode>::new();
    let rotate_spectator = ServerAction::<AdminRotateSpectatorCode>::new();
    let live = use_live_events();

    live.watch_auth(login.value(), |success| *success);
    live.watch_auth(logout.value(), |_| true);

    let navigate = use_navigate();
    Effect::new(move |_| {
        if matches!(delete_game.value().get(), Some(Ok(()))) {
            navigate("/admin", Default::default());
        }
    });

    for result in [
        start_game.value(),
        pause_game.value(),
        resume_game.value(),
        complete_game.value(),
    ] {
        Effect::new(move |_| {
            if let Some(Ok(game)) = result.get() {
                live.written(FlowEvent::GameChanged { game_id: game.id });
            }
        });
    }
    Effect::new(move |_| {
        if matches!(set_active.value().get(), Some(Ok(()))) && !live.is_connected() {
            live.resync();
        }
    });
    Effect::new(move |_| {
        if let Some(game_id) = game_id() {
            live.after_write(rotate_invite.value(), FlowEvent::GameChanged { game_id });
            live.after_write(rotate_spectator.value(), FlowEvent::SpectatorCodeChanged { game_id });
        }
    });
    let state = Resource::new(
        move || {
            (
                game_id(),
                login.version().get(),
                logout.version().get(),
                game_id().map(|id| live.version(FlowFeed::AdminGame(id))),
            )
        },
        |(id, ..)| async move {
            match id {
                Some(id) => get_admin_game(id).await,
                None => Ok(AdminGameState::NotFound),
            }
        },
    );

    let started = Signal::derive(move || {
        state.with(|result| {
            matches!(result, Some(Ok(AdminGameState::Authorized { game, .. })) if game.status != GameStatus::Setup)
        })
    });
    // Outside the `Transition`, so what the game reads and does for its part of
    // the page lasts as long as the page.
    let own = screens().gamemaster(Signal::derive(game_id));
    let tabs = {
        let always = Signal::stored(true);
        let ours = |key, label, shown| TabButton { key, label, shown, late: false };
        let theirs = |tab: &Tab<GmPage>, when: Signal<bool>| TabButton {
            key: tab.key,
            label: tab.label,
            shown: tab.shown.map_or(when, |shown| Signal::derive(move || when.get() && shown.get())),
            late: tab.shown.is_some(),
        };
        let mut tabs = vec![ours(LIVE, "Live", started)];
        tabs.extend(own.play_tabs().iter().map(|tab| theirs(tab, started)));
        tabs.extend([ours(LOG, "Log", started), ours(SETUP, "Setup", always)]);
        tabs.extend(own.more_tabs().iter().map(|tab| theirs(tab, always)));
        StoredValue::new(tabs)
    };
    let own = StoredValue::new(own);
    let query = use_query_map();
    let tab = Memo::new(move |_| {
        let started = started.get();
        let asked = query.with(|q| q.get("tab"));
        let open = tabs.with_value(|tabs| tabs.iter().find(|t| asked.as_deref() == Some(t.key) && t.shown.get()).map(|t| t.key));
        open.unwrap_or(if started { LIVE } else { SETUP })
    });
    let navigate_tab = use_navigate();
    let select_tab = Callback::new(move |tab: &'static str| {
        if let Some(id) = game_id() {
            // Keep the team a tab has open across tab switches.
            let team = query
                .with_untracked(|q| q.get("team")?.parse::<i64>().ok())
                .map_or_else(String::new, |team| format!("&team={team}"));
            navigate_tab(
                &format!("/admin/game/{id}?tab={tab}{team}"),
                NavigateOptions {
                    replace: true,
                    scroll: false,
                    ..Default::default()
                },
            );
        }
    });
    // The open tab, once hydrated (see `hydrated`); none on the server.
    let ready = hydrated();
    let current = Memo::new(move |_| ready.get().then(|| tab.get()));
    let review_count = RwSignal::new(0usize);

    view! {
        <div class="gm-page">
            <Transition fallback=|| {
                view! { <p class="loading-text">"Loading…"</p> }
            }>
                {move || {
                    state
                        .get()
                        .map(|res| match res {
                            Ok(AdminGameState::Unauthorized) => {
                                view! {
                                    <div class="mx-auto max-w-md">
                                        <AdminLoginCard login=login />
                                    </div>
                                }
                                    .into_any()
                            }
                            Ok(AdminGameState::NotFound) => {
                                view! {
                                    <div class="space-y-6">
                                        <AdminHeader logout=logout />
                                        <A href="/admin" attr:class="btn-ghost">
                                            "← Back to games"
                                        </A>
                                        {alert("Game not found.")}
                                    </div>
                                }
                                    .into_any()
                            }
                            Ok(AdminGameState::Authorized {
                                game,
                                invite_code,
                                spectator_code,
                                private,
                            }) => {
                                let id = game.id;
                                let is_active = game.is_active;
                                let status = game.status;
                                let spectate_href = format!("/spectate/{spectator_code}");
                                let rules = [
                                    Some(format!("#{id}")),
                                    Some(allocation_label(game.team_alloc_rule).to_string()),
                                    Some(team_limit_label(game.max_teams_rule)),
                                    (game.starting_cash > 0).then(|| format!("${} start", game.starting_cash)),
                                    own.with_value(|own| own.note(&game)),
                                ];
                                let rules = rules.into_iter().flatten().collect::<Vec<_>>().join(" · ");
                                let show_codes = RwSignal::new(false);
                                let links = own.with_value(|own| own.setup_links());
                                let links: Vec<_> = [("game", "Codes")].iter().chain(links.before_teams)
                                    .chain(&[("teams", "Teams"), ("players", "Players")]).chain(links.after_teams)
                                    .chain(&[("finish", "Finish")]).copied().collect();

                                view! {
                                    <AdminHeader logout=logout />
                                    <div class="gm-bar">
                                        <div class="gm-bar-row">
                                            <A href="/admin" attr:class="btn-ghost" attr:aria-label="Back to games">
                                                "←"
                                            </A>
                                            <h2 class="gm-title">{game.game_name.clone()}</h2>
                                            <GameStatusBadge status=status />
                                            {(!is_active).then(|| view! {
                                                <span class="badge-muted">"Not active"</span>
                                            })}
                                            <div class="gm-bar-actions">
                                                {match status {
                                                    GameStatus::Setup if !is_active => view! {
                                                        <button
                                                            type="button"
                                                            disabled=set_active.pending()
                                                            class="btn-primary w-auto"
                                                            on:click=move |_| {
                                                                set_active.dispatch(SetActiveGame { game_id: Some(id) });
                                                            }
                                                        >
                                                            "Set active"
                                                        </button>
                                                    }
                                                        .into_any(),
                                                    GameStatus::Setup => view! {
                                                        <Confirm
                                                            label=Signal::derive(move || if start_game.pending().get() { "Starting…" } else { "Start game" }.to_string())
                                                            class="btn-success" safe=true title="Start the game?".to_string()
                                                            text=gm_words().starting
                                                            action="Start game" disabled=start_game.pending()
                                                            on_confirm=move |()| { start_game.dispatch(AdminStartGame { game_id: id }); }
                                                            details=move || view! { <StartCheck game_id=id /> } />
                                                    }
                                                        .into_any(),
                                                    GameStatus::Running => view! {
                                                        <button
                                                            type="button"
                                                            disabled=pause_game.pending()
                                                            class="btn-warning"
                                                            on:click=move |_| {
                                                                pause_game.dispatch(AdminPauseGame { game_id: id });
                                                            }
                                                        >
                                                            {move || if pause_game.pending().get() { "Pausing…" } else { "Pause" }}
                                                        </button>
                                                    }
                                                        .into_any(),
                                                    GameStatus::Paused => view! {
                                                        <button
                                                            type="button"
                                                            disabled=resume_game.pending()
                                                            class="btn-success"
                                                            on:click=move |_| {
                                                                resume_game.dispatch(AdminResumeGame { game_id: id });
                                                            }
                                                        >
                                                            {move || if resume_game.pending().get() { "Resuming…" } else { "Resume" }}
                                                        </button>
                                                    }
                                                        .into_any(),
                                                    GameStatus::Completed => ().into_any(),
                                                }}
                                            </div>
                                        </div>
                                        <div role="tablist" aria-label="Game sections" class="tab-bar">
                                            {tabs.get_value()
                                                .into_iter()
                                                .map(|TabButton { key, label, shown, late }| view! {
                                                    <button
                                                        type="button"
                                                        role="tab"
                                                        aria-selected=move || (current.get() == Some(key)).to_string()
                                                        class=move || if current.get() == Some(key) { "tab-active" } else { "tab" }
                                                        hidden=move || if ready.get() { !shown.get() } else { late }
                                                        on:click=move |_| select_tab.run(key)
                                                    >
                                                        {label}
                                                        {(key == LIVE).then_some(move || {
                                                            let n = review_count.get();
                                                            (n > 0).then(|| view! {
                                                                <span class="tab-count" aria-label=format!("{n} to review")>{n}</span>
                                                            })
                                                        })}
                                                    </button>
                                                })
                                                .collect_view()}
                                        </div>
                                    </div>

                                    {[start_game.value(), pause_game.value(), resume_game.value(), complete_game.value()].map(failure)}
                                    {[set_active.value(), delete_game.value()].map(failure)}
                                    {failure(rotate_invite.value())}
                                    {failure(rotate_spectator.value())}
                                    {own.with_value(|own| own.failures())}

                                    <nav class="jump-links" aria-label="Setup sections" hidden=move || current.get() != Some(SETUP)>
                                        {links.into_iter().map(|(id, name)| view! { <a href=format!("#{id}") class="chip">{name}</a> }).collect_view()}
                                    </nav>
                                    <section id="game" class="card space-y-3" hidden=move || current.get() != Some(SETUP)>
                                        <div class="space-y-1">
                                            <h2 class="section-title">"Game"</h2>
                                            <p class="meta-text">{rules}</p>
                                        </div>
                                        <div class="gm-codes">
                                            // Nobody can join once it has started.
                                            {(status == GameStatus::Setup).then(|| view! {
                                                <InviteCode game_id=id code=invite_code shown=show_codes rotate=rotate_invite />
                                            }
                                                .into_any())}
                                            <span class="meta-text">"Spectator code"</span>
                                            <code class="gm-code text-cyan-300">
                                                {move || if show_codes.get() { spectator_code.clone() } else { "••••••••".to_string() }}
                                            </code>
                                            <div class="flex flex-wrap gap-2">
                                                <A href=spectate_href attr:class="btn-ghost">"Open spectator view ↗"</A>
                                                <Confirm label=Signal::derive(move || if rotate_spectator.pending().get() { "Changing…" } else { "New code" }.to_string())
                                                    class="btn-ghost" title="Make a new spectator code?".to_string()
                                                    text="Everyone watching now is signed out and needs the new link."
                                                    action="Make a new code" disabled=rotate_spectator.pending()
                                                    on_confirm=move |()| { rotate_spectator.dispatch(AdminRotateSpectatorCode { game_id: id }); } />
                                            </div>
                                            {own.with_value(|own| own.codes(id, &private, show_codes.into()))}
                                        </div>
                                        <button type="button" class="btn-ghost" on:click=move |_| show_codes.update(|v| *v = !*v)>
                                            {move || if show_codes.get() { "Hide codes" } else { "Reveal codes" }}
                                        </button>
                                    </section>

                                    <section id="finish" class="card space-y-3 order-last" hidden=move || current.get() != Some(SETUP)>
                                        <div class="space-y-1">
                                            <h2 class="section-title">"Finish or remove"</h2>
                                            <p class="text-sm text-slate-400">
                                                "Players only see the active game. Ending a game stops the clocks for good."
                                            </p>
                                        </div>
                                        <div class="flex flex-wrap gap-2">
                                            {is_active.then(|| view! {
                                                <button
                                                    type="button"
                                                    disabled=set_active.pending()
                                                    class="btn-secondary"
                                                    on:click=move |_| {
                                                        set_active.dispatch(SetActiveGame { game_id: None });
                                                    }
                                                >
                                                    "Deactivate"
                                                </button>
                                            })}
                                            {(!is_active && status != GameStatus::Setup).then(|| view! {
                                                <button
                                                    type="button"
                                                    disabled=set_active.pending()
                                                    class="btn-primary w-auto"
                                                    on:click=move |_| {
                                                        set_active.dispatch(SetActiveGame { game_id: Some(id) });
                                                    }
                                                >
                                                    "Set active"
                                                </button>
                                            })}
                                            {matches!(status, GameStatus::Running | GameStatus::Paused).then(|| view! {
                                                <Confirm label="End game" title="End the game?".to_string()
                                                    text="The clocks stop for good and players see the final scores. A game that has ended can't be started again."
                                                    action="End game" disabled=complete_game.pending()
                                                    on_confirm=move |()| { complete_game.dispatch(AdminCompleteGame { game_id: id }); } />
                                            })}
                                            <div class="ml-auto">
                                                <Confirm label="Delete game" title="Delete this game?".to_string()
                                                    text=format!("Its {} go with it. This can't be undone.", gm_words().belongings)
                                                    action="Delete game" disabled=delete_game.pending()
                                                    on_confirm=move |()| { delete_game.dispatch(DeleteGame { id }); } />
                                            </div>
                                        </div>
                                    </section>
                                }
                                    .into_any()
                            }
                            Err(e) => error_note(&e),
                        })
                }}
                <AdminGamePanels state=state tab=current own=own review_count=review_count />
            </Transition>
        </div>
    }
}

/// The invite's line among the codes, with a dialog for handing it out.
#[component]
fn InviteCode(
    game_id: i64,
    code: String,
    #[prop(into)] shown: Signal<bool>,
    rotate: ServerAction<AdminRotateInviteCode>,
) -> impl IntoView {
    let dialog = NodeRef::<html::Dialog>::new();
    // Only the browser knows the address the site is on.
    let link = RwSignal::new(String::new());
    let copied = RwSignal::new(false);
    let path = format!("/join/{code}");
    let show = move |_| {
        copied.set(false);
        #[cfg(feature = "hydrate")]
        if let Some(dialog) = dialog.get_untracked() {
            link.set(window().location().origin().unwrap_or_default() + &path);
            let _ = dialog.show_modal();
        }
        #[cfg(not(feature = "hydrate"))]
        let _ = &path;
    };
    let hide = move |_| {
        #[cfg(feature = "hydrate")]
        if let Some(dialog) = dialog.get_untracked() {
            dialog.close();
        }
    };
    let copy = move |_| {
        #[cfg(feature = "hydrate")]
        leptos::task::spawn_local(async move {
            let clipboard = window().navigator().clipboard();
            let done = wasm_bindgen_futures::JsFuture::from(clipboard.write_text(&link.get_untracked())).await;
            copied.set(done.is_ok());
        });
    };
    view! {
        <span class="meta-text">"Invite code"</span>
        <code class="gm-code text-emerald-300">
            {move || if shown.get() { code.clone() } else { "••••••••".to_string() }}
        </code>
        <div class="flex flex-wrap gap-2">
            <button type="button" class="btn-ghost" aria-haspopup="dialog" on:click=show>"Invite players"</button>
            <Confirm label=Signal::derive(move || if rotate.pending().get() { "Changing…" } else { "New code" }.to_string())
                class="btn-ghost" title="Make a new invite?".to_string()
                text="The old link and code stop working. Players who have signed up already stay in."
                action="Make a new code" disabled=rotate.pending()
                on_confirm=move |()| { rotate.dispatch(AdminRotateInviteCode { game_id }); } />
            <dialog node_ref=dialog class="confirm" aria-label="Invite players">
                <h2 class="section-title">"Invite players"</h2>
                <p class="text-sm text-slate-300">"Anyone with this link can sign up until the game starts."</p>
                <p class="invite-link">{link}</p>
                <div class="form-actions">
                    <button type="button" class="btn-secondary" on:click=hide>"Close"</button>
                    <button type="button" class="btn-success" on:click=copy>
                        {move || if copied.get() { "Copied" } else { "Copy link" }}
                    </button>
                </div>
            </dialog>
        </div>
    }
}

/// What isn't ready yet, in the start dialog.
#[component]
fn StartCheck(game_id: i64) -> impl IntoView {
    let live = use_live_events();
    let check = LocalResource::new(move || {
        live.version(FlowFeed::Roster(game_id));
        admin_start_check(game_id)
    });
    let checked = move || match check.get() {
        None => view! { <p class="loading-text">{format!("Checking {}…", gm_words().checked)}</p> }.into_any(),
        Some(Ok(problems)) if problems.is_empty() => Unsaved::warning()
            .is_none()
            .then(|| view! { <p class="alert-success">"Everything looks ready."</p> })
            .into_any(),
        Some(Ok(problems)) => view! {
            <ul class="alert-warning list-disc space-y-1 pl-8">
                {problems.into_iter().map(|problem| view! { <li>{problem}</li> }).collect_view()}
            </ul>
        }
        .into_any(),
        Some(Err(e)) => error_note(&e),
    };
    // The page knows this one itself, so it doesn't wait for the server.
    view! {
        {move || Unsaved::warning().map(|text| view! { <p class="alert-warning">{text}</p> })}
        {checked}
    }
}

#[component]
fn AdminGamePanels(
    state: Resource<Result<AdminGameState, ServerFnError>>,
    /// The open tab, or none until the page hydrates.
    tab: Memo<Option<&'static str>>,
    own: StoredValue<Arc<dyn GmScreens>>,
    review_count: RwSignal<usize>,
) -> impl IntoView {
    let games = LiveGames::for_page();
    // What the rules add to a game changes during play. Only replace the panels
    // when their game, setup mode or team settings actually change. A failed
    // refetch leaves what's being edited in setup.
    let panels = Memo::new(move |last: Option<&Option<(i64, bool, _, _)>>| {
        state.with(|result| match result {
            Some(Ok(AdminGameState::Authorized { game, .. })) => Some((
                game.id,
                game.status == GameStatus::Setup,
                game.team_alloc_rule,
                game.max_teams_rule,
            )),
            Some(Err(_)) => last.copied().flatten().filter(|(_, setup, ..)| *setup),
            _ => None,
        })
    });
    // Separate, so saving settings doesn't rebuild any panel.
    let latest = Memo::new(move |last: Option<&Option<(Game, Map<String, Value>)>>| {
        state.with(|result| match result {
            Some(Ok(AdminGameState::Authorized { game, private, .. })) => Some(((**game).clone(), private.clone())),
            Some(Err(_)) => last.cloned().flatten(),
            _ => None,
        })
    });

    view! {
        {move || panels.get().and_then(|(id, setup, rule, limit)| {
            let first = StoredValue::new(latest.get_untracked()?);
            // One client-side roster for everything on the page.
            let feed = use_live_events();
            provide_context(LocalResource::new(move || {
                feed.version(FlowFeed::Roster(id));
                get_admin_roster(id)
            }));
            let latest = Signal::derive(move || latest.get().unwrap_or_else(|| first.get_value()));
            let live = (!setup).then(|| games.get(id, Viewer::Admin));
            let open = move |key: &'static str| Signal::derive(move || tab.get() == Some(key));
            let page = move |key| GmPage {
                id,
                setup,
                live,
                game: Signal::derive(move || latest.with(|(game, _)| game.clone())),
                private: Signal::derive(move || latest.with(|(_, private)| private.clone())),
                open: open(key),
            };
            let hidden = move |key| move || tab.get() != Some(key);
            let panels = move |tabs: Vec<Tab<GmPage>>| {
                tabs.into_iter()
                    .map(|tab| view! { <div hidden=hidden(tab.key)>{(tab.panel)(page(tab.key))}</div> })
                    .collect_view()
            };
            Some(view! {
                {live.map(|game| {
                    let sheet = RwSignal::new(None::<i64>);
                    view! {
                        <div class="space-y-6" hidden=hidden(LIVE)>
                            {own.with_value(|own| own.above_scores(game, review_count))}
                            <ScoreboardUI game=game my_team_id=None
                                on_team=Callback::new(move |team| sheet.set(Some(team))) />
                        </div>
                        <TeamSheet game=game team=sheet own=own />
                        {panels(own.with_value(|own| own.play_tabs()))}
                        <div hidden=hidden(LOG)>
                            <GameLogUI game=game />
                        </div>
                    }
                })}
                <div class="space-y-6" hidden=hidden(SETUP)>
                    {own.with_value(|own| own.before_teams(page(SETUP)))}
                    <ClientOnly>
                        <AdminTeamAllocationUI game_id=id setup=setup alloc_rule=rule max_teams=limit />
                    </ClientOnly>
                    {own.with_value(|own| own.after_teams(page(SETUP)))}
                </div>
                {panels(own.with_value(|own| own.more_tabs()))}
            })
        })}
    }
}
