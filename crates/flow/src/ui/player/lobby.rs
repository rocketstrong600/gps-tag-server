//! Before the start: who's on which team, and its photo.
use leptos::prelude::*;

use crate::{
    api::{
        auth::PlayerLogout,
        teams::{get_lobby_roster, CreateTeam, SelectTeam},
    },
    events::FlowEvent,
    live::{use_live_events, FlowFeed},
    model::{Game, LobbyRoster, Player, PublicPlayer, TeamAllocRule},
    ui::{screens::screens, team_count_label, PlayerHeader, TeamMembers, TeamNameField, TeamPicture},
};
use ui_kit::{error_note, failure};

#[component]
pub fn GameSetupUI(
    game: Game,
    player: Player,
    logout: ServerAction<PlayerLogout>,
) -> impl IntoView {
    let alloc_rule = game.team_alloc_rule;
    let max_teams = game.max_teams_rule;
    let current_player_id = player.id;
    let initial_team_id = player.team_id;
    let photo = RwSignal::new(None);
    let camera = screens().team_camera(photo);
    let has_camera = camera.is_some();
    let ready = ui_kit::hydrated();

    let create_team = ServerAction::<CreateTeam>::new();
    let select_team = ServerAction::<SelectTeam>::new();
    let live = use_live_events();

    let game_id = game.id;
    live.after_write(create_team.value(), FlowEvent::RosterChanged { game_id });
    live.after_write(select_team.value(), FlowEvent::RosterChanged { game_id });
    let roster = Resource::new(
        move || live.version(FlowFeed::Roster(game_id)),
        |_| get_lobby_roster(),
    );

    let team_of_player = move |roster: &LobbyRoster| {
        roster
            .players
            .iter()
            .find(|p| p.id == current_player_id)
            .map_or(initial_team_id, |p| p.team_id)
    };
    let is_full = move |roster: &LobbyRoster| max_teams.is_some_and(|max| roster.teams.len() as i64 >= max);

    view! {
        <div class="space-y-6">
            <PlayerHeader game=game player=player logout=logout />
            {camera}

            <section class="card space-y-5">
                <h2 class="section-title">"Waiting for the game to start"</h2>

                <Transition fallback=|| view! { <p class="loading-text">"Loading lobby…"</p> }>
                    {move || {
                        roster.get().map(|res| match res {
                            Ok(roster) => {
                                let my_team_id = team_of_player(&roster);
                                let at_limit = is_full(&roster);
                                let next = match (alloc_rule, my_team_id) {
                                    (TeamAllocRule::User, None) if at_limit => "Join a team.",
                                    (TeamAllocRule::User, None) => "Join a team or create one.",
                                    (TeamAllocRule::User, Some(_)) => "You're in. You can change teams until it starts.",
                                    (_, Some(_)) => "You're in. The Gamemaster can still move players around.",
                                    (TeamAllocRule::Admin, None) => "The Gamemaster will put you on a team.",
                                    (TeamAllocRule::Auto, None) => "The Gamemaster can shuffle teams now or when the game starts.",
                                };

                                view! {
                                    <p class="section-subtitle">{next}</p>
                                    {roster.photo.filter(|p| has_camera && Some(p.team_id) == my_team_id).map(|asked| view! {
                                        <div class="card-subtle space-y-2">
                                            <div class="flex items-center justify-between gap-2">
                                                <h3 class="font-semibold">"Team photo"</h3>
                                                {asked.ready.then(|| view! { <span class="badge-cyan" role="status">"Sent"</span> })}
                                            </div>
                                            <p class="text-sm text-slate-300">
                                                {if asked.ready {
                                                    "Everyone playing can see it. You can replace it until the game starts."
                                                } else {
                                                    "Get everyone in one photo, so the other teams and the Gamemaster know who’s who."
                                                }}
                                            </p>
                                            <button type="button" class=if asked.ready { "btn-secondary" } else { "btn-primary" }
                                                disabled=move || !ready.get()
                                                on:click=move |_| photo.set(Some(asked))>
                                                {if asked.ready { "Retake team photo" } else { "Take team photo" }}
                                            </button>
                                        </div>
                                    })}
                                    <TeamSelectionUI
                                        roster=roster
                                        current_player_id=current_player_id
                                        my_team_id=my_team_id
                                        allow_select=alloc_rule == TeamAllocRule::User
                                        max_teams=max_teams
                                        select_team=select_team
                                    />
                                }
                                    .into_any()
                            }
                            Err(e) => error_note(&e),
                        })
                    }}
                    {
                        // Apart from the roster, so a name half typed outlives
                        // other players joining.
                        let form = Memo::new(move |_| roster.with(|result| {
                            let roster = result.as_ref()?.as_ref().ok()?;
                            (alloc_rule == TeamAllocRule::User && !is_full(roster))
                                .then(|| team_of_player(roster).is_some())
                        }));
                        move || form.get().map(|on_team| {
                            view! { <TeamCreationUI create_team=create_team on_team=on_team /> }
                        })
                    }
                </Transition>
            </section>
        </div>
    }
}

/// The form for a new team, folded away once the player is on one.
#[component]
fn TeamCreationUI(create_team: ServerAction<CreateTeam>, on_team: bool) -> impl IntoView {
    let form = view! {
        <ActionForm action=create_team attr:class="space-y-3">
            <TeamNameField name=RwSignal::new(String::new()) pending=create_team.pending() at_limit=Signal::stored(false) />
            {failure(create_team.value())}
        </ActionForm>
    };
    match on_team {
        true => view! {
            <details class="divider pt-2">
                <summary class="disclosure">"Create another team"</summary>
                {form}
            </details>
        }
        .into_any(),
        false => view! { <div class="divider pt-4">{form}</div> }.into_any(),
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

            {failure(select_team.value())}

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
                                        <TeamPicture team_id=tid name=team.team_name.clone() />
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
                            <p class="field-label">"Unassigned players"</p>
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
