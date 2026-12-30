use std::collections::HashMap;

use card_studio::gps::Position;
use leptos::prelude::*;
use leptos_router::{
    components::A,
    hooks::{use_navigate, use_params_map},
};

use crate::{
    api::spectator::{
        get_spectator_boxes, get_spectator_roster, get_spectator_state, SpectatorJoin,
        SpectatorLeave,
    },
    models::{GameStatus, SpectatorBoxInfo, SpectatorState},
    ui::{
        admin::{boxes::describe_event, controls::plural},
        alert, error_note, failure,
        events::{use_live_events, Feed, FlowFeed},
        game_log::GameLogUI,
        live_game::{same_game_page, LiveGame, LiveGames, Viewer},
        map::{SectorMap, Spot},
        scoreboard::ScoreboardUI,
        teams::TeamMembers,
        GameStatusBadge,
    },
};

#[component]
pub fn SpectatorPage() -> impl IntoView {
    let params = use_params_map();
    let url_code = move || params.read().get("code");

    let join = ServerAction::<SpectatorJoin>::new();
    let leave = ServerAction::<SpectatorLeave>::new();
    let live = use_live_events();
    let navigate = use_navigate();

    let nav_join = navigate.clone();
    Effect::new(move |_| {
        if let Some(Ok(code)) = join.value().get() {
            live.reconnect();
            nav_join(&format!("/spectate/{code}"), Default::default());
        }
    });

    let nav_leave = navigate.clone();
    Effect::new(move |_| {
        if matches!(leave.value().get(), Some(Ok(()))) {
            live.reconnect();
            nav_leave("/spectate", Default::default());
        }
    });

    let games = LiveGames::for_page();

    // Only tracks auth & game lifecycle transitions — box telemetry and roster updates
    // live in their own child resources so 5 s telemetry ticks never remount the page.
    let state = Resource::new(
        move || {
            (
                url_code(),
                join.version().get(),
                leave.version().get(),
                live.version(FlowFeed::Spectator),
            )
        },
        |(code, ..)| get_spectator_state(code),
    );

    // Reconnect SSE whenever the authorized spectator code switches to a different game
    // (avoiding an unnecessary drop+reconnect on initial load when the cookie was already set).
    let last_auth_code = RwSignal::new(Option::<String>::None);
    Effect::new(move |_| {
        if let Some(Ok(SpectatorState::Authorized { code, .. })) = state.get() {
            let prev = last_auth_code.get_untracked();
            if prev.as_deref() != Some(code.as_str()) {
                last_auth_code.set(Some(code));
                if prev.is_some() {
                    live.reconnect();
                }
            }
        }
    });

    view! {
        <div class="page-wide">
            <Transition fallback=|| view! { <p class="loading-text">"Loading spectator view…"</p> }>
                {
                    // Register the resource read inside the transition during SSR.
                    let state = Memo::new_with_compare(
                        move |_| state.get(),
                        |previous, current| match (previous, current) {
                            (
                                Some(Some(Ok(SpectatorState::Authorized {
                                    game: a,
                                    code: left,
                                }))),
                                Some(Some(Ok(SpectatorState::Authorized {
                                    game: b,
                                    code: right,
                                }))),
                            ) => left != right || !same_game_page(a, b),
                            _ => previous != current,
                        },
                    );


                    move || {
                        state.get().map(|res| match res {
                            Ok(SpectatorState::NeedCode) => view! {
                                <SpectatorCodeCard join=join invalid=false />
                            }
                            .into_any(),
                            Ok(SpectatorState::InvalidCode) => view! {
                                <SpectatorCodeCard join=join invalid=true />
                            }
                            .into_any(),
                            Ok(SpectatorState::Authorized { game, code }) => {
                                let game_id = game.id;
                                let status = game.status;
                                let is_active = game.is_active;
                                let live_game = (status != GameStatus::Setup)
                                    .then(|| games.get(game_id, Viewer::Spectator(code.clone())));
                                let box_code = code.clone();
                                let roster_code = code.clone();

                                view! {
                                    <div class="space-y-6">
                                        <header class="page-header">
                                            <div class="min-w-0 space-y-1">
                                                <div class="flex flex-wrap items-center gap-2">
                                                    <h1 class="truncate section-title">{game.game_name}</h1>
                                                    <GameStatusBadge status=status />
                                                    <span class="badge-cyan">"Spectator"</span>
                                                </div>
                                            </div>
                                            <ActionForm action=leave attr:class="shrink-0">
                                                <button type="submit" disabled=leave.pending() class="btn-ghost">
                                                    "Leave"
                                                </button>
                                            </ActionForm>
                                        </header>

                                        {(status == GameStatus::Setup).then(|| view! {
                                            <div class="alert-info">
                                                "Game is currently in Setup — teams are forming. The scoreboard will start live once the Gamemaster launches the game."
                                            </div>
                                        })}

                                        {(status == GameStatus::Paused).then(|| view! {
                                            <div class="alert-warning">
                                                "Game is paused — timers are frozen until resumed."
                                            </div>
                                        })}

                                        {live_game.map(|game| view! { <SpectatorScoreboard game=game code=code.clone() /> })}

                                        // Only while the game is active and under way.
                                        {(is_active && matches!(status, GameStatus::Running | GameStatus::Paused)).then(|| view! {
                                            <SpectatorBoxesCard game_id=game_id code=box_code />
                                        })}

                                        {live_game.map(|game| view! { <GameLogUI game=game /> })}

                                        {live_game.is_none().then(|| view! {
                                            <SpectatorRosterCard game_id=game_id code=roster_code />
                                        })}
                                    </div>
                                }
                                .into_any()
                            }
                            Err(e) => error_note(&e),
                        })
                    }
                }
            </Transition>
        </div>
    }
}

