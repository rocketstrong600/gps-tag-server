use leptos::prelude::*;
use leptos_router::{
    components::A,
    hooks::{use_navigate, use_params_map, use_query_map},
    NavigateOptions,
};

use crate::{
    api::{
        auth::{AdminLogin, AdminLogout},
        dev::get_dev_mode,
        games::{
            admin_start_check, get_admin_game, AdminCompleteGame, AdminPauseGame, AdminResumeGame,
            AdminRotateClaimCode, AdminStartGame, DeleteGame, SetActiveGame,
        },
        spectator::AdminRotateSpectatorCode,
    },
    duration,
    models::{AdminGameState, GameStatus},
    ui::{
        alert, error_note, failure,
        admin::{
            dev::AdminDevDiagnosticsPanel, game_packs::AdminGamePacksPanel,
            game_settings::AdminGameSettingsPanel,
            hands::AdminHandsPanel, review::AdminReviewPanel, team_sheet::TeamSheet,
            teams::AdminTeamAllocationUI, unsaved::Unsaved, AdminHeader, AdminLoginCard,
        },
        buttons::Confirm,
        events::{use_live_events, FlowFeed},
        game_log::GameLogUI,
        live_game::{LiveGames, Viewer},
        map::{GmLiveMap, SectorEditor},
        scoreboard::ScoreboardUI,
        teams::{allocation_label, team_limit_label},
        hydrated, ClientOnly, GameStatusBadge,
    },
};

/// The game page's sections, one at a time under the sticky bar. The address
/// keeps the open one (`?tab=cards`), so a reload stays there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GmTab {
    /// The review queue and the scoreboard.
    Live,
    /// Full live tactical map (The Box, spoofs, sectors, Radar and team intel).
    Map,
    /// Each team's hand.
    Cards,
    Log,
    /// Settings, packs, teams, codes, and ending or deleting the game.
    Setup,
    /// Test links and diagnostics, with `dev_mode` only.
    Dev,
}

impl GmTab {
    const ALL: [GmTab; 6] = [GmTab::Live, GmTab::Map, GmTab::Cards, GmTab::Log, GmTab::Setup, GmTab::Dev];

    fn key(self) -> &'static str {
        match self {
            GmTab::Live => "live",
            GmTab::Map => "map",
            GmTab::Cards => "cards",
            GmTab::Log => "log",
            GmTab::Setup => "setup",
            GmTab::Dev => "dev",
        }
    }

    fn label(self) -> &'static str {
        match self {
            GmTab::Live => "Live",
            GmTab::Map => "Map",
            GmTab::Cards => "Cards",
            GmTab::Log => "Log",
            GmTab::Setup => "Setup",
            GmTab::Dev => "Dev",
        }
    }

    /// Live play has nothing to show before the game starts.
    fn shown(self, started: bool, dev: bool) -> bool {
        match self {
            GmTab::Live | GmTab::Map | GmTab::Cards | GmTab::Log => started,
            GmTab::Setup => true,
            GmTab::Dev => dev,
        }
    }
}

