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
            get_admin_game, AdminCompleteGame, AdminPauseGame, AdminResumeGame,
            AdminRotateClaimCode, AdminRotateSpectatorCode, AdminStartGame, DeleteGame,
            SetActiveGame,
        },
    },
    models::{AdminGameState, GameStatus},
    ui::{
        admin::{
            dev::AdminDevDiagnosticsPanel, game_packs::AdminGamePacksPanel,
            game_settings::AdminGameSettingsPanel,
            hands::AdminHandsPanel, review::AdminReviewPanel, team_sheet::TeamSheet,
            teams::AdminTeamAllocationUI, AdminHeader, AdminLoginCard,
        },
        events::{use_live_events, Feed},
        game_log::GameLogUI,
        live_game::{LiveGames, Viewer},
        map::SectorEditor,
        scoreboard::ScoreboardUI,
        teams::{allocation_label, team_limit_label},
        hydrated, GameStatusBadge,
    },
};

/// The game page's sections, one at a time under the sticky bar. The address
/// keeps the open one (`?tab=cards`), so a reload stays there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GmTab {
    /// The review queue and the scoreboard.
    Live,
    /// Each team's hand.
    Cards,
    Log,
    /// Settings, packs, teams, codes, and ending or deleting the game.
    Setup,
    /// Test links and diagnostics, with `dev_mode` only.
    Dev,
}

impl GmTab {
    const ALL: [GmTab; 5] = [GmTab::Live, GmTab::Cards, GmTab::Log, GmTab::Setup, GmTab::Dev];

    fn key(self) -> &'static str {
        match self {
            GmTab::Live => "live",
            GmTab::Cards => "cards",
            GmTab::Log => "log",
            GmTab::Setup => "setup",
            GmTab::Dev => "dev",
        }
    }

    fn label(self) -> &'static str {
        match self {
            GmTab::Live => "Live",
            GmTab::Cards => "Cards",
            GmTab::Log => "Log",
            GmTab::Setup => "Setup",
            GmTab::Dev => "Dev",
        }
    }

    /// Live play has nothing to show before the game starts.
    fn shown(self, started: bool, dev: bool) -> bool {
        match self {
            GmTab::Live | GmTab::Cards | GmTab::Log => started,
            GmTab::Setup => true,
            GmTab::Dev => dev,
        }
    }
}

