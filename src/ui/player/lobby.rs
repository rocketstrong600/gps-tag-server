use leptos::prelude::*;

use crate::{
    api::{
        auth::PlayerLogout,
        teams::{get_lobby_roster, CreateTeam, SelectTeam},
    },
    models::{GameSession, LobbyRoster, Player, PublicPlayer, TeamAllocRule},
    ui::{events::use_live_events, PlayerHeader},
};

#[component]
pub fn GameSetupUI(
    game: GameSession,
    player: Player,
    logout: ServerAction<PlayerLogout>,
) -> impl IntoView {
    let alloc_rule = game.team_alloc_rule;
    let max_teams = game.max_teams_rule;
    let current_player_id = player.id;
    let initial_team_id = player.team_id;

    let create_team = ServerAction::<CreateTeam>::new();
    let select_team = ServerAction::<SelectTeam>::new();
    let live = use_live_events();

    let roster = Resource::new(
        move || {
            (
                create_team.version().get(),
                select_team.version().get(),
                live.roster_tick.get(),
            )
        },
        |_| get_lobby_roster(),
    );

    view! {
        <div class="space-y-6">
            <PlayerHeader game=game player=player logout=logout />

            <section class="card space-y-5">
                <div class="flex items-start justify-between gap-3">
                    <div>
                        <p class="eyebrow">"Lobby"</p>
                        <h2 class="mt-1 section-title">"Waiting for game to start"</h2>
                        <p class="section-subtitle">
                            {match alloc_rule {
                                TeamAllocRule::User => "Pick an existing team or create a new one below.",
                                TeamAllocRule::Admin => "The Gamemaster will assign teams before starting.",
                                TeamAllocRule::Auto => "Teams will be randomly assigned when the game starts.",
                            }}
                        </p>
                    </div>
                    <span class="badge-emerald">"Verified"</span>
                </div>

                <Suspense fallback=|| view! { <p class="loading-text">"Loading lobby..."</p> }>
                    {move || {
                        roster.get().map(|res| match res {
                            Ok(roster) => {
                                let my_team_id = roster
                                    .players
                                    .iter()
                                    .find(|p| p.id == current_player_id)
                                    .map(|p| p.team_id)
                                    .unwrap_or(initial_team_id);

                                let team_count = roster.teams.len() as i64;
                                let can_create_team = alloc_rule == TeamAllocRule::User
                                    && max_teams.is_none_or(|max| team_count < max);

                                let my_team_name = my_team_id.and_then(|tid| {
                                    roster
                                        .teams
                                        .iter()
                                        .find(|t| t.id == tid)
                                        .map(|t| t.team_name.clone())
                                });

                                view! {
                                    <div class="space-y-5">
                                        {match my_team_name {
                                            Some(name) => view! {
                                                <div class="alert-info flex items-center justify-between gap-2">
                                                    <span>
                                                        "Your team: "
                                                        <strong class="font-semibold text-cyan-100">{name}</strong>
                                                    </span>
                                                    <span class="badge-cyan">"Ready"</span>
                                                </div>
                                            }
                                                .into_any(),
                                            None if alloc_rule == TeamAllocRule::User => view! {
                                                <div class="alert-warning">
                                                    "You haven't joined a team yet."
                                                </div>
                                            }
                                                .into_any(),
                                            None => ().into_any(),
                                        }}

                                        <TeamSelectionUI
                                            roster=roster
                                            current_player_id=current_player_id
                                            my_team_id=my_team_id
                                            allow_select=alloc_rule == TeamAllocRule::User
                                            max_teams=max_teams
                                            select_team=select_team
                                        />

                                        {if alloc_rule == TeamAllocRule::User {
                                            view! {
                                                <div class="divider pt-4">
                                                    {if can_create_team {
                                                        view! { <TeamCreationUI create_team=create_team /> }
                                                            .into_any()
                                                    } else {
                                                        view! {
                                                            <p class="meta-text text-center">
                                                                {format!(
                                                                    "Maximum teams reached ({}/{}).",
                                                                    team_count,
                                                                    max_teams.unwrap_or(team_count),
                                                                )}
                                                            </p>
                                                        }
                                                            .into_any()
                                                    }}
                                                </div>
                                            }
                                                .into_any()
                                        } else {
                                            ().into_any()
                                        }}
                                    </div>
                                }
                                    .into_any()
                            }
                            Err(e) => {
                                view! {
                                    <div class="alert-error">
                                        {format!("Could not load lobby: {e}")}
                                    </div>
                                }
                                    .into_any()
                            }
                        })
                    }}
                </Suspense>
            </section>
        </div>
    }
}

#[component]
pub fn TeamCreationUI(create_team: ServerAction<CreateTeam>) -> impl IntoView {
    let pending = create_team.pending();
    let team_name = RwSignal::new(String::new());

    Effect::new(move |_| {
        if matches!(create_team.value().get(), Some(Ok(_))) {
            team_name.set(String::new());
        }
    });

    view! {
        <ActionForm action=create_team attr:class="space-y-3">
            <label class="field-label">
                "Create a New Team"
                <div class="mt-1.5 flex gap-2">
                    <input
                        type="text"
                        name="team_name"
                        required
                        placeholder="e.g. Night Owls"
                        class="input mt-0"
                        prop:value=team_name
                        on:input=move |ev| team_name.set(event_target_value(&ev))
                    />
                    <button type="submit" disabled=pending class="btn-primary w-auto shrink-0">
                        {move || if pending.get() { "Creating..." } else { "Create" }}
                    </button>
                </div>
            </label>

            {move || match create_team.value().get() {
                Some(Err(e)) => {
                    view! { <div class="alert-error">{format!("{e}")}</div> }.into_any()
                }
                _ => ().into_any(),
            }}
        </ActionForm>
    }
}