/// The Setup tab's sections, by id, for the links at its top.
const SETUP_SECTIONS: [(&str, &str); 7] = [
    ("game", "Codes"),
    ("settings", "Settings"),
    ("packs", "Packs"),
    ("teams", "Teams"),
    ("players", "Players"),
    ("sectors", "Sectors"),
    ("finish", "Finish"),
];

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
    let rotate_spectator = ServerAction::<AdminRotateSpectatorCode>::new();
    let rotate_claim = ServerAction::<AdminRotateClaimCode>::new();
    let live = use_live_events();

    live.watch_auth(login.value(), |success| *success);
    live.watch_auth(logout.value(), |_| true);

    let navigate = use_navigate();
    Effect::new(move |_| {
        if matches!(delete_game.value().get(), Some(Ok(()))) {
            navigate("/admin", Default::default());
        }
    });

    use crate::models::{FlowEvent, ServerEvent};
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
            live.after_write(
                rotate_claim.value(),
                ServerEvent::ClaimCodeChanged { game_id },
            );
            live.after_write(
                rotate_spectator.value(),
                FlowEvent::SpectatorCodeChanged { game_id },
            );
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
    let dev_mode = Resource::new(|| (), |_| get_dev_mode());
    let dev = Signal::derive(move || matches!(dev_mode.get(), Some(Ok(true))));
    let query = use_query_map();
    let tab = Memo::new(move |_| {
        let (started, dev) = (started.get(), dev.get());
        query
            .with(|q| q.get("tab"))
            .and_then(|key| GmTab::ALL.into_iter().find(|t| t.key() == key))
            .filter(|t| t.shown(started, dev))
            .unwrap_or(if started { GmTab::Live } else { GmTab::Setup })
    });
    let navigate_tab = use_navigate();
    let select_tab = Callback::new(move |t: GmTab| {
        if let Some(id) = game_id() {
            // Keep the Cards tab's team across tab switches.
            let team = query
                .with_untracked(|q| q.get("team")?.parse::<i64>().ok())
                .map_or_else(String::new, |team| format!("&team={team}"));
            navigate_tab(
                &format!("/admin/game/{id}?tab={}{team}", t.key()),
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
                                spectator_code,
                                claim_code,
                                ..
                            }) => {
                                let id = game.id;
                                let is_active = game.is_active;
                                let status = game.status;
                                let spectate_href = format!("/spectate/{spectator_code}");
                                let claim_href = format!("/claim/{claim_code}");
                                let immunity_str = if game.tag_immunity_secs > 0 {
                                    format!(" · {} tag immunity", duration::short(game.tag_immunity_secs))
                                } else {
                                    String::new()
                                };
                                let econ_str = if game.starting_cash > 0 {
                                    format!(" · ${} start", game.starting_cash)
                                } else {
                                    String::new()
                                };
                                let rules = format!(
                                    "#{} · {} · {}{}{}",
                                    id,
                                    allocation_label(game.team_alloc_rule),
                                    team_limit_label(game.max_teams_rule),
                                    econ_str,
                                    immunity_str,
                                );
                                let show_codes = RwSignal::new(false);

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
                                                            text="Settings, packs and cards lock, every team gets its cards, and a random team gets The Box."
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
                                            {GmTab::ALL
                                                .into_iter()
                                                .map(|t| view! {
                                                    <button
                                                        type="button"
                                                        role="tab"
                                                        aria-selected=move || (current.get() == Some(t)).to_string()
                                                        class=move || if current.get() == Some(t) { "tab-active" } else { "tab" }
                                                        hidden=move || if ready.get() { !t.shown(started.get(), dev.get()) } else { t == GmTab::Dev }
                                                        on:click=move |_| select_tab.run(t)
                                                    >
                                                        {t.label()}
                                                        {(t == GmTab::Live).then_some(move || {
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
                                    {[rotate_spectator.value(), rotate_claim.value()].map(failure)}

                                    <nav class="jump-links" aria-label="Setup sections" hidden=move || current.get() != Some(GmTab::Setup)>
                                        {SETUP_SECTIONS.map(|(id, name)| view! { <a href=format!("#{id}") class="chip">{name}</a> })}
                                    </nav>
                                    <section id="game" class="card space-y-3" hidden=move || current.get() != Some(GmTab::Setup)>
                                        <div class="space-y-1">
                                            <h2 class="section-title">"Game"</h2>
                                            <p class="meta-text">{rules}</p>
                                        </div>
                                        <div class="gm-codes">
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
                                            <span class="meta-text">"NFC claim code"</span>
                                            <code class="gm-code text-amber-300">
                                                {move || if show_codes.get() { claim_code.clone() } else { "••••••••••".to_string() }}
                                            </code>
                                            <div class="flex flex-wrap gap-2">
                                                <Confirm label=Signal::derive(move || if rotate_claim.pending().get() { "Changing…" } else { "New code" }.to_string())
                                                    class="btn-ghost" title="Make a new claim code?".to_string()
                                                    text="The Box writes it to its NFC tag. Until it has, nobody can claim, and links already open stop working."
                                                    action="Make a new code" disabled=rotate_claim.pending()
                                                    on_confirm=move |()| { rotate_claim.dispatch(AdminRotateClaimCode { game_id: id }); } />
                                            </div>
                                        </div>
                                        <button type="button" class="btn-ghost" on:click=move |_| show_codes.update(|v| *v = !*v)>
                                            {move || if show_codes.get() { "Hide codes" } else { "Reveal codes" }}
                                        </button>
                                    </section>

                                    <section class="card space-y-3" hidden=move || current.get() != Some(GmTab::Dev)>
                                        <h2 class="section-title">"Test links"</h2>
                                        <p class="text-sm text-slate-400">
                                            "Opens the page an NFC tap on The Box opens, as if this browser claimed it."
                                        </p>
                                        <A href=claim_href attr:class="btn-ghost w-fit">"Test claim link ↗"</A>
                                    </section>

                                    <section id="finish" class="card space-y-3 order-last" hidden=move || current.get() != Some(GmTab::Setup)>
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
                                                    text="Its teams, players, cards, proof and log go with it. This can't be undone."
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
                <AdminGamePanels state=state tab=current review_count=review_count />
                // Mounted when an authorized Dev tab opens, so its read
                // happens after any sign-in on this page. The memo keeps a
                // refetch from remounting it, and lives in here so its read
                // of `state` is the transition's.
                {
                    let authorized = Memo::new(move |_| {
                        state.with(|result| matches!(result, Some(Ok(AdminGameState::Authorized { .. }))))
                    });
                    move || (authorized.get() && current.get() == Some(GmTab::Dev))
                        .then(|| view! { <AdminDevDiagnosticsPanel /> })
                }
            </Transition>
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
        None => view! { <p class="loading-text">"Checking teams, players and The Box…"</p> }.into_any(),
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
    tab: Memo<Option<GmTab>>,
    review_count: RwSignal<usize>,
) -> impl IntoView {
    let games = LiveGames::for_page();
    // Rolling codes and box ownership change during play. Only replace the
    // panels when their game, setup mode or team settings actually change. A
    // failed refetch leaves what's being edited in setup.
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
    // A running or paused game can take Card Studio edits.
    let refreshable = Signal::derive(move || {
        state.with(|result| {
            matches!(result, Some(Ok(AdminGameState::Authorized { game, .. }))
                if matches!(game.status, GameStatus::Running | GameStatus::Paused))
        })
    });
    let finished = Signal::derive(move || {
        state.with(|result| {
            matches!(result, Some(Ok(AdminGameState::Authorized { game, .. })) if game.status == GameStatus::Completed)
        })
    });
    // Separate, so saving settings doesn't rebuild any panel.
    let latest = Memo::new(move |last: Option<&Option<_>>| {
        state.with(|result| match result {
            Some(Ok(AdminGameState::Authorized { settings, .. })) => Some(settings.clone()),
            Some(Err(_)) => last.cloned().flatten(),
            _ => None,
        })
    });

    view! {
        {move || panels.get().and_then(|(id, setup, rule, limit)| {
            let first = latest.get_untracked()?;
            // One client-side roster for Setup, team sheets and proof review.
            let live = use_live_events();
            provide_context(LocalResource::new(move || {
                live.version(FlowFeed::Roster(id));
                crate::api::teams::get_admin_roster(id)
            }));
            let settings = Memo::new(move |_| latest.get().unwrap_or_else(|| first.clone()));
            let shown = move |t: GmTab| move || tab.get() != Some(t);
            Some(view! {
                {(!setup).then(|| {
                    let game = games.get(id, Viewer::Admin);
                    let sheet = RwSignal::new(None::<i64>);
                    view! {
                        <div class="space-y-6" hidden=shown(GmTab::Live)>
                            <AdminReviewPanel game=game waiting=review_count />
                            <ScoreboardUI game=game my_team_id=None
                                on_team=Callback::new(move |team| sheet.set(Some(team))) />
                        </div>
                        <TeamSheet game=game team=sheet />
                        <div hidden=shown(GmTab::Map)>
                            <GmLiveMap game_id=id open=Signal::derive(move || tab.get() == Some(GmTab::Map)) />
                        </div>
                        <div hidden=shown(GmTab::Cards)>
                            <AdminHandsPanel game=game />
                        </div>
                        <div hidden=shown(GmTab::Log)>
                            <GameLogUI game=game />
                        </div>
                    }
                })}
                <div class="space-y-6" hidden=shown(GmTab::Setup)>
                    <AdminGameSettingsPanel game_id=id setup=setup settings=settings />
                    <ClientOnly>
                        <AdminGamePacksPanel game_id=id setup=setup refreshable=refreshable />
                        <AdminTeamAllocationUI game_id=id setup=setup alloc_rule=rule max_teams=limit />
                    </ClientOnly>
                    <SectorEditor game_id=id open=Signal::derive(move || tab.get() == Some(GmTab::Setup)) locked=finished />
                </div>
            })
        })}
    }
}
