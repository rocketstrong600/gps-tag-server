pub mod auth;
pub mod lobby;

use leptos::prelude::*;
use leptos_router::components::A;

use crate::{
    api::{
        auth::{ChangeNumber, ConfirmPlayerPhone, CreatePlayer, PlayerLogin, PlayerLogout},
        games::get_session_state,
        ledger::ClaimBoxWithCode,
    },
    models::{GameSession, GameStatus, Player, SessionState},
    ui::{
        events::use_live_events,
        game_log::GameLogUI,
        player::{
            auth::{LoggedOutUI, PhoneConfirmUI},
            lobby::GameSetupUI,
        },
        scoreboard::ScoreboardUI,
        swipe_tabs::{SwipeTabPane, SwipeTabs, SwipeTabsNavPosition},
        GameStatusBadge, LiveIndicator, PlayerHeader,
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

    // Re-open SSE with updated player_session cookie after auth transitions.
    Effect::new(move |_| {
        let auth_changes = login.version().get() + signup.version().get() + logout.version().get();
        if auth_changes > 0 {
            live.reconnect();
        }
    });

    let state = Resource::new(
        move || {
            (
                login.version().get(),
                signup.version().get(),
                logout.version().get(),
                confirm_phone.version().get(),
                change_num.version().get(),
                live.game_tick.get(),
            )
        },
        |_| get_session_state(),
    );

    view! {
        <div class="page-narrow">
            <Transition fallback=|| {
                view! { <p class="loading-text">"Loading..."</p> }
            }>
                {move || {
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
                }}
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
                    <div class="flex items-center justify-between gap-2">
                        <p class="eyebrow">"GPS Tag"</p>
                        <LiveIndicator />
                    </div>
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
) -> impl IntoView {
    let claim_box = ServerAction::<ClaimBoxWithCode>::new();
    let claim_pending = claim_box.pending();

    let game_id = game.id;
    let is_paused = game.status == GameStatus::Paused;
    let my_team_id = player.team_id;
    let unassigned = my_team_id.is_none();
    let is_hunted = my_team_id.is_some() && my_team_id == game.hunted_team_id;

    let role_card = if unassigned {
        view! {
            <div class="alert-info">
                "You aren't assigned to a team yet. Contact the Gamemaster."
            </div>
        }
        .into_any()
    } else if is_hunted {
        view! {
            <section class="card-hunted space-y-2">
                <div class="flex items-center justify-between gap-2">
                    <p class="eyebrow text-amber-400">"Your Role"</p>
                    <span class="badge-amber">
                        <span class="status-dot-amber animate-pulse"></span>
                        "Hunted"
                    </span>
                </div>
                <h2 class="section-title">"You hold The Box"</h2>
                <p class="section-subtitle">
                    "Stay hidden and keep moving — every second you hold the box counts toward your score."
                </p>
            </section>
        }
        .into_any()
    } else {
        view! {
            <section class="card-hunter space-y-4">
                <div class="space-y-1">
                    <div class="flex items-center justify-between gap-2">
                        <p class="eyebrow">"Your Role"</p>
                        <span class="badge-cyan">"Hunter"</span>
                    </div>
                    <h2 class="section-title">"Track down The Box"</h2>
                    <p class="section-subtitle">
                        "Complete challenges, use intel power-ups, and tag the Hunted to claim the box."
                    </p>
                </div>

                {move || match claim_box.value().get() {
                    Some(Ok(team)) => view! {
                        <div class="alert-success">{format!("Box claimed for {team}!")}</div>
                    }
                    .into_any(),
                    Some(Err(e)) => {
                        view! { <div class="alert-error">{format!("{e}")}</div> }.into_any()
                    }
                    None => ().into_any(),
                }}

                <div class="rounded-lg border border-slate-800/80 bg-slate-950/60 p-3 space-y-3">
                    <p class="meta-text">
                        "Tap your phone to The Box's NFC tag to claim it, or enter the rolling claim code below:"
                    </p>
                    <ActionForm action=claim_box attr:class="flex items-center gap-2">
                        <input
                            type="text"
                            name="code"
                            required
                            autocomplete="off"
                            disabled=is_paused
                            placeholder="Rolling NFC code"
                            class="input font-mono uppercase tracking-wider"
                        />
                        <button
                            type="submit"
                            disabled=move || is_paused || claim_pending.get()
                            class="btn-primary w-auto shrink-0"
                        >
                            {move || {
                                if is_paused {
                                    "Paused"
                                } else if claim_pending.get() {
                                    "Claiming..."
                                } else {
                                    "Claim"
                                }
                            }}
                        </button>
                    </ActionForm>
                </div>
            </section>
        }
        .into_any()
    };

    let shop_pane = view! {
        <section class="card space-y-3">
            <div class="flex items-center justify-between gap-2">
                <div>
                    <p class="eyebrow">"Swipe Left · Economy"</p>
                    <h2 class="mt-0.5 section-title">"Curse & Power-Up Shop"</h2>
                </div>
                <span class="badge-muted">"Coming in M5"</span>
            </div>
            <p class="section-subtitle">
                "Spend team cash on intel power-ups or gamble in the Risky Curse Shop (higher spend shifts rarity up while raising self-curse backfire risk)."
            </p>
        </section>
    }
    .into_any();

    let status_pane = view! {
        <div class="space-y-5">
            {role_card}
            <ScoreboardUI game_id=game_id my_team_id=my_team_id allow_admin_handoff=false />
        </div>
    }
    .into_any();

    let hand_and_feed_pane = view! {
        <div class="space-y-5">
            <section class="card space-y-3">
                <div class="flex items-center justify-between gap-2">
                    <div>
                        <p class="eyebrow">"Swipe Right · Inventory"</p>
                        <h2 class="mt-0.5 section-title">"Card Hand & Challenges"</h2>
                    </div>
                    <span class="badge-muted">"Coming in M4 / M5"</span>
                </div>
                <p class="section-subtitle">
                    "Your challenge hand, active mandatory post-tag challenge lock, and held curses / power-ups will live here."
                </p>
            </section>
            <GameLogUI game_id=game_id is_admin=false />
        </div>
    }
    .into_any();

    let panes = vec![
        SwipeTabPane::new("shop", "Shop", shop_pane),
        SwipeTabPane::new("status", "Status", status_pane),
        SwipeTabPane::new("hand", "Hand & Feed", hand_and_feed_pane),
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
                initial_index=1
                nav_position=SwipeTabsNavPosition::BottomFixed
            />
        </div>
    }
}

#[component]
fn GameCompletedUI(
    game: GameSession,
    player: Option<Player>,
    logout: ServerAction<PlayerLogout>,
) -> impl IntoView {
    let game_id = game.id;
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

            <ScoreboardUI game_id=game_id my_team_id=my_team_id allow_admin_handoff=false />
            <GameLogUI game_id=game_id is_admin=false />
        </div>
    }
}
