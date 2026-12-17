use box_proto::BoxEvent;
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
    models::{GameStatus, SpectatorState},
    ui::{
        events::use_live_events,
        game_log::GameLogUI,
        scoreboard::ScoreboardUI,
        GameStatusBadge, LiveIndicator,
    },
};

fn format_public_box_event(ev: &BoxEvent) -> String {
    match ev {
        BoxEvent::CurseArmed { curse_id } => format!("Curse #{curse_id} armed"),
        BoxEvent::CurseViolation {
            curse_id,
            accel_mg,
            speed_mps,
            ..
        } => {
            if let Some(a) = accel_mg {
                format!("Curse #{curse_id} violated ({a} mg)")
            } else if let Some(s) = speed_mps {
                format!("Curse #{curse_id} speed violation ({s:.1} m/s)")
            } else {
                format!("Curse #{curse_id} violated")
            }
        }
        BoxEvent::CurseFinished {
            curse_id,
            violation_count,
        } => format!("Curse #{curse_id} finished ({violation_count} violations)"),
        BoxEvent::RibbonLockChanged { pulled } => {
            if *pulled {
                "Pin pulled — Do Not Move active".to_string()
            } else {
                "Pin reinserted — Do Not Move cleared".to_string()
            }
        }
        BoxEvent::RibbonViolation { accel_mg, gyro_dps } => {
            format!("Box moved while pin pulled ({accel_mg} mg, {gyro_dps} dps)")
        }
        BoxEvent::NfcWritten { .. } => "Box NFC tag updated".to_string(),
        BoxEvent::SmsReceived { .. } => "Box event".to_string(),
    }
}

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

    // Only tracks auth & game lifecycle transitions — box telemetry and roster updates
    // live in their own child resources so 5 s telemetry ticks never remount the page.
    let state = Resource::new(
        move || {
            (
                url_code(),
                join.version().get(),
                leave.version().get(),
                live.game_tick.get(),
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
            <Transition fallback=|| view! { <p class="loading-text">"Loading spectator view..."</p> }>
                {move || {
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
                            let hunted_team_id = game.hunted_team_id;
                            let is_active = game.is_active;
                            let sb_code = code.clone();
                            let log_code = code.clone();
                            let box_code = code.clone();
                            let roster_code = code;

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
                                        <div class="flex items-center gap-2 shrink-0">
                                            <LiveIndicator />
                                            <ActionForm action=leave>
                                                <button
                                                    type="submit"
                                                    disabled=leave.pending()
                                                    class="btn-ghost"
                                                >
                                                    "Leave"
                                                </button>
                                            </ActionForm>
                                        </div>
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

                                    {(status != GameStatus::Setup).then(|| view! {
                                        <ScoreboardUI
                                            game_id=game_id
                                            my_team_id=None
                                            allow_admin_handoff=false
                                            spectator_code=sb_code
                                        />
                                    })}

                                    // Show Live Box telemetry right under Scoreboard (U3), only while active & live (S2).
                                    {(is_active && matches!(status, GameStatus::Running | GameStatus::Paused)).then(|| view! {
                                        <SpectatorBoxesCard game_id=game_id code=box_code />
                                    })}

                                    {(status != GameStatus::Setup).then(|| view! {
                                        <GameLogUI
                                            game_id=game_id
                                            is_admin=false
                                            spectator_code=log_code
                                        />
                                    })}

                                    <SpectatorRosterCard
                                        game_id=game_id
                                        code=roster_code
                                        hunted_team_id=hunted_team_id
                                        status=status
                                    />
                                </div>
                            }
                            .into_any()
                        }
                        Err(e) => view! {
                            <div class="alert-error">{format!("Could not load spectator view: {e}")}</div>
                        }
                        .into_any(),
                    })
                }}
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
                <h1 class="page-title">"Spectator View"</h1>
                <p class="section-subtitle">
                    "Enter the spectator code from the Gamemaster to follow the game live."
                </p>
            </div>

            <section class="card space-y-4">
                {invalid.then(|| view! {
                    <div class="alert-error">
                        "That spectator code is invalid or was rotated by the Gamemaster."
                    </div>
                })}

                {move || match join.value().get() {
                    Some(Err(e)) => view! { <div class="alert-error">{format!("{e}")}</div> }.into_any(),
                    _ => ().into_any(),
                }}

                <ActionForm action=join attr:class="space-y-4">
                    <div>
                        <label class="field-label" for="spectator-code">"Spectator Code"</label>
                        <input
                            id="spectator-code"
                            type="text"
                            name="code"
                            required
                            autocomplete="off"
                            placeholder="e.g. K7M2P9QX"
                            class="field-input font-mono uppercase tracking-widest"
                        />
                    </div>
                    <button type="submit" disabled=join.pending() class="btn-primary">
                        {move || if join.pending().get() { "Checking..." } else { "Watch Game" }}
                    </button>
                </ActionForm>

                <div class="divider pt-3 text-center">
                    <A href="/" attr:class="btn-ghost text-xs">
                        "Are you a player? Go to Player Login →"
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
        move || (game_id, code.clone(), live.box_tick.get()),
        |(gid, c, _)| get_spectator_boxes(gid, Some(c)),
    );

    view! {
        <section class="card space-y-4">
            <div class="flex items-center justify-between gap-2">
                <div>
                    <p class="eyebrow">"Hardware Telemetry"</p>
                    <h2 class="mt-0.5 section-title">"The Box"</h2>
                </div>
                <span class="meta-text">"Live"</span>
            </div>

            <Transition fallback=|| view! { <p class="loading-text">"Loading box telemetry..."</p> }>
                {move || {
                    boxes.get().map(|res| match res {
                        Ok(list) if list.is_empty() => view! {
                            <p class="empty-state">"No box connected yet."</p>
                        }
                        .into_any(),
                        Ok(list) => view! {
                            <div class="space-y-3">
                                {list
                                    .into_iter()
                                    .map(|b| {
                                        let fix = b.fix;
                                        let curses = b.active_curse_ids;
                                        let events = b.recent_events;

                                        view! {
                                            <div class="card-subtle space-y-3">
                                                <div class="flex flex-wrap items-center justify-between gap-2">
                                                    <div class="flex flex-wrap items-center gap-2">
                                                        <span class="font-mono text-sm font-semibold text-slate-100">
                                                            {b.box_id}
                                                        </span>
                                                        {if b.online {
                                                            view! {
                                                                <span class="badge-emerald">
                                                                    <span class="status-dot-emerald animate-pulse"></span>
                                                                    "Online"
                                                                </span>
                                                            }
                                                            .into_any()
                                                        } else {
                                                            view! {
                                                                <span class="badge-rose">
                                                                    <span class="status-dot-rose"></span>
                                                                    "Offline"
                                                                </span>
                                                            }
                                                            .into_any()
                                                        }}
                                                        {b.ribbon_pulled.then(|| view! {
                                                            <span class="badge-amber">"Pin Pulled · Do Not Move"</span>
                                                        })}
                                                        {(!curses.is_empty()).then(|| view! {
                                                            <span class="badge-amber">
                                                                {format!("{} active curse(s)", curses.len())}
                                                            </span>
                                                        })}
                                                    </div>
                                                </div>

                                                {match fix {
                                                    Some(f) => {
                                                        let map_url = format!(
                                                            "https://www.openstreetmap.org/?mlat={:.6}&mlon={:.6}#map=16/{:.6}/{:.6}",
                                                            f.latitude, f.longitude, f.latitude, f.longitude
                                                        );
                                                        let coords = format!(
                                                            "{:.5}, {:.5}{}",
                                                            f.latitude,
                                                            f.longitude,
                                                            f.accuracy_m
                                                                .map(|a| format!(" (±{a:.0} m)"))
                                                                .unwrap_or_default()
                                                        );
                                                        let speed = f
                                                            .speed_mps
                                                            .map(|s| format!("{:.1} km/h", s * 3.6));
                                                        view! {
                                                            <div class="flex flex-wrap items-center justify-between gap-2 meta-text">
                                                                <span>
                                                                    {format!(
                                                                        "GPS: {coords}{}",
                                                                        speed.map(|s| format!(" · {s}")).unwrap_or_default()
                                                                    )}
                                                                </span>
                                                                <a
                                                                    href=map_url
                                                                    target="_blank"
                                                                    rel="noopener noreferrer"
                                                                    class="text-cyan-400 hover:text-cyan-300 underline"
                                                                >
                                                                    "Open in Map ↗"
                                                                </a>
                                                            </div>
                                                        }
                                                        .into_any()
                                                    }
                                                    None => view! {
                                                        <p class="meta-text">"GPS: waiting for fix..."</p>
                                                    }
                                                    .into_any(),
                                                }}

                                                {(!events.is_empty()).then(|| view! {
                                                    <div class="divider pt-2 space-y-1">
                                                        <p class="field-label">"Recent Box Events"</p>
                                                        {events
                                                            .into_iter()
                                                            .take(5)
                                                            .map(|ev| view! {
                                                                <p class="text-xs text-slate-300">
                                                                    {format_public_box_event(&ev.event)}
                                                                </p>
                                                            })
                                                            .collect_view()}
                                                    </div>
                                                })}
                                            </div>
                                        }
                                    })
                                    .collect_view()}
                            </div>
                        }
                        .into_any(),
                        Err(e) => view! {
                            <div class="alert-error">{format!("Could not load box telemetry: {e}")}</div>
                        }
                        .into_any(),
                    })
                }}
            </Transition>
        </section>
    }
}