#[component]
pub fn AdminGamePage() -> impl IntoView {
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
    let confirming_delete = RwSignal::new(false);
    let confirming_end = RwSignal::new(false);
    let live = use_live_events();

    live.watch_auth(login.value(), |success| *success);
    live.watch_auth(logout.value(), |_| true);

    Effect::new(move |_| {
        if matches!(complete_game.value().get(), Some(Ok(_))) {
            confirming_end.set(false);
        }
    });

    let navigate = use_navigate();
    Effect::new(move |_| {
        if matches!(delete_game.value().get(), Some(Ok(()))) {
            navigate("/admin", Default::default());
        }
    });

    use crate::models::ServerEvent;
    for result in [
        start_game.value(),
        pause_game.value(),
        resume_game.value(),
        complete_game.value(),
    ] {
        Effect::new(move |_| {
            if let Some(Ok(game)) = result.get() {
                live.written(ServerEvent::GameChanged { game_id: game.id });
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
                ServerEvent::SpectatorCodeChanged { game_id },
            );
        }
    });
    let state = Resource::new(
        move || {
            (
                game_id(),
                login.version().get(),
                logout.version().get(),
                game_id().map(|id| live.version(Feed::AdminGame(id))),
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
                view! { <p class="loading-text">"Loading..."</p> }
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
                                            "← Back to Games"
                                        </A>
                                        <div class="alert-error">"Game not found."</div>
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
                                    format!(" · {}s tag immunity", game.tag_immunity_secs)
                                } else {
                                    String::new()
                                };
                                let photo_str = game
                                    .photo_tag_freeze_secs
                                    .map(|s| format!(" · {s}s photo-tag freeze"))
                                    .unwrap_or_default();
                                let econ_str = if game.starting_cash > 0 {
                                    format!(" · ${} start", game.starting_cash)
                                } else {
                                    String::new()
                                };
                                let rules = format!(
                                    "#{} · {} · {}{}{}{}",
                                    id,
                                    allocation_label(game.team_alloc_rule),
                                    team_limit_label(game.max_teams_rule),
                                    econ_str,
                                    immunity_str,
                                    photo_str,
                                );
                                let show_codes = RwSignal::new(false);

                                view! {
                                    <AdminHeader logout=logout />
                                    <div class="gm-bar">
                                        <div class="gm-bar-row">
                                            <A href="/admin" attr:class="btn-ghost" attr:aria-label="Back to games">
                                                "←"
                                            </A>
                                            <h2 class="gm-title">{game.game_name}</h2>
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
                                                            "Set Active"
                                                        </button>
                                                    }
                                                        .into_any(),
                                                    GameStatus::Setup => view! {
                                                        <button
                                                            type="button"
                                                            disabled=start_game.pending()
                                                            class="btn-success"
                                                            title="Start game and pick initial Hunted team"
                                                            on:click=move |_| {
                                                                start_game.dispatch(AdminStartGame { game_id: id });
                                                            }
                                                        >
                                                            {move || if start_game.pending().get() { "Starting..." } else { "Start Game" }}
                                                        </button>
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
                                                            {move || if pause_game.pending().get() { "Pausing..." } else { "Pause" }}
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
                                                            {move || if resume_game.pending().get() { "Resuming..." } else { "Resume" }}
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
                                                        {(t == GmTab::Live).then(|| move || {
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

                                    {move || {
                                        [start_game.value().get(), pause_game.value().get(), resume_game.value().get(), complete_game.value().get()]
                                            .into_iter()
                                            .flatten()
                                            .filter_map(Result::err)
                                            .map(|e| view! { <div class="alert-error">{format!("{e}")}</div> })
                                            .collect_view()
                                    }}

                                    <section class="card space-y-3" hidden=move || current.get() != Some(GmTab::Setup)>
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
                                                <A href=spectate_href attr:class="btn-ghost">"Open Spectator View ↗"</A>
                                                <button
                                                    type="button"
                                                    disabled=rotate_spectator.pending()
                                                    class="btn-ghost"
                                                    on:click=move |_| {
                                                        rotate_spectator.dispatch(AdminRotateSpectatorCode { game_id: id });
                                                    }
                                                >
                                                    {move || if rotate_spectator.pending().get() { "Rotating..." } else { "Rotate" }}
                                                </button>
                                            </div>
                                            <span class="meta-text">"NFC claim code"</span>
                                            <code class="gm-code text-amber-300">
                                                {move || if show_codes.get() { claim_code.clone() } else { "••••••••••".to_string() }}
                                            </code>
                                            <div class="flex flex-wrap gap-2">
                                                <button
                                                    type="button"
                                                    disabled=rotate_claim.pending()
                                                    class="btn-ghost"
                                                    on:click=move |_| {
                                                        rotate_claim.dispatch(AdminRotateClaimCode { game_id: id });
                                                    }
                                                >
                                                    {move || if rotate_claim.pending().get() { "Syncing..." } else { "Rotate & Sync NFC" }}
                                                </button>
                                            </div>
                                        </div>
                                        <button type="button" class="btn-ghost" on:click=move |_| show_codes.update(|v| *v = !*v)>
                                            {move || if show_codes.get() { "Hide codes" } else { "Reveal codes" }}
                                        </button>
                                    </section>

                                    <section class="card space-y-3" hidden=move || current.get() != Some(GmTab::Dev)>
                                        <div class="space-y-1">
                                            <p class="eyebrow">"Dev mode"</p>
                                            <h2 class="section-title">"Test links"</h2>
                                        </div>
                                        <p class="text-sm text-slate-400">
                                            "Opens the page an NFC tap on The Box opens, as if this browser claimed it."
                                        </p>
                                        <A href=claim_href attr:class="btn-ghost w-fit">"Test Claim Link ↗"</A>
                                    </section>

                                    <section class="card space-y-3 order-last" hidden=move || current.get() != Some(GmTab::Setup)>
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
                                                    "Set Active"
                                                </button>
                                            })}
                                            {matches!(status, GameStatus::Running | GameStatus::Paused).then(|| move || {
                                                if confirming_end.get() {
                                                    view! {
                                                        <button type="button" class="btn-ghost" on:click=move |_| confirming_end.set(false)>
                                                            "Cancel"
                                                        </button>
                                                        <button
                                                            type="button"
                                                            disabled=complete_game.pending()
                                                            class="btn-danger-sm"
                                                            on:click=move |_| {
                                                                complete_game.dispatch(AdminCompleteGame { game_id: id });
                                                            }
                                                        >
                                                            "Confirm End"
                                                        </button>
                                                    }
                                                        .into_any()
                                                } else {
                                                    view! {
                                                        <button type="button" class="btn-danger-ghost" on:click=move |_| confirming_end.set(true)>
                                                            "End Game"
                                                        </button>
                                                    }
                                                        .into_any()
                                                }
                                            })}
                                            <div class="ml-auto flex items-center gap-2">
                                                {move || {
                                                    if confirming_delete.get() {
                                                        view! {
                                                            <button type="button" class="btn-ghost" on:click=move |_| confirming_delete.set(false)>
                                                                "Cancel"
                                                            </button>
                                                            <button
                                                                type="button"
                                                                disabled=delete_game.pending()
                                                                class="btn-danger-sm"
                                                                on:click=move |_| {
                                                                    delete_game.dispatch(DeleteGame { id });
                                                                }
                                                            >
                                                                "Confirm Delete"
                                                            </button>
                                                        }
                                                            .into_any()
                                                    } else {
                                                        view! {
                                                            <button type="button" class="btn-danger-ghost" on:click=move |_| confirming_delete.set(true)>
                                                                "Delete Game"
                                                            </button>
                                                        }
                                                            .into_any()
                                                    }
                                                }}
                                            </div>
                                        </div>
                                    </section>
                                }
                                    .into_any()
                            }
                            Err(e) => {
                                view! { <div class="alert-error">{format!("Error: {e}")}</div> }
                                    .into_any()
                            }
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

#[component]
fn AdminGamePanels(
    state: Resource<Result<AdminGameState, ServerFnError>>,
    /// The open tab, or none until the page hydrates.
    tab: Memo<Option<GmTab>>,
    review_count: RwSignal<usize>,
) -> impl IntoView {
    let games = LiveGames::for_page();
    // Rolling codes and box ownership change during play. Only replace the
    // panels when their game, setup mode or team settings actually change.
    let panels = Memo::new(move |_| {
        state.with(|result| match result {
            Some(Ok(AdminGameState::Authorized { game, .. })) => Some((
                game.id,
                game.status == GameStatus::Setup,
                game.team_alloc_rule,
                game.max_teams_rule,
            )),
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
    // Separate, so saving settings doesn't rebuild the packs and teams panels.
    let settings = Memo::new(move |_| {
        state.with(|result| match result {
            Some(Ok(AdminGameState::Authorized { game, settings, .. })) => {
                Some((game.id, game.status == GameStatus::Setup, settings.clone()))
            }
            _ => None,
        })
    });

    view! {
        {move || panels.get().map(|(id, setup, rule, limit)| {
            let shown = move |t: GmTab| move || tab.get() != Some(t);
            view! {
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
                        <div hidden=shown(GmTab::Cards)>
                            <AdminHandsPanel game=game />
                        </div>
                        <div hidden=shown(GmTab::Log)>
                            <GameLogUI game=game />
                        </div>
                    }
                })}
                <div class="space-y-6" hidden=shown(GmTab::Setup)>
                    {move || settings.get().map(|(id, setup, settings)| view! {
                        <AdminGameSettingsPanel game_id=id setup=setup settings=settings />
                    })}
                    <AdminGamePacksPanel game_id=id setup=setup refreshable=refreshable />
                    <AdminTeamAllocationUI game_id=id setup=setup alloc_rule=rule max_teams=limit />
                    <SectorEditor game_id=id open=Signal::derive(move || tab.get() == Some(GmTab::Setup)) locked=finished />
                </div>
            }
        })}
    }
}
