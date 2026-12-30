//! A team's sheet: tap a team on the scoreboard and everything the Gamemaster
//! does to one team is here. It rises from the bottom on a phone and slides in
//! from the right on a wider screen. Tapping the backdrop, Escape or ✕ closes it.
use std::sync::Arc;

use leptos::{html, prelude::*};

use super::{
    forms::{AdjustForm, TimerForm},
    teams::TeamPhoto,
    GmScreens, SheetParts, SheetTeam,
};
use crate::{
    model::GameStatus,
    ui::{screens::screens, LiveGame},
};

/// A form on the sheet, by its place in the row of tabs. The game's own come
/// first.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Own(usize),
    Adjust,
    Timer,
}

#[component]
pub fn TeamSheet(game: LiveGame, team: RwSignal<Option<i64>>, own: StoredValue<Arc<dyn GmScreens>>) -> impl IntoView {
    let game_id = game.id;
    let dialog = NodeRef::<html::Dialog>::new();
    // The section stays as it was between teams, so the Gamemaster can give
    // several teams the same reward in a row.
    let section = RwSignal::new(Section::Own(0));

    Effect::new(move |_| {
        let open = team.get().is_some();
        #[cfg(feature = "hydrate")]
        if let Some(dialog) = dialog.get() {
            if open && !dialog.open() {
                let _ = dialog.show_modal();
            } else if !open && dialog.open() {
                dialog.close();
            }
        }
        #[cfg(not(feature = "hydrate"))]
        let _ = (open, dialog);
    });
    let close = move || team.set(None);

    let status = Memo::new(move |_| game.scores.with(|r| match r {
        Some(Ok(sb)) => Some(sb.status),
        _ => None,
    }));
    let in_play = move || matches!(status.get(), Some(GameStatus::Running | GameStatus::Paused));
    let score = Memo::new(move |_| {
        let id = team.get()?;
        game.scores.with(|r| match r {
            Some(Ok(sb)) => sb.teams.iter().find(|t| t.team_id == id).cloned().map(|t| (t, sb.server_now)),
            _ => None,
        })
    });
    let others = Signal::derive(move || {
        let id = team.get();
        game.scores.with(|r| match r {
            Some(Ok(sb)) => {
                let mut teams: Vec<_> = sb.teams.iter().filter(|t| Some(t.team_id) != id)
                    .map(|t| (t.team_id, t.team_name.clone())).collect();
                teams.sort_unstable_by_key(|t| t.0);
                teams
            }
            _ => Vec::new(),
        })
    });

    // Only a different team rebuilds the sheet; the scores refresh its header.
    let team_id = Memo::new(move |_| team.get());
    let score_name = StoredValue::new(format!("Cash & {}", screens().words().score));

    view! {
        <dialog node_ref=dialog class="team-sheet" aria-labelledby="team-sheet-title"
            on:close=move |_| close()
            // A click on the dialog itself, not its contents, is the backdrop.
            on:click=move |ev| {
                #[cfg(feature = "hydrate")]
                {
                    use wasm_bindgen::JsCast;
                    if ev.target().is_some_and(|t| t.has_type::<web_sys::HtmlDialogElement>()) {
                        close();
                    }
                }
                #[cfg(not(feature = "hydrate"))]
                let _ = ev;
            }>
            {move || team_id.get().map(|team_id| {
                let SheetParts { marks, note, actions, failure, forms } = untrack(|| own.with_value(|own| own.sheet(SheetTeam {
                    game,
                    id: team_id,
                    status,
                    score: Signal::derive(move || score.with(|s| s.as_ref().map(|(t, _)| t.clone()))),
                    close: Callback::new(move |()| close()),
                })));
                let own_forms = forms.len();
                let labels = StoredValue::new(forms.iter().map(|(label, _)| *label).collect::<Vec<_>>());
                let sections = move || {
                    let mut list: Vec<_> = labels.with_value(|labels| {
                        labels.iter().enumerate().map(|(i, label)| (Section::Own(i), label.to_string())).collect()
                    });
                    list.push((Section::Adjust, score_name.get_value()));
                    if in_play() {
                        list.push((Section::Timer, "Timer".to_string()));
                    }
                    list
                };
                // Fall back to the first section when the open one isn't there:
                // a finished game has no timers. A memo, so a status change that
                // keeps the section doesn't remount it.
                let shown = Memo::new(move |_| match section.get() {
                    Section::Timer if in_play() => Section::Timer,
                    Section::Own(i) if i < own_forms => Section::Own(i),
                    Section::Timer | Section::Own(_) if own_forms > 0 => Section::Own(0),
                    _ => Section::Adjust,
                });
                view! {
                    <header class="sheet-header">
                        <div class="sheet-grip" aria-hidden="true"></div>
                        <div class="flex items-start gap-3">
                            <TeamPhoto team_id=team_id />
                            <div class="min-w-0 flex-1 space-y-1">
                                <div class="flex flex-wrap items-center gap-2">
                                    <h2 id="team-sheet-title" class="section-title truncate">
                                        {move || score.with(|s| s.as_ref().map(|(t, _)| t.team_name.clone()))}
                                    </h2>
                                    {marks}
                                </div>
                                <p class="meta-text">
                                    <span class="timer text-base text-slate-100">{move || score.with(|s| s.as_ref().map(|(t, snapshot_now)| {
                                        screens().score(t.total(game.now.get().max(*snapshot_now)))
                                    }))}</span>
                                    {move || score.with(|s| s.as_ref().and_then(|(t, _)| t.cash).map(|c| format!(" · ${c}")))}
                                    {move || note.and_then(|note| note.get()).map(|note| format!(" · {note}"))}
                                </p>
                            </div>
                            <button type="button" class="btn-ghost" aria-label="Close" on:click=move |_| close()>"✕"</button>
                        </div>
                        {actions.map(|actions| view! { <div class="flex flex-wrap gap-2">{actions}</div> })}
                        {failure}
                        <div role="tablist" aria-label="Actions" class="tab-bar">
                            {move || sections().into_iter().map(|(s, label)| view! {
                                <button type="button" role="tab" aria-selected=move || (shown.get() == s).to_string()
                                    class=move || if shown.get() == s { "tab-active" } else { "tab" }
                                    on:click=move |_| section.set(s)>{label}</button>
                            }).collect_view()}
                        </div>
                    </header>
                    <div class="sheet-body">
                        {move || match shown.get() {
                            Section::Own(i) => forms[i].1.run(),
                            Section::Adjust => view! { <AdjustForm game_id=game_id team_id=team_id /> }.into_any(),
                            Section::Timer => view! { <TimerForm game_id=game_id team_id=team_id others=others /> }.into_any(),
                        }}
                    </div>
                }
            })}
        </dialog>
    }
}
