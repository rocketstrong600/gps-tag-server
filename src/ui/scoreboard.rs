use std::collections::HashMap;

use leptos::prelude::*;

use crate::{
    api::ledger::{AdminAdjustTeamLedger, AdminSetHunted},
    models::{GameStatus, ServerEvent, TeamScore},
    ui::{admin::controls::AdjustmentForm, events::use_live_events, live_game::LiveGame},
};

pub fn format_duration(total_secs: i64) -> String {
    let s = total_secs.max(0);
    let hours = s / 3600;
    let mins = (s % 3600) / 60;
    let secs = s % 60;
    if hours > 0 {
        format!("{hours}:{mins:02}:{secs:02}")
    } else {
        format!("{mins:02}:{secs:02}")
    }
}

// Team ID gives tied rows a stable display order, never a winning margin.
fn standings(mut scores: Vec<(i64, i64)>) -> Vec<(i64, usize)> {
    scores.sort_by_key(|&(id, seconds)| (std::cmp::Reverse(seconds), id));
    let mut previous = None;
    let mut rank = 0;
    scores
        .into_iter()
        .enumerate()
        .map(|(index, (id, seconds))| {
            if previous != Some(seconds) {
                rank = index + 1;
                previous = Some(seconds);
            }
            (id, rank)
        })
        .collect()
}

