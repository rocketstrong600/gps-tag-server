pub mod auth;
pub mod lobby;

use leptos::prelude::*;
use leptos_router::components::A;

use crate::{
    api::{
        auth::{ChangeNumber, ConfirmPlayerPhone, CreatePlayer, PlayerLogin, PlayerLogout},
        games::get_session_state,
    },
    models::{GameSession, GameStatus, Player, SessionState},
    ui::{
        events::{use_live_events, Feed},
        game_log::{effect_timer, EffectRules, GameLogUI},
        live_game::{same_game_page, LiveGame, Viewer},
        player::{
            auth::{LoggedOutUI, PhoneConfirmUI},
            lobby::GameSetupUI,
        },
        scoreboard::{format_duration, ScoreboardUI},
        swipe_tabs::{SwipeTabPane, SwipeTabs, SwipeTabsNavPosition},
        GameStatusBadge, PlayerHeader,
    },
};

/// Main player home page state machine (`/`).
#[component]
pub fn HomePage() -> impl IntoView {
    let login = ServerAction::<PlayerLogin>::new();
    let signup = ServerAction::<CreatePlayer>::new();
    let logout = ServerAction::<PlayerLogout>::new();
    let confirm_phone = ServerAction::<ConfirmPlayerPhone>::new();
    let change_num = ServerAction::<ChangeNumber>::new();
    let live = use_live_events();
    let active_tab = RwSignal::new(0usize);

    // Re-open SSE with updated player_session cookie after auth transitions.
    live.watch_auth(login.value(), |success| *success);
    live.watch_auth(logout.value(), |_| true);
    live.watch_auth(signup.value(), |_| true);

    let state = Resource::new(
        move || {
            (
                login.version().get(),
                signup.version().get(),
                logout.version().get(),
                confirm_phone.version().get(),
                change_num.version().get(),
                live.version(Feed::Session),
            )
        },
        |_| get_session_state(),
    );

    view! {
        <div class="page-narrow">
            <Transition fallback=|| {
                view! { <p class="loading-text">"Loading..."</p> }
            }>
                {
                    // Register the resource read inside the transition during SSR.
                    let state = Memo::new_with_compare(
                        move |_| state.get(),
                        |previous, current| match (previous, current) {
                            (
                                Some(Some(Ok(SessionState::GameRunning {
                                    game: a,
                                    player: left,
                                }))),
                                Some(Some(Ok(SessionState::GameRunning {
                                    game: b,
                                    player: right,
                                }))),
                            ) => left != right || !same_game_page(a, b),
                            _ => previous != current,
                        },
                    );


                    move || {
                        state
                            .get()
                            .map(|res| match res {
                                Ok(SessionState::NoActiveGame) => {
                                    view! { <NoActiveGameUI /> }.into_any()
                                }
                                Ok(SessionState::LoggedOut { game }) => {
                                    view! { <LoggedOutUI game=game login=login signup=signup /> }
                                        .into_any()
                                }
                                Ok(SessionState::PhoneConfirm { game, player }) => {
                                    view! {
                                        <PhoneConfirmUI
                                            game=game
                                            player=player
                                            confirm_phone=confirm_phone
                                            change_num=change_num
                                            logout=logout
                                        />
                                    }
                                        .into_any()
                                }
                                Ok(SessionState::GameSetup { game, player }) => {
                                    view! {
                                        <GameSetupUI
                                            game=game
                                            player=player
                                            logout=logout
                                        />
                                    }
                                        .into_any()
                                }
                                Ok(SessionState::GameRunning { game, player }) => {
                                    view! {
                                        <GameRunningUI
                                            game=game
                                            player=player
                                            logout=logout
                                            active_tab=active_tab
                                        />
                                    }
                                        .into_any()
                                }
                                Ok(SessionState::GameCompleted { game, player }) => {
                                    view! {
                                        <GameCompletedUI game=game player=player logout=logout />
                                    }
                                        .into_any()
                                }
                                Err(e) => {
                                    view! { <div class="alert-error">{format!("Error: {e}")}</div> }
                                        .into_any()
                                }
                            })
                    }
                }
            </Transition>
        </div>
    }
}

