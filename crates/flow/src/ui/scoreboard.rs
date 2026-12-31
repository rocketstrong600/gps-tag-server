use std::collections::HashMap;

use leptos::prelude::*;

use super::{screens::screens, LiveGame, TeamPicture};
use crate::model::{GameStatus, Scoreboard};
use ui_kit::error_note;

// Team ID gives tied rows a stable display order, never a winning margin.
fn standings(mut scores: Vec<(i64, i64)>) -> Vec<(i64, usize)> {
    scores.sort_by_key(|&(id, score)| (std::cmp::Reverse(score), id));
    let mut previous = None;
    let mut rank = 0;
    scores
        .into_iter()
        .enumerate()
        .map(|(index, (id, score))| {
            if previous != Some(score) {
                rank = index + 1;
                previous = Some(score);
            }
            (id, rank)
        })
        .collect()
}

/// Every team's place and score, as it changes.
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
    let LiveGame { scores, now, .. } = game;
    let screens = StoredValue::new(screens());
    let rows = move |board: Scoreboard| {
        let (status, snapshot_now) = (board.status, board.server_now);
        let now = move || now.get().max(snapshot_now);
        let board = StoredValue::new(board);
        let rankings = Memo::new(move |_| {
            let now = now();
            standings(board.with_value(|b| b.teams.iter().map(|t| (t.team_id, t.total(now))).collect()))
        });
        let first_place = move |team| {
            rankings.with_untracked(|rows| {
                if status != GameStatus::Completed || !rows.contains(&(team, 1)) {
                    None
                } else if rows.get(1).is_some_and(|(_, rank)| *rank == 1) {
                    Some("Tied for first")
                } else {
                    Some("Winner")
                }
            })
        };
        let row = move |id: i64| {
            let (team, own) = board.with_value(|board| {
                let team = board.teams.iter().find(|t| t.team_id == id)?;
                Some((team.clone(), screens.with_value(|screens| screens.score_row(board, team))))
            })?;
            let is_mine = my_team_id == Some(id);
            let result = first_place(id);
            let class = if own.bright {
                "panel-row border-amber-500/50 bg-amber-500/10"
            } else if result.is_some() {
                "panel-row-active"
            } else if is_mine {
                "panel-row-selected"
            } else {
                "panel-row"
            };
            let (name, cash) = (team.team_name.clone(), team.cash);
            let open = move || if let Some(open) = on_team { open.run(id) };
            let rank = move || rankings.with(|rows| rows.iter().find(|(team, _)| *team == id).map_or(1, |(_, rank)| *rank));
            Some(view! {
                <div class=class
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
                    <TeamPicture team_id=id name=name.clone() />
                    <div class="min-w-0 flex-1 space-y-1">
                        <div class="flex flex-wrap items-center gap-2">
                            <span class="flex min-w-0 items-center gap-2">
                                <span class="meta-text shrink-0">{move || format!("#{}", rank())}</span>
                                <span class="font-semibold text-slate-100 wrap-anywhere">{name}</span>
                            </span>
                            {own.first}
                            {result.map(|label| view! { <span class="badge-emerald">{label}</span> })}
                            {is_mine.then(|| view! { <span class="badge-cyan">"You"</span> })}
                            {cash.map(|cash| view! { <span class="badge-emerald font-mono">{format!("${cash}")}</span> })}
                            {own.last}
                        </div>
                        {players.map(|players| view! {
                            <p class="text-xs text-slate-300">
                                {move || players.with(|p| p.get(&id).map(|names| names.join(", ")))}
                            </p>
                        })}
                        {own.note.map(|note| view! { <p class="meta-text">{note}</p> })}
                    </div>

                    <div class="flex shrink-0 items-center gap-2">
                        <span class="timer text-xl">{move || screens.with_value(|s| s.score(team.total(now())))}</span>
                        {on_team.is_some().then(|| view! { <span class="row-chevron" aria-hidden="true">"›"</span> })}
                    </div>
                </div>
            })
        };
        view! {
            <div class="space-y-2.5">
                <For each=move || rankings.with(|rows| rows.iter().map(|&(id, _)| id).collect::<Vec<_>>())
                    key=|id| *id let:id>
                    {row(id)}
                </For>
            </div>
        }
    };

    view! {
        <section class="card space-y-5">
            <div class="flex items-center justify-between gap-2">
                <h2 class="section-title">"Scoreboard"</h2>
                <span class="meta-text">{screens.with_value(|s| s.words().scores)}</span>
            </div>

            <Transition fallback=|| view! { <p class="loading-text">"Loading scoreboard…"</p> }>
                {move || {
                    scores.get().map(|board| match board {
                        Ok(board) => view! {
                            <div class="space-y-5">
                                {if board.teams.is_empty() {
                                    view! { <p class="empty-state">"No teams in this game."</p> }.into_any()
                                } else {
                                    rows(board).into_any()
                                }}
                            </div>
                        }
                        .into_any(),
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
