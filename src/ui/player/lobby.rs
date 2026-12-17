use leptos::prelude::*;

use crate::{
    api::{
        auth::PlayerLogout,
        teams::{get_lobby_roster, CreateTeam, SelectTeam},
    },
    models::{GameSession, LobbyRoster, Player, PublicPlayer, TeamAllocRule},
    ui::{
        events::{use_live_events, Feed},
        teams::{team_count_label, TeamMembers, TeamNameField},
        PlayerHeader,
    },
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

    use crate::models::ServerEvent;
    let game_id = game.id;
    live.after_write(create_team.value(), ServerEvent::RosterChanged { game_id });
    live.after_write(select_team.value(), ServerEvent::RosterChanged { game_id });
    let roster = Resource::new(
        move || live.version(Feed::Roster(game_id)),
        |_| get_lobby_roster(),
    );

    view! {
        <div class="space-y-6">
            <PlayerHeader game=game player=player logout=logout />

            <section class="card space-y-5">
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

                <Transition fallback=|| view! { <p class="loading-text">"Loading lobby..."</p> }>
                    {move || {
                        roster.get().map(|res| match res {
                            Ok(roster) => {
                                let my_team_id = roster
                                    .players
                                    .iter()
                                    .find(|p| p.id == current_player_id)
                                    .map(|p| p.team_id)
                                    .unwrap_or(initial_team_id);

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
                                                <div class="alert-info">
                                                    "Your team: "
                                                    <strong class="font-semibold text-cyan-100">{name}</strong>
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
                    {(alloc_rule == TeamAllocRule::User).then(|| {
                        let at_limit = Signal::derive(move || roster.with(|result| {
                            match result {
                                Some(Ok(r)) => max_teams.is_some_and(|max| r.teams.len() as i64 >= max),
                                _ => false,
                            }
                        }));
                        view! {
                            <Show when=move || roster.with(|r| matches!(r, Some(Ok(_))))>
                                <div class="divider pt-4">
                                    <TeamCreationUI create_team=create_team at_limit=at_limit />
                                </div>
                            </Show>
                        }
                    })}
                </Transition>
            </section>
        </div>
    }
}

#[component]
fn TeamCreationUI(create_team: ServerAction<CreateTeam>, at_limit: Signal<bool>) -> impl IntoView {
    let pending = create_team.pending();
    let team_name = RwSignal::new(String::new());

    Effect::new(move |_| {
        if matches!(create_team.value().get(), Some(Ok(_))) {
            team_name.set(String::new());
        }
    });

    view! {
        <ActionForm action=create_team attr:class="space-y-3">
            <TeamNameField name=team_name pending=pending at_limit=at_limit />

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
                    {team_count_label(team_count, max_teams)}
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
                                let members = players
                                    .iter()
                                    .filter(|p| p.team_id == Some(tid))
                                    .map(|p| (p.id, p.player_name.clone()))
                                    .collect();

                                view! {
                                    <div class=if is_mine { "panel-row-selected" } else { "panel-row" }>
                                        <TeamMembers name=team.team_name members=members viewer=current_player_id />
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