#[component]
pub fn TeamSelectionUI(
    roster: LobbyRoster,
    current_player_id: i64,
    my_team_id: Option<i64>,
    allow_select: bool,
    max_teams: Option<i64>,
    select_team: ServerAction<SelectTeam>,
) -> impl IntoView {
    let pending = select_team.pending();
    let teams = roster.teams;
    let players = roster.players;
    let team_count = teams.len();
    let unassigned: Vec<PublicPlayer> = players
        .iter()
        .filter(|p| p.team_id.is_none())
        .cloned()
        .collect();

    view! {
        <div class="space-y-4">
            <div class="flex items-center justify-between">
                <p class="field-label">"Teams"</p>
                <span class="meta-text">
                    {match max_teams {
                        Some(max) => format!("{team_count} / {max}"),
                        None => format!("{team_count} teams"),
                    }}
                </span>
            </div>

            {move || match select_team.value().get() {
                Some(Err(e)) => {
                    view! { <div class="alert-error">{format!("{e}")}</div> }.into_any()
                }
                _ => ().into_any(),
            }}

            {if teams.is_empty() {
                view! {
                    <p class="empty-state">
                        {if allow_select {
                            "No teams yet — create the first one below."
                        } else {
                            "No teams created yet."
                        }}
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
                                let is_mine = my_team_id == Some(tid);
                                let members: Vec<PublicPlayer> = players
                                    .iter()
                                    .filter(|p| p.team_id == Some(tid))
                                    .cloned()
                                    .collect();
                                let member_count = members.len();

                                view! {
                                    <div class=if is_mine { "list-item-selected" } else { "list-item" }>
                                        <div class="min-w-0 space-y-1.5">
                                            <div class="flex items-center gap-2">
                                                <span class="truncate font-semibold text-slate-100">
                                                    {team.team_name}
                                                </span>
                                                <span class="badge-muted">
                                                    {format!("{member_count}")}
                                                </span>
                                            </div>
                                            <div class="flex flex-wrap gap-1.5">
                                                {if members.is_empty() {
                                                    view! {
                                                        <span class="text-xs text-slate-500">
                                                            "No players yet"
                                                        </span>
                                                    }
                                                        .into_any()
                                                } else {
                                                    members
                                                        .into_iter()
                                                        .map(|m| {
                                                            let is_me = m.id == current_player_id;
                                                            view! {
                                                                <span class=if is_me {
                                                                    "badge-cyan"
                                                                } else {
                                                                    "badge-muted"
                                                                }>
                                                                    {if is_me {
                                                                        format!("{} (you)", m.player_name)
                                                                    } else {
                                                                        m.player_name
                                                                    }}
                                                                </span>
                                                            }
                                                        })
                                                        .collect_view()
                                                        .into_any()
                                                }}
                                            </div>
                                        </div>

                                        {allow_select.then(|| {
                                            if is_mine {
                                                view! {
                                                    <button
                                                        type="button"
                                                        disabled=pending
                                                        class="btn-ghost shrink-0"
                                                        on:click=move |_| {
                                                            select_team.dispatch(SelectTeam {
                                                                team_id: None,
                                                            });
                                                        }
                                                    >
                                                        "Leave"
                                                    </button>
                                                }
                                                    .into_any()
                                            } else {
                                                let label = if my_team_id.is_some() {
                                                    "Switch"
                                                } else {
                                                    "Join"
                                                };
                                                view! {
                                                    <button
                                                        type="button"
                                                        disabled=pending
                                                        class="btn-secondary shrink-0"
                                                        on:click=move |_| {
                                                            select_team.dispatch(SelectTeam {
                                                                team_id: Some(tid),
                                                            });
                                                        }
                                                    >
                                                        {label}
                                                    </button>
                                                }
                                                    .into_any()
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

            {(!unassigned.is_empty()).then(|| {
                view! {
                    <div class="card-subtle space-y-2">
                        <div class="flex items-center justify-between">
                            <p class="field-label">"Unassigned Players"</p>
                            <span class="meta-text">{unassigned.len()}</span>
                        </div>
                        <div class="flex flex-wrap gap-1.5">
                            {unassigned
                                .into_iter()
                                .map(|p| {
                                    let is_me = p.id == current_player_id;
                                    view! {
                                        <span class=if is_me {
                                            "badge-amber"
                                        } else {
                                            "badge-muted"
                                        }>
                                            {if is_me {
                                                format!("{} (you)", p.player_name)
                                            } else {
                                                p.player_name
                                            }}
                                        </span>
                                    }
                                })
                                .collect_view()}
                        </div>
                    </div>
                }
            })}
        </div>
    }
}
