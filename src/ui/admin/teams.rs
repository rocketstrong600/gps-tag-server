use leptos::prelude::*;

use crate::{
    api::{
        auth::{AdminKickPlayer, AdminVerifyPlayer},
        teams::{
            get_admin_roster, AdminAssignPlayer, AdminAutoAssignTeams, AdminCreateTeam,
            AdminDeleteTeam,
        },
    },
    models::{GameStatus, TeamAllocRule},
    ui::events::use_live_events,
};

#[component]
pub fn AdminTeamAllocationUI(
    game_id: i64,
    status: GameStatus,
    alloc_rule: TeamAllocRule,
    max_teams: Option<i64>,
) -> impl IntoView {
    let can_delete_teams = status == GameStatus::Setup;
    let create_team = ServerAction::<AdminCreateTeam>::new();
    let delete_team = ServerAction::<AdminDeleteTeam>::new();
    let assign_player = ServerAction::<AdminAssignPlayer>::new();
    let auto_assign = ServerAction::<AdminAutoAssignTeams>::new();
    let verify_player = ServerAction::<AdminVerifyPlayer>::new();
    let kick_player = ServerAction::<AdminKickPlayer>::new();
    let new_team_name = RwSignal::new(String::new());
    let live = use_live_events();

    Effect::new(move |_| {
        if matches!(create_team.value().get(), Some(Ok(_))) {
            new_team_name.set(String::new());
        }
    });

    let roster = Resource::new(
        move || {
            (
                game_id,
                create_team.version().get(),
                delete_team.version().get(),
                assign_player.version().get(),
                auto_assign.version().get(),
                verify_player.version().get(),
                kick_player.version().get(),
                live.roster_tick.get(),
            )
        },
        |(gid, ..)| get_admin_roster(gid),
    );

    let create_pending = create_team.pending();
    let delete_pending = delete_team.pending();
    let assign_pending = assign_player.pending();
    let auto_pending = auto_assign.pending();
    let verify_pending = verify_player.pending();
    let kick_pending = kick_player.pending();

    view! {
        <Suspense fallback=|| {
            view! {
                <section class="card">
                    <p class="loading-text">"Loading teams & players..."</p>
                </section>
            }
        }>
            {move || {
                roster.get().map(|res| match res {
                    Ok(roster) => {
                        let teams = roster.teams;
                        let players = roster.players;
                        let team_count = teams.len() as i64;
                        let at_limit = max_teams.is_some_and(|max| team_count >= max);
                        let confirmed_count = players.iter().filter(|p| p.number_confirmed).count();
                        let total_players = players.len();
                        let team_options = teams.clone();

                        view! {
                            <div class="space-y-6">
                                <section class="card space-y-5">
                                    <div class="flex flex-wrap items-start justify-between gap-3">
                                        <div>
                                            <h3 class="section-title">"Teams"</h3>
                                            <p class="section-subtitle">
                                                {format!(
                                                    "{} · {}",
                                                    match alloc_rule {
                                                        TeamAllocRule::User => "Players pick teams",
                                                        TeamAllocRule::Admin => "Gamemaster assigns",
                                                        TeamAllocRule::Auto => "Auto-assign randomly",
                                                    },
                                                    match max_teams {
                                                        Some(max) => format!("{team_count}/{max} created"),
                                                        None => format!("{team_count} created"),
                                                    },
                                                )}
                                            </p>
                                        </div>

                                        <div class="flex items-center gap-2">
                                            <button
                                                type="button"
                                                disabled=auto_pending
                                                class="btn-secondary"
                                                on:click=move |_| {
                                                    auto_assign.dispatch(AdminAutoAssignTeams {
                                                        game_id,
                                                    });
                                                }
                                            >
                                                {move || {
                                                    if auto_pending.get() {
                                                        "Shuffling..."
                                                    } else {
                                                        "Auto-Assign"
                                                    }
                                                }}
                                            </button>
                                        </div>
                                    </div>

                                    <ActionForm action=create_team attr:class="flex gap-2">
                                        <input type="hidden" name="game_id" value=game_id.to_string() />
                                        <input
                                            type="text"
                                            name="team_name"
                                            required
                                            disabled=at_limit
                                            placeholder=if at_limit {
                                                "Maximum teams reached"
                                            } else {
                                                "New team name..."
                                            }
                                            class="input mt-0"
                                            prop:value=new_team_name
                                            on:input=move |ev| {
                                                new_team_name.set(event_target_value(&ev));
                                            }
                                        />
                                        <button
                                            type="submit"
                                            disabled=move || at_limit || create_pending.get()
                                            class="btn-primary w-auto shrink-0"
                                        >
                                            {move || if create_pending.get() { "Adding..." } else { "Add Team" }}
                                        </button>
                                    </ActionForm>

                                    {move || match create_team.value().get() {
                                        Some(Err(e)) => {
                                            view! { <div class="alert-error">{format!("{e}")}</div> }
                                                .into_any()
                                        }
                                        _ => ().into_any(),
                                    }}
                                    {move || match delete_team.value().get() {
                                        Some(Err(e)) => {
                                            view! { <div class="alert-error">{format!("{e}")}</div> }
                                                .into_any()
                                        }
                                        _ => ().into_any(),
                                    }}
                                    {move || match auto_assign.value().get() {
                                        Some(Err(e)) => {
                                            view! { <div class="alert-error">{format!("{e}")}</div> }
                                                .into_any()
                                        }
                                        _ => ().into_any(),
                                    }}

                                    {if teams.is_empty() {
                                        view! {
                                            <p class="empty-state">
                                                "No teams yet — add one above or click Auto-Assign."
                                            </p>
                                        }
                                            .into_any()
                                    } else {
                                        view! {
                                            <div class="space-y-2.5">
                                                {teams
                                                    .into_iter()
                                                    .map(|team| {
                                                        let tid = team.id;
                                                        let members: Vec<String> = players
                                                            .iter()
                                                            .filter(|p| p.team_id == Some(tid))
                                                            .map(|p| p.player_name.clone())
                                                            .collect();
                                                        let count = members.len();

                                                        view! {
                                                            <div class="list-item">
                                                                <div class="min-w-0 space-y-1.5">
                                                                    <div class="flex items-center gap-2">
                                                                        <span class="truncate font-semibold text-slate-100">
                                                                            {team.team_name}
                                                                        </span>
                                                                        <span class="badge-muted">
                                                                            {format!("{count}")}
                                                                        </span>
                                                                    </div>
                                                                    <div class="flex flex-wrap gap-1.5">
                                                                        {if members.is_empty() {
                                                                            view! {
                                                                                <span class="text-xs text-slate-500">
                                                                                    "Empty team"
                                                                                </span>
                                                                            }
                                                                                .into_any()
                                                                        } else {
                                                                            members
                                                                                .into_iter()
                                                                                .map(|name| {
                                                                                    view! {
                                                                                        <span class="badge-cyan">{name}</span>
                                                                                    }
                                                                                })
                                                                                .collect_view()
                                                                                .into_any()
                                                                        }}
                                                                    </div>
                                                                </div>

                                                                {can_delete_teams.then(|| {
                                                                    let confirm_del = RwSignal::new(false);
                                                                    view! {
                                                                        {move || {
                                                                            if confirm_del.get() {
                                                                                view! {
                                                                                    <div class="flex items-center gap-1.5 shrink-0">
                                                                                        <button
                                                                                            type="button"
                                                                                            disabled=delete_pending
                                                                                            class="btn-danger-sm"
                                                                                            on:click=move |_| {
                                                                                                confirm_del.set(false);
                                                                                                delete_team.dispatch(AdminDeleteTeam {
                                                                                                    team_id: tid,
                                                                                                });
                                                                                            }
                                                                                        >
                                                                                            "Confirm Delete"
                                                                                        </button>
                                                                                        <button
                                                                                            type="button"
                                                                                            class="btn-ghost"
                                                                                            on:click=move |_| confirm_del.set(false)
                                                                                        >
                                                                                            "Cancel"
                                                                                        </button>
                                                                                    </div>
                                                                                }
                                                                                .into_any()
                                                                            } else {
                                                                                view! {
                                                                                    <button
                                                                                        type="button"
                                                                                        disabled=delete_pending
                                                                                        class="btn-danger-ghost shrink-0"
                                                                                        on:click=move |_| confirm_del.set(true)
                                                                                    >
                                                                                        "Delete"
                                                                                    </button>
                                                                                }
                                                                                .into_any()
                                                                            }
                                                                        }}
                                                                    }
                                                                })}
                                                            </div>
                                                        }
                                                    })
                                                    .collect_view()}
                                            </div>
                                        }
                                            .into_any()
                                    }}
                                </section>

                                <section class="card space-y-4">
                                    <div class="flex items-center justify-between gap-2">
                                        <div>
                                            <h3 class="section-title">"Players"</h3>
                                            <p class="section-subtitle">
                                                {format!(
                                                    "{confirmed_count} verified · {total_players} total",
                                                )}
                                            </p>
                                        </div>
                                    </div>

                                    {move || match assign_player.value().get() {
                                        Some(Err(e)) => {
                                            view! { <div class="alert-error">{format!("{e}")}</div> }
                                                .into_any()
                                        }
                                        _ => ().into_any(),
                                    }}

                                    {if players.is_empty() {
                                        view! {
                                            <p class="empty-state">
                                                "No players have joined this game yet."
                                            </p>
                                        }
                                            .into_any()
                                    } else {
                                        view! {
                                            <div class="space-y-2">
                                                {players
                                                    .into_iter()
                                                    .map(|p| {
                                                        let pid = p.id;
                                                        let current_tid = p.team_id;
                                                        let selected_tid = RwSignal::new(current_tid);
                                                        let opts = team_options.clone();

                                                        view! {
                                                            <div class="list-item flex-wrap sm:flex-nowrap">
                                                                <div class="min-w-0">
                                                                    <div class="flex items-center gap-2">
                                                                        <span class="truncate font-medium text-slate-100">
                                                                            {p.player_name}
                                                                        </span>
                                                                        {if p.number_confirmed {
                                                                            view! {
                                                                                <span class="badge-emerald">"Verified"</span>
                                                                            }
                                                                                .into_any()
                                                                        } else {
                                                                            view! {
                                                                                <span class="badge-amber">"Unconfirmed"</span>
                                                                            }
                                                                                .into_any()
                                                                        }}
                                                                    </div>
                                                                    <p class="mt-0.5 meta-text">{p.phone_number}</p>
                                                                </div>

                                                                <form
                                                                    class="flex w-full items-center gap-2 sm:w-auto"
                                                                    on:submit=move |ev| {
                                                                        ev.prevent_default();
                                                                        assign_player.dispatch(AdminAssignPlayer {
                                                                            game_id,
                                                                            player_id: pid,
                                                                            team_id: selected_tid.get_untracked(),
                                                                        });
                                                                    }
                                                                >
                                                                    <select
                                                                        disabled=assign_pending
                                                                        class="input mt-0 w-full sm:w-40"
                                                                        on:change=move |ev| {
                                                                            let tid = event_target_value(&ev)
                                                                                .parse::<i64>()
                                                                                .ok();
                                                                            selected_tid.set(tid);
                                                                        }
                                                                    >
                                                                        <option
                                                                            value=""
                                                                            selected=current_tid.is_none()
                                                                        >
                                                                            "Unassigned"
                                                                        </option>
                                                                        {opts
                                                                            .into_iter()
                                                                            .map(|t| {
                                                                                let tid = t.id;
                                                                                view! {
                                                                                    <option
                                                                                        value=tid.to_string()
                                                                                        selected=current_tid == Some(tid)
                                                                                    >
                                                                                        {t.team_name}
                                                                                    </option>
                                                                                }
                                                                            })
                                                                            .collect_view()}
                                                                    </select>
                                                                    <button
                                                                        type="submit"
                                                                        disabled=move || {
                                                                            assign_pending.get()
                                                                                || selected_tid.get() == current_tid
                                                                        }
                                                                        class="btn-secondary shrink-0"
                                                                    >
                                                                        "Assign"
                                                                    </button>
                                                                    {(!p.number_confirmed).then(|| view! {
                                                                        <button
                                                                            type="button"
                                                                            disabled=verify_pending
                                                                            class="btn-ghost shrink-0 text-xs text-emerald-300"
                                                                            on:click=move |_| {
                                                                                verify_player.dispatch(AdminVerifyPlayer {
                                                                                    player_id: pid,
                                                                                });
                                                                            }
                                                                        >
                                                                            "Verify"
                                                                        </button>
                                                                    })}
                                                                    {
                                                                        let confirm_kick = RwSignal::new(false);
                                                                        move || {
                                                                            if confirm_kick.get() {
                                                                                view! {
                                                                                    <button
                                                                                        type="button"
                                                                                        disabled=kick_pending
                                                                                        class="btn-danger-sm shrink-0 text-xs"
                                                                                        on:click=move |_| {
                                                                                            confirm_kick.set(false);
                                                                                            kick_player.dispatch(AdminKickPlayer {
                                                                                                player_id: pid,
                                                                                            });
                                                                                        }
                                                                                    >
                                                                                        "Confirm Kick"
                                                                                    </button>
                                                                                    <button
                                                                                        type="button"
                                                                                        class="btn-ghost shrink-0 text-xs"
                                                                                        on:click=move |_| confirm_kick.set(false)
                                                                                    >
                                                                                        "Cancel"
                                                                                    </button>
                                                                                }
                                                                                .into_any()
                                                                            } else {
                                                                                view! {
                                                                                    <button
                                                                                        type="button"
                                                                                        disabled=kick_pending
                                                                                        class="btn-danger-ghost shrink-0 text-xs"
                                                                                        on:click=move |_| confirm_kick.set(true)
                                                                                    >
                                                                                        "Kick"
                                                                                    </button>
                                                                                }
                                                                                .into_any()
                                                                            }
                                                                        }
                                                                    }
                                                                </form>
                                                            </div>
                                                        }
                                                    })
                                                    .collect_view()}
                                            </div>
                                        }
                                            .into_any()
                                    }}
                                </section>
                            </div>
                        }
                            .into_any()
                    }
                    Err(e) => {
                        view! {
                            <div class="alert-error">
                                {format!("Could not load roster: {e}")}
                            </div>
                        }
                            .into_any()
                    }
                })
            }}
        </Suspense>
    }
}