#[component]
fn SpectatorRosterCard(
    game_id: i64,
    code: String,
    hunted_team_id: Option<i64>,
    status: GameStatus,
) -> impl IntoView {
    let live = use_live_events();
    let roster = Resource::new(
        move || (game_id, code.clone(), live.roster_tick.get()),
        |(gid, c, _)| get_spectator_roster(gid, Some(c)),
    );

    view! {
        <section class="card space-y-4">
            <div class="flex items-center justify-between gap-2">
                <div>
                    <p class="eyebrow">"Participants"</p>
                    <h2 class="mt-0.5 section-title">"Teams"</h2>
                </div>
            </div>

            <Transition fallback=|| view! { <p class="loading-text">"Loading teams..."</p> }>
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
                                                        let is_hunted = hunted_team_id == Some(team.id)
                                                            && status != GameStatus::Completed;
                                                        let members: Vec<String> = roster
                                                            .players
                                                            .iter()
                                                            .filter(|p| p.team_id == Some(team.id))
                                                            .map(|p| p.player_name.clone())
                                                            .collect();
                                                        let card_class = if is_hunted {
                                                            "card-subtle border-amber-500/50 bg-amber-500/10 space-y-2"
                                                        } else {
                                                            "card-subtle space-y-2"
                                                        };

                                                        view! {
                                                            <div class=card_class>
                                                                <div class="flex items-center justify-between gap-2">
                                                                    <span class="font-semibold text-slate-100">
                                                                        {team.team_name}
                                                                    </span>
                                                                    {is_hunted.then(|| view! {
                                                                        <span class="badge-amber">"Hunted"</span>
                                                                    })}
                                                                </div>
                                                                {if members.is_empty() {
                                                                    view! { <p class="meta-text">"No players yet"</p> }.into_any()
                                                                } else {
                                                                    view! {
                                                                        <div class="flex flex-wrap gap-1.5">
                                                                            {members
                                                                                .into_iter()
                                                                                .map(|name| view! {
                                                                                    <span class="badge-muted">{name}</span>
                                                                                })
                                                                                .collect_view()}
                                                                        </div>
                                                                    }
                                                                    .into_any()
                                                                }}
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
                                            <p class="field-label">"Unassigned Players"</p>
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
                        Err(e) => view! {
                            <div class="alert-error">{format!("Could not load teams: {e}")}</div>
                        }
                        .into_any(),
                    })
                }}
            </Transition>
        </section>
    }
}
