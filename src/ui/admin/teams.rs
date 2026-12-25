use leptos::prelude::*;

use crate::{
    api::{
        auth::{AdminKickPlayer, AdminVerifyPlayer},
        teams::{
            AdminAssignPlayer, AdminAutoAssignTeams, AdminCreateTeam,
            AdminDeleteTeam,
        },
    },
    models::TeamAllocRule,
    ui::{
        error_note, failure,
        buttons::Confirm,
        events::use_live_events,
        teams::{allocation_label, team_count_label, TeamMembers, TeamNameField},
    },
};

pub(super) type AdminRoster = LocalResource<Result<crate::models::AdminGameRoster, ServerFnError>>;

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
    let roster = expect_context::<AdminRoster>();

    let create_pending = create_team.pending();
    let delete_pending = delete_team.pending();
    let auto_pending = auto_assign.pending();
    let verify_pending = verify_player.pending();
    let kick_pending = kick_player.pending();

    // Keep the creation form and the player rows mounted when other players
    // join, verify a number or switch teams.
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
            // Both ids, so the Setup tab's links lead here until the lists load.
            <section id="teams">
                <section id="players" class="card">
                    <p class="loading-text">"Loading teams & players…"</p>
                </section>
            </section>
        }>
            <Show
                when=move || roster.with(|r| matches!(r, Some(Ok(_))))
                fallback=move || roster.with(|r| r.as_ref()?.as_ref().err().map(error_note))
            >
                <section id="teams" class="card space-y-5">
                    <div class="flex flex-wrap items-start justify-between gap-3">
                        <div>
                            <h2 class="section-title">"Teams"</h2>
                            <p class="section-subtitle">
                                {allocation_label(alloc_rule)}" · "{move || team_count_label(team_count(), max_teams)}
                            </p>
                        </div>
                        {if setup {
                            view! {
                                <Confirm label=Signal::derive(move || if auto_pending.get() { "Shuffling…" } else { "Shuffle teams" }.to_string())
                                    class="btn-secondary" safe=true title="Shuffle everyone into random teams?".to_string()
                                    text="This moves players and clears photos for teams whose members change."
                                    action="Shuffle teams" disabled=auto_pending
                                    on_confirm=move |()| { auto_assign.dispatch(AdminAutoAssignTeams { game_id }); } />
                            }.into_any()
                        } else {
                            // Once the game has started, nobody already on a team moves.
                            view! {
                                <button type="button" disabled=auto_pending class="btn-secondary"
                                    on:click=move |_| { auto_assign.dispatch(AdminAutoAssignTeams { game_id }); }>
                                    "Place players without a team"
                                </button>
                            }.into_any()
                        }}
                    </div>
                    {(setup && alloc_rule == TeamAllocRule::Auto).then(|| view! {
                        <p class="field-hint">"Shuffle before taking team photos. Start keeps these teams and places anyone still waiting."</p>
                    })}
                    <ActionForm action=create_team attr:class="space-y-2">
                        <input type="hidden" name="game_id" value=game_id.to_string() />
                        <TeamNameField name=new_team_name pending=create_pending at_limit=at_limit />
                    </ActionForm>

                    {failure(create_team.value())}
                    {failure(delete_team.value())}
                    {failure(auto_assign.value())}
                    {failure(verify_player.value())}
                    {failure(kick_player.value())}

                    {move || {
                        let teams = team_options();
                        let players = players();
                        if teams.is_empty() {
                            view! {
                                <p class="empty-state">"No teams yet. Create one above, or shuffle everyone into teams."</p>
                            }.into_any()
                        } else {
                            view! {
                                <div class="space-y-2.5">
                                    {teams
                                        .into_iter()
                                        .map(|team| {
                                            let tid = team.id;
                                            let delete_title = format!("Delete {}?", team.team_name);
                                            let members = players
                                                .iter()
                                                .filter(|p| p.team_id == Some(tid))
                                                .map(|p| (p.id, p.player_name.clone()))
                                                .collect();

                                            view! {
                                                <div class="panel-row flex-wrap">
                                                    <div class="flex items-center gap-3 min-w-0">
                                                        <TeamPhoto team_id=tid />
                                                        <div class="min-w-0 space-y-1">
                                                            <TeamMembers name=team.team_name members=members />
                                                            {move || roster.with(|r| {
                                                                let r = r.as_ref()?.as_ref().ok()?;
                                                                (setup && !r.photos.contains_key(&tid)).then(|| view! {
                                                                    <p class="field-hint">"No team photo yet"</p>
                                                                })
                                                            })}
                                                        </div>
                                                    </div>
                                                    {setup.then(|| view! {
                                                        <Confirm label="Delete" title=delete_title
                                                            text="Its players stay in the game without a team."
                                                            action="Delete team" disabled=delete_pending
                                                            on_confirm=move |()| { delete_team.dispatch(AdminDeleteTeam { team_id: tid }); } />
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

                <section id="players" class="card space-y-4">
                    <div>
                        <h2 class="section-title">"Players"</h2>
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
                    {failure(assign_player.value())}
                    <div class="space-y-2">
                        <Show when=move || roster.with(|r| matches!(r, Some(Ok(data)) if data.players.is_empty()))>
                            <p class="empty-state">"No players have joined this game yet."</p>
                        </Show>
                        // A player's team isn't in the key: changing it leaves the
                        // row, and the keyboard's place in it, alone.
                        <For
                            each=players
                            key=|p| (p.id, p.number_confirmed, p.phone_number.clone(), p.player_name.clone())
                            let:p
                        >
                            {
                                let pid = p.id;
                                let team = Memo::new(move |_| {
                                    players().into_iter().find(|p| p.id == pid).and_then(|p| p.team_id)
                                });
                                // What the list shows: the player's team, or the one
                                // just picked. A refused pick goes back.
                                let choice = RwSignal::new(team.get_untracked());
                                Effect::new(move |_| choice.set(team.get()));
                                Effect::new(move |_| {
                                    if matches!(assign_player.value().get(), Some(Err(_))) {
                                        choice.set(team.get_untracked());
                                    }
                                });
                                let team_label = format!("Team for {}", p.player_name);
                                let kick_title = format!("Remove {}?", p.player_name);

                                view! {
                                    <div class="panel-row flex-wrap gap-2 py-2">
                                        <div class="min-w-20 flex-1">
                                            <p class="truncate font-medium text-slate-100">{p.player_name}</p>
                                            <p class="meta-text">{p.phone_number}</p>
                                        </div>
                                        {(!p.number_confirmed).then(|| view! {
                                            <button
                                                type="button"
                                                disabled=verify_pending
                                                class="btn-ghost text-amber-200"
                                                title="Their number isn't confirmed. Confirm it for them."
                                                on:click=move |_| {
                                                    verify_player.dispatch(AdminVerifyPlayer { player_id: pid });
                                                }
                                            >
                                                "Verify"
                                            </button>
                                        })}
                                        <select
                                            aria-label=team_label
                                            class="input w-34 px-2.5 sm:w-44"
                                            prop:value=move || choice.get().map(|id| id.to_string()).unwrap_or_default()
                                            on:change=move |ev| {
                                                let team_id = event_target_value(&ev).parse::<i64>().ok();
                                                choice.set(team_id);
                                                assign_player.dispatch(AdminAssignPlayer { game_id, player_id: pid, team_id });
                                            }
                                        >
                                            <option value="" selected=team.get_untracked().is_none()>"No team"</option>
                                            <For each=team_options key=|t| t.id let:t>
                                                <option value=t.id.to_string() selected=team.get_untracked() == Some(t.id)>
                                                    {t.team_name}
                                                </option>
                                            </For>
                                        </select>
                                        <Confirm label="✕" called=kick_title.trim_end_matches('?').to_string() title=kick_title.clone()
                                            text=if setup {
                                                "This signs the player out and deletes their sign-up. They can join again until the game starts."
                                            } else {
                                                "This signs the player out and deletes their sign-up. They can't join again now the game has started."
                                            }
                                            action="Remove player" disabled=kick_pending
                                            on_confirm=move |()| { kick_player.dispatch(AdminKickPlayer { player_id: pid }); } />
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

/// Open the uncropped photo full screen, including from inside a team sheet.
#[component]
pub(super) fn TeamPhoto(team_id: i64) -> impl IntoView {
    let roster = expect_context::<AdminRoster>();
    let photo = Memo::new(move |_| roster.with(|r| {
        let roster = r.as_ref()?.as_ref().ok()?;
        let version = roster.photos.get(&team_id)?;
        let team = roster.teams.iter().find(|t| t.id == team_id)?;
        Some((
            format!("/api/team-photo/{}/{team_id}/{version}", team.game_id),
            format!("Team photo of {}", team.team_name),
        ))
    }));
    move || photo.get().map(|(src, alt)| view! {
        <crate::ui::photo::Photo src=src alt=alt class="team-photo" lazy=true />
    })
}

/// Put the sender first. Other teams are useful for identifying someone
/// else in the evidence, regardless of which pack asked for it.
#[component]
pub(super) fn ReviewPhotos(team_id: i64, hunted: Option<i64>) -> impl IntoView {
    let roster = expect_context::<AdminRoster>();
    let photos = Memo::new(move |_| roster.with(|r| {
        let Some(Ok(roster)) = r else { return Vec::new() };
        let mut teams = roster.teams.iter()
            .filter(|team| roster.photos.contains_key(&team.id))
            .map(|team| (team.id, team.team_name.clone())).collect::<Vec<_>>();
        teams.sort_by_key(|(id, _)| *id != team_id);
        teams
    }));
    move || (!photos.with(Vec::is_empty)).then(|| view! {
        <div class="space-y-1">
            <p class="field-label">"Team photos"</p>
            <div class="flex gap-2 overflow-x-auto pb-1">
                {photos.get().into_iter().map(|(id, name)| view! {
                    <figure class="team-reference">
                        <TeamPhoto team_id=id />
                        <figcaption>
                            {name}
                            {(hunted == Some(id)).then(|| view! { <span class="block text-amber-300">"Hunted"</span> })}
                        </figcaption>
                    </figure>
                }).collect_view()}
            </div>
        </div>
    })
}