#[component]
fn NoActiveGameUI() -> impl IntoView {
    view! {
        <div class="pt-12">
            <section class="card space-y-5">
                <div class="space-y-1">
                    <p class="eyebrow">"GPS Tag"</p>
                    <h1 class="page-title">"No Active Game"</h1>
                    <p class="section-subtitle">
                        "There isn't an active game right now. This page will update automatically once the Gamemaster opens a session."
                    </p>
                </div>

                <div class="card-footer justify-end">
                    <A href="/admin" attr:class="btn-ghost">
                        "Gamemaster →"
                    </A>
                </div>
            </section>
        </div>
    }
}

#[component]
fn GameRunningUI(
    game: GameSession,
    player: Player,
    logout: ServerAction<PlayerLogout>,
    active_tab: RwSignal<usize>,
) -> impl IntoView {
    let live = LiveGame::new(game.id, Viewer::Player);
    let is_paused = game.status == GameStatus::Paused;
    let my_team_id = player.team_id;

    let active_effects_banner = view! {
        <Transition fallback=|| ()>
            {move || {
                let Some(Ok(log)) = live.log.get() else { return None };
                let snapshot_now = log.server_now;
                let effs: Vec<_> = log.active_effects.into_iter()
                    .filter(|eff| my_team_id.is_some() && eff.target_team_id == my_team_id)
                    .collect();
                (!effs.is_empty()).then(|| {
                    view! {
                        <section class="card-curse space-y-2.5">
                            <div class="flex items-center justify-between gap-2">
                                <p class="eyebrow text-violet-300">"Active on Your Team"</p>
                                <span class="badge-rose">{format!("{} active", effs.len())}</span>
                            </div>
                            <div class="space-y-2">
                                {effs
                                    .into_iter()
                                    .map(|eff| {
                                        let rem = move || effect_timer(
                                            eff.remaining_secs,
                                            eff.started_at,
                                            live.now.get().max(snapshot_now),
                                        );
                                        view! {
                                            <div class="flex items-center justify-between gap-2 rounded-lg border border-violet-500/30 bg-slate-950/70 px-3 py-2">
                                                <div class="min-w-0">
                                                    <p class="font-semibold text-slate-100">{eff.label}</p>
                                                    <EffectRules instructions=eff.instructions consequence=eff.consequence />
                                                </div>
                                                <span class="timer text-sm text-amber-300 shrink-0">{rem}</span>
                                            </div>
                                        }
                                    })
                                    .collect_view()}
                            </div>
                        </section>
                    }
                })
            }}
        </Transition>
    };

    let status_pane = view! {
        <div class="space-y-5">
            <PlayerStatus game=live team_id=my_team_id />
            {active_effects_banner}
            <ScoreboardUI game=live my_team_id=my_team_id />
        </div>
    }
    .into_any();

    let feed = view! { <GameLogUI game=live /> }.into_any();
    let panes = vec![
        SwipeTabPane::new("status", "Status", status_pane),
        SwipeTabPane::new("feed", "Feed", feed),
    ];

    view! {
        <div class="space-y-4">
            <PlayerHeader game=game player=player logout=logout />

            <Show when=move || is_paused>
                <div class="alert-warning">
                    "Game Paused — hold timers are frozen and actions are disabled until the Gamemaster resumes."
                </div>
            </Show>

            <SwipeTabs
                panes=panes
                active_index=Some(active_tab)
                nav_position=SwipeTabsNavPosition::BottomFixed
            />
        </div>
    }
}