#[component]
fn SpectatorCodeCard(join: ServerAction<SpectatorJoin>, invalid: bool) -> impl IntoView {
    view! {
        <div class="mx-auto max-w-md space-y-6 py-8">
            <div class="text-center space-y-2">
                <p class="eyebrow">"GPS Tag"</p>
                <h1 class="page-title">"Spectator view"</h1>
                <p class="section-subtitle">
                    "Enter the spectator code from the Gamemaster to follow the game live."
                </p>
            </div>

            <section class="card space-y-4">
                {invalid.then(|| view! {
                    {alert("That spectator code is wrong, or the Gamemaster has changed it.")}
                })}

                {failure(join.value())}

                <ActionForm action=join attr:class="space-y-4">
                    <div>
                        <label class="field-label" for="spectator-code">"Spectator code"</label>
                        <input
                            id="spectator-code"
                            type="text"
                            name="code"
                            required
                            autocomplete="off"
                            placeholder="K7M2P9QX"
                            class="input-code uppercase"
                            autocapitalize="characters"
                            spellcheck="false"
                        />
                    </div>
                    <button type="submit" disabled=join.pending() class="btn-primary">
                        {move || if join.pending().get() { "Checking…" } else { "Watch game" }}
                    </button>
                </ActionForm>

                <div class="divider pt-3 text-center">
                    <A href="/" attr:class="btn-ghost text-xs">
                        "Player sign in →"
                    </A>
                </div>
            </section>
        </div>
    }
}

#[component]
fn SpectatorBoxesCard(game_id: i64, code: String) -> impl IntoView {
    let live = use_live_events();
    let boxes = Resource::new(
        move || (game_id, code.clone(), live.version(Feed::Boxes)),
        |(gid, c, _)| get_spectator_boxes(gid, Some(c)),
    );
    // One map for as long as there's a place to show, following The Box as
    // each reading comes in.
    let places = Memo::new(move |_| {
        boxes.with(|b| {
            b.iter()
                .flatten()
                .flatten()
                .filter_map(|b| b.fix.as_ref())
                .map(|f| {
                    Spot::from(Position {
                        lat: f.latitude,
                        lon: f.longitude,
                        accuracy_m: f.accuracy_m.unwrap_or(0.0).into(),
                    })
                })
                .collect::<Vec<_>>()
        })
    });

    view! {
        <section class="card space-y-4">
            <h2 class="section-title">"The Box"</h2>

            <Transition fallback=|| view! { <p class="loading-text">"Looking for The Box…"</p> }>
                <Show when=move || places.with(|p| !p.is_empty())>
                    <SectorMap sectors=Vec::new() spots=places />
                </Show>
                {move || {
                    boxes.get().map(|res| match res {
                        Ok(list) if list.is_empty() => view! {
                            <p class="empty-state">"The Box isn't connected yet."</p>
                        }
                        .into_any(),
                        Ok(list) => {
                            let several = list.len() > 1;
                            list.into_iter()
                                .map(|b| view! { <SpectatorBox state=b named=several /> })
                                .collect_view()
                                .into_any()
                        }
                        Err(e) => error_note(&e),
                    })
                }}
            </Transition>
        </section>
    }
}