#[component]
pub fn ScoreboardUI(game: LiveGame, my_team_id: Option<i64>) -> impl IntoView {
    let LiveGame {
        id: game_id,
        admin: allow_admin_handoff,
        scores: scoreboard,
        now: now_secs,
        ..
    } = game;
    let live = use_live_events();
    let set_hunted = ServerAction::<AdminSetHunted>::new();
    let adjust_ledger = ServerAction::<AdminAdjustTeamLedger>::new();
    let handoff_pending = set_hunted.pending();
    let confirm_handoff_tid = RwSignal::new(Option::<i64>::None);

    live.after_write(set_hunted.value(), ServerEvent::Handoff { game_id });
    live.after_write(
        adjust_ledger.value(),
        ServerEvent::ScoresChanged { game_id },
    );

    view! {
        <section class="card space-y-5">
            <div class="flex items-center justify-between gap-2">
                <h2 class="section-title">"Scoreboard"</h2>
                <span class="meta-text">"Total time"</span>
            </div>

            {move || match set_hunted.value().get() {
                Some(Err(e)) => {
                    view! { <div class="alert-error">{format!("{e}")}</div> }.into_any()
                }
                _ => ().into_any(),
            }}

            <Transition fallback=|| view! { <p class="loading-text">"Loading scoreboard..."</p> }>
                {move || {
                    scoreboard.get().map(|res| match res {
                        Ok(sb) => {
                            let status = sb.status;
                            let snapshot_now = sb.server_now;
                            let can_handoff = allow_admin_handoff
                                && matches!(status, GameStatus::Running | GameStatus::Paused);
                            view! {
                                <div class="space-y-5">
                                    {if sb.teams.is_empty() {
                                        view! {
                                            <p class="empty-state">"No teams in this game."</p>
                                        }
                                            .into_any()
                                    } else {
                                        let teams_map: HashMap<i64, TeamScore> = sb
                                            .teams
                                            .into_iter()
                                            .map(|t| (t.team_id, t))
                                            .collect();
                                        let teams_store = StoredValue::new(teams_map);

                                        let rankings = Memo::new(move |_| {
                                            let now = now_secs.get().max(snapshot_now);
                                            teams_store.with_value(|teams| standings(teams.values()
                                                .map(|t| (t.team_id, t.total_secs(now))).collect()))
                                        });
                                        let first_place = move |tid| rankings.with_untracked(|rows| {
                                            if status != GameStatus::Completed || !rows.contains(&(tid, 1)) {
                                                None
                                            } else if rows.get(1).is_some_and(|(_, rank)| *rank == 1) {
                                                Some("Tied for first")
                                            } else {
                                                Some("Winner")
                                            }
                                        });

                                        view! {
                                            <div class="space-y-2.5">
                                                <For
                                                    each=move || rankings.with(|rows| rows.iter().map(|&(id, _)| id).collect::<Vec<_>>())
                                                    key=|tid| *tid
                                                    let:tid
                                                >
                                                    {
                                                        let team = teams_store.with_value(|m| {
                                                            m.get(&tid).cloned()
                                                        });
                                                        team.map(|team| {
                                                            let is_mine = my_team_id == Some(tid);
                                                            let is_hunted = team.is_hunted;
                                                            let timing = team.clone();
                                                            let bonus_secs = team.bonus_secs;
                                                            let cash = team.cash;
                                                            let active_curses = team.active_curse_count;
                                                            let result = first_place(tid);
                                                            let row_class = if is_hunted && status != GameStatus::Completed {
                                                                "panel-row border-amber-500/50 bg-amber-500/10"
                                                            } else if result.is_some() {
                                                                "panel-row-active"
                                                            } else if is_mine {
                                                                "panel-row-selected"
                                                            } else {
                                                                "panel-row"
                                                            };

                                                            let holds_text = if team.hold_count == 1 {
                                                                "1 hold".to_string()
                                                            } else {
                                                                format!("{} holds", team.hold_count)
                                                            };
                                                            let bonus_text = if bonus_secs > 0 {
                                                                format!(" · +{} bonus", format_duration(bonus_secs))
                                                            } else if bonus_secs < 0 {
                                                                format!(" · -{} penalty", format_duration(bonus_secs.abs()))
                                                            } else {
                                                                String::new()
                                                            };

                                                            view! {
                                                                <div class=row_class>
                                                                    <div class="min-w-0 space-y-1">
                                                                        <div class="flex flex-wrap items-center gap-2">
                                                                            <span class="meta-text">
                                                                                {move || {
                                                                                    let rank = rankings.with(|rows| rows.iter().find(|(id, _)| *id == tid).map_or(1, |(_, rank)| *rank));
                                                                                    format!("#{rank}")
                                                                                }}
                                                                            </span>
                                                                            <span class="font-semibold text-slate-100">
                                                                                {team.team_name}
                                                                            </span>
                                                                            {(is_hunted && status != GameStatus::Completed).then(|| {
                                                                                view! {
                                                                                    <span class="badge-amber">
                                                                                        {if status == GameStatus::Running {
                                                                                            view! {
                                                                                                <span class="status-dot-amber animate-pulse"></span>
                                                                                            }
                                                                                                .into_any()
                                                                                        } else {
                                                                                            view! {
                                                                                                <span class="status-dot-amber"></span>
                                                                                            }
                                                                                                .into_any()
                                                                                        }}
                                                                                        "Hunted"
                                                                                    </span>
                                                                                }
                                                                            })}
                                                                            {result.map(|label| {
                                                                                view! { <span class="badge-emerald">{label}</span> }
                                                                            })}
                                                                            {is_mine.then(|| {
                                                                                view! { <span class="badge-cyan">"You"</span> }
                                                                            })}
                                                                            {cash.map(|c| {
                                                                                view! {
                                                                                    <span class="badge-emerald font-mono">
                                                                                        {format!("${c}")}
                                                                                    </span>
                                                                                }
                                                                            })}
                                                                            {(active_curses > 0 && status != GameStatus::Completed).then(|| {
                                                                                let label = if active_curses == 1 {
                                                                                    "1 curse".to_string()
                                                                                } else {
                                                                                    format!("{active_curses} curses")
                                                                                };
                                                                                view! {
                                                                                    <span class="badge-rose" title="Curse details are anonymised until expiry">
                                                                                        {label}
                                                                                    </span>
                                                                                }
                                                                            })}
                                                                        </div>
                                                                        <p class="meta-text">
                                                                            {format!("{holds_text}{bonus_text}")}
                                                                        </p>
                                                                    </div>

                                                                    <div class="flex shrink-0 flex-col items-end gap-2">
                                                                        <span class="timer text-xl">
                                                                            {move || {
                                                                                let now = now_secs.get().max(snapshot_now);
                                                                                format_duration(timing.total_secs(now))
                                                                            }}
                                                                        </span>

                                                                        {(can_handoff && !is_hunted).then(|| {
                                                                            view! {
                                                                                {move || {
                                                                                    if confirm_handoff_tid.get() == Some(tid) {
                                                                                        view! {
                                                                                            <div class="flex flex-col items-stretch gap-1.5 sm:flex-row">
                                                                                                <button
                                                                                                    type="button"
                                                                                                    disabled=handoff_pending
                                                                                                    class="btn-warning py-1 px-2.5 text-xs"
                                                                                                    on:click=move |_| {
                                                                                                        confirm_handoff_tid.set(None);
                                                                                                        set_hunted.dispatch(AdminSetHunted {
                                                                                                            game_id,
                                                                                                            team_id: tid,
                                                                                                        });
                                                                                                    }
                                                                                                >
                                                                                                    "Confirm"
                                                                                                </button>
                                                                                                <button
                                                                                                    type="button"
                                                                                                    class="btn-ghost py-1 px-2 text-xs"
                                                                                                    on:click=move |_| confirm_handoff_tid.set(None)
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
                                                                                                disabled=handoff_pending
                                                                                                class="btn-ghost"
                                                                                                on:click=move |_| confirm_handoff_tid.set(Some(tid))
                                                                                            >
                                                                                                "Give Box"
                                                                                            </button>
                                                                                        }
                                                                                        .into_any()
                                                                                    }
                                                                                }}
                                                                            }
                                                                        })}
                                                                    </div>
                                                                </div>
                                                            }
                                                        })
                                                    }
                                                </For>
                                            </div>
                                        }
                                            .into_any()
                                    }}
                                </div>
                            }
                                .into_any()
                        }
                        Err(e) => {
                            view! {
                                <div class="alert-error">
                                    {format!("Could not load scoreboard: {e}")}
                                </div>
                            }
                                .into_any()
                        }
                    })
                }}
                {allow_admin_handoff.then(|| {
                    let teams = Signal::derive(move || scoreboard.with(|result| {
                        match result {
                            Some(Ok(sb)) => sb.teams.iter().map(|t| (t.team_id, t.team_name.clone())).collect::<Vec<_>>(),
                            _ => Vec::new(),
                        }
                    }));
                    view! {
                        <Show when=move || !teams.with(Vec::is_empty)>
                            <AdjustmentForm game_id=game_id teams=teams action=adjust_ledger />
                        </Show>
                    }
                })}
            </Transition>
        </section>
    }
}

#[cfg(test)]
mod tests {
    use super::standings;

    #[test]
    fn a_tie_including_zero_has_shared_rank() {
        assert_eq!(
            standings(vec![(5, 19), (2, 3), (3, 19)]),
            vec![(3, 1), (5, 1), (2, 3)]
        );
        assert_eq!(standings(vec![(2, 0), (1, 0)]), vec![(1, 1), (2, 1)]);
    }
}