#[component]
fn PlayerStatus(game: LiveGame, team_id: Option<i64>) -> impl IntoView {
    view! {
        <Transition fallback=|| view! { <p class="loading-text">"Checking the holder…"</p> }>
            {move || game.scores.get().map(|result| {
                let Ok(scores) = result else {
                    return view! { <p class="alert-warning">"Could not confirm who holds The Box."</p> }.into_any();
                };
                let Some(me) = scores.teams.iter().find(|t| Some(t.team_id) == team_id) else {
                    return view! { <p class="alert-info">"Ask the Gamemaster to assign you to a team."</p> }.into_any();
                };
                let hunted = me.is_hunted;
                let paused = scores.status == GameStatus::Paused;
                let holder = scores.teams.iter().find(|t| t.is_hunted).map(|t| t.team_name.clone());
                let title = if hunted {
                    "You hold The Box".to_string()
                } else {
                    holder.map(|name| format!("{name} holds The Box")).unwrap_or_else(|| "Track down The Box".into())
                };
                let my_score = me.clone();
                let remaining = move || {
                    let elapsed = if paused { 0 } else { (game.now.get() - scores.server_now).max(0) };
                    (scores.immunity_remaining_secs - elapsed).max(0)
                };
                view! {
                    <section class=if hunted { "card-hunted space-y-3" } else { "card-hunter space-y-3" }>
                        <div class="flex flex-wrap items-center justify-between gap-2">
                            <span class=if hunted { "badge-amber" } else { "badge-cyan" }>
                                {if hunted { "Hunted" } else { "Hunter" }}
                            </span>
                            <span class="inline-flex items-center gap-1.5 text-sm font-mono text-slate-200">
                                <svg aria-hidden="true" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
                                    <circle cx="12" cy="12" r="9" />
                                    <path d="M12 6v6l4 2" />
                                </svg>
                                <span class="sr-only">"Your time"</span>
                                {move || format_duration(my_score.total_secs(game.now.get().max(scores.server_now)))}
                                {me.cash.map(|cash| format!(" · ${cash}"))}
                            </span>
                        </div>
                        <h2 class="section-title flex items-center gap-2">
                            <svg aria-hidden="true" class="shrink-0" width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linejoin="round">
                                <path d="M12 2 2.5 7v10L12 22l9.5-5V7L12 2Zm0 10L2.5 7m9.5 5 9.5-5M12 12v10M7.25 4.5l9.5 5" />
                            </svg>
                            <span class="min-w-0 wrap-anywhere">{title}</span>
                        </h2>
                        <p class=move || { if remaining() > 0 || paused { "font-semibold text-amber-300" } else { "font-semibold text-emerald-300" } }>
                            <Show when=move || { remaining() > 0 }>
                                <svg aria-hidden="true" class="inline-block mr-1" width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
                                    <path d="M12 2 3.5 5v6c0 5 4.5 9 8.5 11 4-2 8.5-6 8.5-11V5L12 2Z" />
                                </svg>
                            </Show>
                            {move || match (remaining(), paused) {
                                (0, true) => "Claims paused".into(),
                                (0, false) => "Open to claims".into(),
                                (n, true) => format!("Tag immunity paused · {}", format_duration(n)),
                                (n, false) => format!("Tag immunity · {}", format_duration(n)),
                            }}
                        </p>
                        {(!paused).then(|| view! {
                            <p class="section-subtitle">
                                {if hunted {
                                    "When tagged, stay still until the claim succeeds. Hand over The Box and reset the pin."
                                } else {
                                    "Pull the ribbon, tap the NFC tag and press Confirm Claim. After confirmation, take The Box and put the pin back in."
                                }}
                            </p>
                        })}
                    </section>
                }.into_any()
            })}
        </Transition>
    }
}

#[component]
fn GameCompletedUI(
    game: GameSession,
    player: Option<Player>,
    logout: ServerAction<PlayerLogout>,
) -> impl IntoView {
    let live = LiveGame::new(game.id, Viewer::Player);
    let my_team_id = player.as_ref().and_then(|p| p.team_id);

    view! {
        <div class="space-y-6">
            {match player {
                Some(player) => {
                    view! { <PlayerHeader game=game player=player logout=logout /> }.into_any()
                }
                None => view! {
                    <header class="page-header">
                        <div class="min-w-0">
                            <p class="eyebrow">"GPS Tag"</p>
                            <h1 class="truncate page-title">{game.game_name}</h1>
                        </div>
                        <GameStatusBadge status=game.status />
                    </header>
                }
                    .into_any(),
            }}

            <section class="card space-y-2">
                <p class="eyebrow">"Final Results"</p>
                <h2 class="section-title">"Game Completed"</h2>
                <p class="section-subtitle">
                    "Final hold times and box handoff ledger."
                </p>
            </section>

            <ScoreboardUI game=live my_team_id=my_team_id />
            <GameLogUI game=live />
        </div>
    }
}