/// What a Box is up to, under the map.
#[component]
fn SpectatorBox(
    state: SpectatorBoxInfo,
    /// Say which Box it is: only worth it when there's more than one.
    named: bool,
) -> impl IntoView {
    let curses = state.active_curse_ids.len();
    let speed = state.fix.as_ref().and_then(|f| f.speed_mps).map(|s| format!("{:.0} km/h", s * 3.6));
    let place = match (&state.fix, speed) {
        (Some(_), Some(speed)) => format!("Moving at {speed}"),
        (Some(_), None) => String::new(),
        (None, _) => "Waiting for its location…".to_string(),
    };
    view! {
        <div class="space-y-3">
            <div class="flex flex-wrap items-center gap-2">
                {named.then(|| view! { <span class="font-mono text-sm font-semibold text-slate-100">{state.box_id}</span> })}
                {if state.online {
                    view! { <span class="badge-emerald"><span class="status-dot-emerald animate-pulse"></span>"Online"</span> }.into_any()
                } else {
                    view! { <span class="badge-rose"><span class="status-dot-rose"></span>"Offline"</span> }.into_any()
                }}
                {state.ribbon_pulled.then(|| view! { <span class="badge-amber">"Pin 3 pulled: it mustn't move"</span> })}
                {(curses > 0).then(|| view! { <span class="badge-amber">{plural(curses, "active curse", "active curses")}</span> })}
                <span class="meta-text">{place}</span>
            </div>
            {(!state.recent_events.is_empty()).then(|| view! {
                <div class="divider pt-2 space-y-1">
                    <p class="field-label">"Recent events"</p>
                    {state.recent_events
                        .into_iter()
                        .take(5)
                        .map(|ev| view! { <p class="text-xs text-slate-300">{describe_event(&ev.event)}</p> })
                        .collect_view()}
                </div>
            })}
        </div>
    }
}

/// The scoreboard with each team's players, so the teams are listed once.
#[component]
fn SpectatorScoreboard(game: LiveGame, code: String) -> impl IntoView {
    let game_id = game.id;
    let live = use_live_events();
    let roster = Resource::new(
        move || (code.clone(), live.version(FlowFeed::Roster(game_id))),
        move |(code, _)| get_spectator_roster(game_id, Some(code)),
    );
    // Derived rather than a memo, so the scoreboard's transition waits for it.
    let players = Signal::derive(move || {
        let mut teams = HashMap::<i64, Vec<String>>::new();
        if let Some(Ok(roster)) = roster.get() {
            for player in roster.players {
                if let Some(team) = player.team_id {
                    teams.entry(team).or_default().push(player.player_name);
                }
            }
        }
        teams
    });
    view! { <ScoreboardUI game=game my_team_id=None players=players /> }
}

#[component]
fn SpectatorRosterCard(game_id: i64, code: String) -> impl IntoView {
    let live = use_live_events();
    let roster = Resource::new(
        move || (game_id, code.clone(), live.version(FlowFeed::Roster(game_id))),
        |(gid, c, _)| get_spectator_roster(gid, Some(c)),
    );

    view! {
        <section class="card space-y-4">
            <h2 class="section-title">"Teams"</h2>

            <Transition fallback=|| view! { <p class="loading-text">"Loading teams…"</p> }>
                {move || {
                    roster.get().map(|res| match res {
                        Ok(roster) => {
                            let unassigned: Vec<_> = roster
                                .players
                                .iter()
                                .filter(|p| p.team_id.is_none())
                                .cloned()
                                .collect();

                            view! {
                                <div class="space-y-4">
                                    <p class="meta-text">
                                        {format!(
                                            "{} teams · {} players",
                                            roster.teams.len(),
                                            roster.players.len()
                                        )}
                                    </p>

                                    {if roster.teams.is_empty() {
                                        view! { <p class="empty-state">"No teams created yet."</p> }.into_any()
                                    } else {
                                        view! {
                                            <div class="grid gap-3 sm:grid-cols-2">
                                                {roster
                                                    .teams
                                                    .into_iter()
                                                    .map(|team| {
                                                        let members = roster.players.iter()
                                                            .filter(|p| p.team_id == Some(team.id))
                                                            .map(|p| (p.id, p.player_name.clone()))
                                                            .collect();
                                                        view! {
                                                            <div class="panel-row">
                                                                <TeamMembers name=team.team_name members=members />
                                                            </div>
                                                        }
                                                    })
                                                    .collect_view()}
                                            </div>
                                        }
                                        .into_any()
                                    }}

                                    {(!unassigned.is_empty()).then(|| view! {
                                        <div class="divider pt-3 space-y-2">
                                            <p class="field-label">"Unassigned players"</p>
                                            <div class="flex flex-wrap gap-1.5">
                                                {unassigned
                                                    .into_iter()
                                                    .map(|p| view! { <span class="badge-muted">{p.player_name}</span> })
                                                    .collect_view()}
                                            </div>
                                        </div>
                                    })}
                                </div>
                            }
                            .into_any()
                        }
                        Err(e) => error_note(&e),
                    })
                }}
            </Transition>
        </section>
    }
}
