use std::collections::HashMap;

use leptos::prelude::*;

use crate::{
    duration::format_duration,
    models::{GameStatus, TeamScore},
    ui::live_game::LiveGame,
};
use ui_kit::error_note;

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
pub fn ScoreboardUI(
    game: LiveGame,
    my_team_id: Option<i64>,
    /// Makes each row a button that opens that team, for the Gamemaster.
    #[prop(optional)]
    on_team: Option<Callback<i64>>,
    /// Each team's players, to list under its name.
    #[prop(optional, into)]
    players: Option<Signal<HashMap<i64, Vec<String>>>>,
) -> impl IntoView {
    let LiveGame {
        scores: scoreboard,
        now: now_secs,
        ..
    } = game;

    view! {
        <section class="card space-y-5">
            <div class="flex items-center justify-between gap-2">
                <h2 class="section-title">"Scoreboard"</h2>
                <span class="meta-text">"Total time"</span>
            </div>

            <Transition fallback=|| view! { <p class="loading-text">"Loading scoreboard…"</p> }>
                {move || {
                    scoreboard.get().map(|res| match res {
                        Ok(sb) => {
                            let status = sb.status;
                            let snapshot_now = sb.server_now;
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

                                                            let open = move || if let Some(open) = on_team { open.run(tid) };
                                                            view! {
                                                                <div class=row_class
                                                                    class:row-button=on_team.is_some()
                                                                    role=on_team.map(|_| "button")
                                                                    tabindex=on_team.map(|_| "0")
                                                                    aria-haspopup=on_team.map(|_| "dialog")
                                                                    on:click=move |_| open()
                                                                    on:keydown=move |ev| {
                                                                        if on_team.is_some() && matches!(ev.key().as_str(), "Enter" | " ") {
                                                                            ev.prevent_default();
                                                                            open();
                                                                        }
                                                                    }>
                                                                    <div class="min-w-0 space-y-1">
                                                                        <div class="flex flex-wrap items-center gap-2">
                                                                            <span class="flex min-w-0 items-center gap-2">
                                                                                <span class="meta-text shrink-0">
                                                                                    {move || {
                                                                                        let rank = rankings.with(|rows| rows.iter().find(|(id, _)| *id == tid).map_or(1, |(_, rank)| *rank));
                                                                                        format!("#{rank}")
                                                                                    }}
                                                                                </span>
                                                                                <flow::ui::TeamBubble team_id=tid />
                                                                                <span class="font-semibold text-slate-100 wrap-anywhere">
                                                                                    {team.team_name}
                                                                                </span>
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
                                                                        {players.map(|players| view! {
                                                                            <p class="text-xs text-slate-300">
                                                                                {move || players.with(|p| p.get(&tid).map(|names| names.join(", ")))}
                                                                            </p>
                                                                        })}
                                                                        <p class="meta-text">
                                                                            {format!("{holds_text}{bonus_text}")}
                                                                        </p>
                                                                    </div>

                                                                    <div class="flex shrink-0 items-center gap-2">
                                                                        <span class="timer text-xl">
                                                                            {move || {
                                                                                let now = now_secs.get().max(snapshot_now);
                                                                                format_duration(timing.total_secs(now))
                                                                            }}
                                                                        </span>

                                                                        {on_team.is_some().then(|| view! {
                                                                            <span class="row-chevron" aria-hidden="true">"›"</span>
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
                        Err(e) => error_note(&e),
                    })
                }}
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
