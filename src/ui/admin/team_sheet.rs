//! A team's sheet: tap a team on the scoreboard and everything the Gamemaster
//! does to one team is here. It rises from the bottom on a phone and slides in
//! from the right on a wider screen. Tapping the backdrop, Escape or ✕ closes it.
use leptos::{html, prelude::*};
use leptos_router::{
    hooks::{use_location, use_navigate},
    NavigateOptions,
};

use crate::{
    api::ledger::AdminSetHunted,
    models::{GameStatus, ServerEvent, TeamScore},
    ui::{
        admin::controls::{plural, AdjustForm, MessageForm, TimerForm},
        error_text,
        events::use_live_events,
        live_game::LiveGame,
        scoreboard::format_duration,
    },
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Message,
    Adjust,
    Timer,
}

#[component]
pub fn TeamSheet(game: LiveGame, team: RwSignal<Option<i64>>) -> impl IntoView {
    let game_id = game.id;
    let dialog = NodeRef::<html::Dialog>::new();
    let live = use_live_events();
    let give_box = ServerAction::<AdminSetHunted>::new();
    live.after_write(give_box.value(), ServerEvent::Handoff { game_id });
    let confirming = RwSignal::new(false);
    // The section stays as it was between teams, so the Gamemaster can give
    // several teams the same reward in a row.
    let section = RwSignal::new(Section::Message);

    Effect::new(move |_| {
        let open = team.get().is_some();
        confirming.set(false);
        give_box.value().set(None);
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

    let navigate = use_navigate();
    let path = use_location().pathname;
    let open_hand = Callback::new(move |team_id: i64| {
        close();
        navigate(
            &format!("{}?tab=cards&team={team_id}", path.get_untracked()),
            NavigateOptions { replace: true, scroll: false, ..Default::default() },
        );
    });
    let sections = move || {
        let mut list = vec![(Section::Message, "Message"), (Section::Adjust, "Cash & time")];
        if in_play() {
            list.push((Section::Timer, "Timer"));
        }
        list
    };
    // A finished game has no timers, so fall back to the first section.
    // A memo, so a status change that keeps the section doesn't remount it.
    let shown = Memo::new(move |_| {
        let s = section.get();
        if s == Section::Timer && !in_play() { Section::Message } else { s }
    });
    // Only a different team rebuilds the sheet; the scores refresh its header.
    let team_id = Memo::new(move |_| team.get());
    let stat = move |f: fn(&TeamScore) -> Option<String>| move || score.with(|s| s.as_ref().and_then(|(t, _)| f(t)));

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
                let hunted = move || score.with(|s| s.as_ref().is_some_and(|(t, _)| t.is_hunted));
                let can_give = move || in_play() && !hunted();
                view! {
                    <header class="sheet-header">
                        <div class="sheet-grip" aria-hidden="true"></div>
                        <div class="flex items-start gap-3">
                            <div class="min-w-0 flex-1 space-y-1">
                                <div class="flex flex-wrap items-center gap-2">
                                    <h2 id="team-sheet-title" class="section-title truncate">
                                        {stat(|t| Some(t.team_name.clone()))}
                                    </h2>
                                    <span class="badge-amber" hidden=move || !hunted() || status.get() == Some(GameStatus::Completed)>"Hunted"</span>
                                    {move || stat(|t| (t.active_curse_count > 0)
                                        .then(|| plural(t.active_curse_count as usize, "curse", "curses")))()
                                        .map(|text| view! { <span class="badge-rose">{text}</span> })}
                                </div>
                                <p class="meta-text">
                                    <span class="timer text-base text-slate-100">{move || score.with(|s| s.as_ref().map(|(t, snapshot_now)| {
                                        format_duration(t.total_secs(game.now.get().max(*snapshot_now)))
                                    }))}</span>
                                    {stat(|t| t.cash.map(|c| format!(" · ${c}")))}
                                    {stat(|t| Some(format!(" · {}", plural(t.hold_count as usize, "hold", "holds"))))}
                                </p>
                            </div>
                            <button type="button" class="btn-ghost" aria-label="Close" on:click=move |_| close()>"✕"</button>
                        </div>
                        <div class="flex flex-wrap gap-2">
                            {move || can_give().then(|| view! {
                                {move || if confirming.get() {
                                    view! {
                                        <button type="button" class="btn-warning" disabled=give_box.pending()
                                            on:click=move |_| {
                                                confirming.set(false);
                                                give_box.dispatch(AdminSetHunted { game_id, team_id });
                                            }>"Confirm: give them the Box"</button>
                                        <button type="button" class="btn-ghost" on:click=move |_| confirming.set(false)>"Cancel"</button>
                                    }.into_any()
                                } else {
                                    view! {
                                        <button type="button" class="btn-secondary" disabled=give_box.pending()
                                            on:click=move |_| confirming.set(true)>"Give Box"</button>
                                    }.into_any()
                                }}
                            })}
                            <button type="button" class="btn-secondary" on:click=move |_| open_hand.run(team_id)>"Hand & grant →"</button>
                        </div>
                        {move || give_box.value().get().and_then(Result::err).map(|e| view! {
                            <p class="alert-error" role="alert">{error_text(&e)}</p>
                        })}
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
                            Section::Message => view! { <MessageForm game_id=game_id team_id=team_id /> }.into_any(),
                            Section::Adjust => view! { <AdjustForm game_id=game_id team_id=team_id /> }.into_any(),
                            Section::Timer => view! { <TimerForm game_id=game_id team_id=team_id others=others /> }.into_any(),
                        }}
                    </div>
                }
            })}
        </dialog>
    }
}
