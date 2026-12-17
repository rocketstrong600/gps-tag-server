use leptos::prelude::*;

use crate::{
    api::{
        auth::{AdminKickPlayer, AdminVerifyPlayer},
        teams::{
            get_admin_roster, AdminAssignPlayer, AdminAutoAssignTeams, AdminCreateTeam,
            AdminDeleteTeam,
        },
    },
    models::TeamAllocRule,
    ui::{
        events::{use_live_events, Feed},
        teams::{allocation_label, team_count_label, TeamMembers, TeamNameField},
    },
};

#[component]
pub fn AdminTeamAllocationUI(
    game_id: i64,
    setup: bool,
    alloc_rule: TeamAllocRule,
    max_teams: Option<i64>,
) -> impl IntoView {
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

    use crate::models::ServerEvent;
    live.after_write(create_team.value(), ServerEvent::TeamsChanged { game_id });
    live.after_write(delete_team.value(), ServerEvent::RosterChanged { game_id });
    live.after_write(
        assign_player.value(),
        ServerEvent::RosterChanged { game_id },
    );
    live.after_write(auto_assign.value(), ServerEvent::RosterChanged { game_id });
    live.after_write(
        verify_player.value(),
        ServerEvent::RosterChanged { game_id },
    );
    live.after_write(kick_player.value(), ServerEvent::RosterChanged { game_id });
    let roster = Resource::new(
        move || live.version(Feed::Roster(game_id)),
        move |_| get_admin_roster(game_id),
    );

    let create_pending = create_team.pending();
    let delete_pending = delete_team.pending();
    let assign_pending = assign_player.pending();
    let auto_pending = auto_assign.pending();
    let verify_pending = verify_player.pending();
    let kick_pending = kick_player.pending();

    // Keep the creation form and each player's pending assignment mounted
    // when other players join, verify a number or switch teams.
    let team_count = move || {
        roster.with(|result| match result {
            Some(Ok(r)) => r.teams.len(),
            _ => 0,
        })
    };
    let at_limit = Signal::derive(move || max_teams.is_some_and(|max| team_count() as i64 >= max));
    let players = move || {
        roster.with(|result| match result {
            Some(Ok(r)) => r.players.clone(),
            _ => Vec::new(),
        })
    };
    let team_options = move || {
        roster.with(|result| match result {
            Some(Ok(r)) => r.teams.clone(),
            _ => Vec::new(),
        })
    };

    view! {
        <Transition fallback=|| view! {
            <section class="card">
                <p class="loading-text">"Loading teams & players…"</p>
            </section>
        }>
            <Show when=move || roster.with(|r| matches!(r, Some(Ok(_)))) fallback=move || {
                roster.with(|r| match r {
                    Some(Err(e)) => Some(view! {
                        <div class="alert-error">{format!("Could not load roster: {e}")}</div>
                    }),
                    _ => None,
                })
            }>
                <section class="card space-y-5">
                    <div class="flex flex-wrap items-start justify-between gap-3">
                        <div>
                            <h3 class="section-title">"Teams"</h3>
                            <p class="section-subtitle">
                                {allocation_label(alloc_rule)}" · "{move || team_count_label(team_count(), max_teams)}
                            </p>
                        </div>
                        <button
                            type="button"
                            disabled=auto_pending
                            class="btn-secondary"
                            on:click=move |_| { auto_assign.dispatch(AdminAutoAssignTeams { game_id }); }
                        >
                            {move || if auto_pending.get() { "Shuffling…" } else { "Auto-assign" }}
                        </button>
                    </div>
                    <ActionForm action=create_team attr:class="space-y-2">
                        <input type="hidden" name="game_id" value=game_id.to_string() />
                        <TeamNameField name=new_team_name pending=create_pending at_limit=at_limit />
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

                    {move || {
                        let teams = team_options();
                        let players = players();
                        if teams.is_empty() {
                            view! {
                                <p class="empty-state">"No teams yet. Create one above or use Auto-assign."</p>
                            }.into_any()
                        } else {
                            view! {
                                <div class="space-y-2.5">
                                    {teams
                                        .into_iter()
                                        .map(|team| {
                                            let tid = team.id;
                                            let members = players
                                                .iter()
                                                .filter(|p| p.team_id == Some(tid))
                                                .map(|p| (p.id, p.player_name.clone()))
                                                .collect();

                                            view! {
                                                <div class="panel-row flex-wrap">
                                                    <TeamMembers name=team.team_name members=members />
                                                    {setup.then(|| {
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
                            }.into_any()
                        }
                    }}
                </section>

                <section class="card space-y-4">
                    <div>
                        <h3 class="section-title">"Players"</h3>
                        <p class="section-subtitle">
                            {move || roster.with(|result| match result {
                                Some(Ok(r)) => {
                                    let verified = r.players.iter().filter(|p| p.number_confirmed).count();
                                    format!("{verified} verified · {} total", r.players.len())
                                }
                                _ => String::new(),
                            })}
                        </p>
                    </div>
                    {move || match assign_player.value().get() {
                        Some(Err(e)) => {
                            view! { <div class="alert-error">{format!("{e}")}</div> }
                                .into_any()
                        }
                        _ => ().into_any(),
                    }}
                    <div class="space-y-2">
                        <Show when=move || roster.with(|r| matches!(r, Some(Ok(data)) if data.players.is_empty()))>
                            <p class="empty-state">"No players have joined this game yet."</p>
                        </Show>
                        <For
                            each=players
                            key=|p| (p.id, p.team_id, p.number_confirmed, p.phone_number.clone(), p.player_name.clone())
                            let:p
                        >
                            {
                                let pid = p.id;
                                let current_tid = p.team_id;
                                let selected_tid = RwSignal::new(current_tid);
                                let can_assign = move || {
                                    let selected = selected_tid.get();
                                    selected != current_tid && selected.is_none_or(|id| {
                                        roster.with(|r| matches!(r, Some(Ok(data)) if data.teams.iter().any(|t| t.id == id)))
                                    })
                                };
                                let team_label = format!("Team for {}", p.player_name);

                                view! {
                                    <div class="panel-row flex-wrap">
                                        <div class="min-w-0">
                                            <div class="flex items-center gap-2">
                                                <span class="truncate font-medium text-slate-100">
                                                    {p.player_name}
                                                </span>
                                                {(!p.number_confirmed).then(|| view! {
                                                    <span class="badge-amber">"Unverified"</span>
                                                })}
                                            </div>
                                            <p class="mt-0.5 meta-text">{p.phone_number}</p>
                                        </div>

                                        <ActionForm
                                            action=assign_player
                                            attr:class="flex w-full flex-wrap items-end gap-2 sm:w-auto"
                                        >
                                            <input type="hidden" name="game_id" value=game_id.to_string() />
                                            <input type="hidden" name="player_id" value=pid.to_string() />
                                            <label class="field-label w-full sm:w-40">
                                                "Team"
                                                <select
                                                    name="team_id"
                                                    aria-label=team_label
                                                    disabled=assign_pending
                                                    class="input"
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
                                                    <For each=team_options key=|t| t.id let:t>
                                                        <option value=t.id.to_string() selected=current_tid == Some(t.id)>
                                                            {t.team_name}
                                                        </option>
                                                    </For>
                                                </select>
                                            </label>
                                            <button
                                                type="submit"
                                                disabled=move || assign_pending.get() || !can_assign()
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
                                        </ActionForm>
                                    </div>
                                }
                            }
                        </For>
                    </div>
                </section>
            </Show>
        </Transition>
    }
}
