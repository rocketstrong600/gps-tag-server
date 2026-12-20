use leptos::prelude::*;
use leptos_router::{
    components::A,
    hooks::{use_navigate, use_params_map},
};

use crate::{
    api::{
        auth::{AdminLogin, AdminLogout},
        games::{
            get_admin_game, AdminCompleteGame, AdminPauseGame, AdminResumeGame,
            AdminRotateClaimCode, AdminRotateSpectatorCode, AdminStartGame, DeleteGame,
            SetActiveGame,
        },
    },
    models::{AdminGameState, GameStatus},
    ui::{
        admin::{
            game_packs::AdminGamePacksPanel, game_settings::AdminGameSettingsPanel,
            hands::AdminHandsPanel, review::AdminReviewPanel, teams::AdminTeamAllocationUI, AdminHeader, AdminLoginCard,
        },
        events::{use_live_events, Feed},
        game_log::GameLogUI,
        live_game::{LiveGames, Viewer},
        scoreboard::ScoreboardUI,
        teams::{allocation_label, team_limit_label},
        GameStatusBadge,
    },
};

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

    view! {
        <div class="page-dashboard">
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

                                view! {
                                    <div class="space-y-6">
                                        <AdminHeader logout=logout />
                                        <A href="/admin" attr:class="btn-ghost">
                                            "← Back to Games"
                                        </A>
                                        <section class="card space-y-4">
                                            <div class="space-y-2">
                                                <div class="flex flex-wrap items-center gap-2">
                                                    <h2 class="section-title">{game.game_name}</h2>
                                                    {is_active
                                                        .then(|| {
                                                            view! { <span class="badge-emerald">"Active"</span> }
                                                        })}
                                                    <GameStatusBadge status=status />
                                                </div>
                                                <p class="meta-text">
                                                    {format!(
                                                        "#{} · {} · {}{}{}{}",
                                                        id,
                                                        allocation_label(game.team_alloc_rule),
                                                        team_limit_label(game.max_teams_rule),
                                                        econ_str,
                                                        immunity_str,
                                                        photo_str,
                                                    )}
                                                </p>
                                                {
                                                    let show_codes = RwSignal::new(false);
                                                    view! {
                                                        <div class="pt-1 space-y-2 text-xs">
                                                            <div class="flex flex-wrap items-center gap-2">
                                                                <span class="meta-text">"Spectator code:"</span>
                                                                <code class="rounded bg-slate-900 px-2 py-0.5 font-mono font-semibold tracking-wider text-cyan-300 border border-slate-700/80">
                                                                    {move || if show_codes.get() { spectator_code.clone() } else { "••••••••".to_string() }}
                                                                </code>
                                                                <button
                                                                    type="button"
                                                                    class="btn-ghost py-0.5 text-xs"
                                                                    on:click=move |_| show_codes.update(|v| *v = !*v)
                                                                >
                                                                    {move || if show_codes.get() { "Hide Codes" } else { "Reveal Codes" }}
                                                                </button>
                                                                <A
                                                                    href=spectate_href
                                                                    attr:class="text-cyan-400 hover:text-cyan-300 underline"
                                                                >
                                                                    "Open Spectator View ↗"
                                                                </A>
                                                                <button
                                                                    type="button"
                                                                    disabled=rotate_spectator.pending()
                                                                    class="btn-ghost py-0.5 text-xs"
                                                                    on:click=move |_| {
                                                                        rotate_spectator.dispatch(AdminRotateSpectatorCode {
                                                                            game_id: id,
                                                                        });
                                                                    }
                                                                >
                                                                    {move || {
                                                                        if rotate_spectator.pending().get() {
                                                                            "Rotating..."
                                                                        } else {
                                                                            "Rotate Code"
                                                                        }
                                                                    }}
                                                                </button>
                                                            </div>
                                                            <div class="flex flex-wrap items-center gap-2">
                                                                <span class="meta-text">"NFC claim code:"</span>
                                                                <code class="rounded bg-slate-900 px-2 py-0.5 font-mono font-semibold tracking-wider text-amber-300 border border-slate-700/80">
                                                                    {move || if show_codes.get() { claim_code.clone() } else { "••••••••••".to_string() }}
                                                                </code>
                                                                <A
                                                                    href=claim_href
                                                                    attr:class="text-amber-300 hover:text-amber-200 underline"
                                                                >
                                                                    "Test Claim Link ↗"
                                                                </A>
                                                                <button
                                                                    type="button"
                                                                    disabled=rotate_claim.pending()
                                                                    class="btn-ghost py-0.5 text-xs"
                                                                    on:click=move |_| {
                                                                        rotate_claim.dispatch(AdminRotateClaimCode {
                                                                            game_id: id,
                                                                        });
                                                                    }
                                                                >
                                                                    {move || {
                                                                        if rotate_claim.pending().get() {
                                                                            "Syncing..."
                                                                        } else {
                                                                            "Rotate & Sync NFC"
                                                                        }
                                                                    }}
                                                                </button>
                                                            </div>
                                                        </div>
                                                    }
                                                }
                                            </div>

                                            {move || match start_game.value().get() {
                                                Some(Err(e)) => {
                                                    view! { <div class="alert-error">{format!("{e}")}</div> }
                                                        .into_any()
                                                }
                                                _ => ().into_any(),
                                            }}
                                            {move || match pause_game.value().get() {
                                                Some(Err(e)) => {
                                                    view! { <div class="alert-error">{format!("{e}")}</div> }
                                                        .into_any()
                                                }
                                                _ => ().into_any(),
                                            }}
                                            {move || match resume_game.value().get() {
                                                Some(Err(e)) => {
                                                    view! { <div class="alert-error">{format!("{e}")}</div> }
                                                        .into_any()
                                                }
                                                _ => ().into_any(),
                                            }}
                                            {move || match complete_game.value().get() {
                                                Some(Err(e)) => {
                                                    view! { <div class="alert-error">{format!("{e}")}</div> }
                                                        .into_any()
                                                }
                                                _ => ().into_any(),
                                            }}

                                            <div class="card-footer">
                                                {match status {
                                                    GameStatus::Setup => view! {
                                                        <button
                                                            type="button"
                                                            disabled=move || !is_active || start_game.pending().get()
                                                            class="btn-success"
                                                            title=if is_active {
                                                                "Start game and pick initial Hunted team"
                                                            } else {
                                                                "Set this game active before starting"
                                                            }
                                                            on:click=move |_| {
                                                                start_game.dispatch(AdminStartGame { game_id: id });
                                                            }
                                                        >
                                                            {move || {
                                                                if start_game.pending().get() {
                                                                    "Starting..."
                                                                } else {
                                                                    "Start Game"
                                                                }
                                                            }}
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
                                                            {move || {
                                                                if pause_game.pending().get() {
                                                                    "Pausing..."
                                                                } else {
                                                                    "Pause Game"
                                                                }
                                                            }}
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
                                                            {move || {
                                                                if resume_game.pending().get() {
                                                                    "Resuming..."
                                                                } else {
                                                                    "Resume Game"
                                                                }
                                                            }}
                                                        </button>
                                                    }
                                                        .into_any(),
                                                    GameStatus::Completed => ().into_any(),
                                                }}

                                                {matches!(status, GameStatus::Running | GameStatus::Paused).then(|| {
                                                    move || {
                                                        if confirming_end.get() {
                                                            view! {
                                                                <button
                                                                    type="button"
                                                                    class="btn-ghost"
                                                                    on:click=move |_| confirming_end.set(false)
                                                                >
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
                                                                <button
                                                                    type="button"
                                                                    class="btn-danger-ghost"
                                                                    on:click=move |_| confirming_end.set(true)
                                                                >
                                                                    "End Game"
                                                                </button>
                                                            }
                                                                .into_any()
                                                        }
                                                    }
                                                })}

                                                {if is_active {
                                                    view! {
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
                                                    }
                                                        .into_any()
                                                } else {
                                                    view! {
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
                                                        .into_any()
                                                }}

                                                <div class="ml-auto flex items-center gap-2">
                                                    {move || {
                                                        if confirming_delete.get() {
                                                            view! {
                                                                <button
                                                                    type="button"
                                                                    class="btn-ghost"
                                                                    on:click=move |_| confirming_delete.set(false)
                                                                >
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
                                                                <button
                                                                    type="button"
                                                                    class="btn-danger-ghost"
                                                                    on:click=move |_| confirming_delete.set(true)
                                                                >
                                                                    "Delete Game"
                                                                </button>
                                                            }
                                                                .into_any()
                                                        }
                                                    }}
                                                </div>
                                            </div>
                                        </section>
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
                <AdminGamePanels state=state />
            </Transition>
        </div>
    }
}

#[component]
fn AdminGamePanels(state: Resource<Result<AdminGameState, ServerFnError>>) -> impl IntoView {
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
        {move || panels.get().map(|(id, setup, rule, limit)| view! {
            <div class="space-y-6">
                {(!setup).then(|| {
                    let game = games.get(id, Viewer::Admin);
                    view! {
                        <ScoreboardUI game=game my_team_id=None />
                        <AdminReviewPanel game=game />
                        <AdminHandsPanel game=game />
                        <GameLogUI game=game />
                    }
                })}
                {move || settings.get().map(|(id, setup, settings)| view! {
                    <AdminGameSettingsPanel game_id=id setup=setup settings=settings />
                })}
                <AdminGamePacksPanel game_id=id setup=setup refreshable=refreshable />
                <AdminTeamAllocationUI game_id=id setup=setup alloc_rule=rule max_teams=limit />
            </div>
        })}
    }
}
