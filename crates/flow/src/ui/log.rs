use leptos::prelude::*;

use super::{gm::gm_words, screens::screens, LiveGame, TeamBubble};
use crate::{
    api::timers::AdminEndTimedEffect,
    duration::{ago, format_duration},
    events::FlowEvent,
    live::use_live_events,
    model::{LogEntry, TimerStatus, Tone, ECONOMY, EFFECT},
};
use ui_kit::{error_note, failure, Confirm};

fn tone_badge_class(tone: Tone) -> &'static str {
    match tone {
        Tone::Amber => "badge-amber",
        Tone::Emerald => "badge-emerald",
        Tone::Rose => "badge-rose",
        Tone::Cyan => "badge-cyan",
        Tone::Muted => "badge-muted",
    }
}

/// What a timer has left at `now`.
pub fn effect_timer(remaining: i64, started_at: Option<i64>, now: i64) -> String {
    match started_at {
        Some(start) => format_duration(remaining - (now - start).max(0)),
        None => format!("Paused · {}", format_duration(remaining)),
    }
}

/// What a team must do while a timer is on it, and what breaking that costs.
#[component]
pub fn EffectRules(instructions: Option<String>, consequence: Option<String>) -> impl IntoView {
    view! {
        {instructions.map(|text| view! { <p class="text-sm text-slate-100 whitespace-pre-line">{text}</p> })}
        {consequence.map(|text| view! {
            <p class="text-sm text-amber-200 whitespace-pre-line"><strong>"If broken · "</strong>{text}</p>
        })}
    }
}

/// What happened in the game, and the timers going.
#[component]
pub fn GameLogUI(
    game: LiveGame,
    /// List the effects running now above the log. A player's table shows
    /// their own on the cards and in the HUD instead.
    #[prop(default = true)]
    active_effects: bool,
) -> impl IntoView {
    let show_effects = active_effects;
    let breaking = gm_words().breaking;
    let LiveGame {
        id: game_id,
        admin: is_admin,
        log: snapshot,
        now: now_secs,
        ..
    } = game;
    let live = use_live_events();
    let end_effect = ServerAction::<AdminEndTimedEffect>::new();
    let end_pending = end_effect.pending();

    let filter = RwSignal::new(None::<&'static str>);
    let own = screens().log_filters().iter().map(|&(category, label)| (Some(category), label));
    let filters = [(None, "All")].into_iter().chain(own).chain([(Some(ECONOMY), "Economy"), (Some(EFFECT), "Effects")]);

    live.after_write(end_effect.value(), FlowEvent::EffectsChanged { game_id });

    view! {
        <section class="card space-y-5">
            <div class="flex flex-wrap items-center justify-between gap-2">
                <h2 class="section-title">"Log"</h2>
                <div class="flex flex-wrap items-center gap-1.5">
                    {filters
                    .into_iter()
                    .map(|(f, label)| {
                        view! {
                            <button
                                type="button"
                                class="chip"
                                aria-pressed=move || (filter.get() == f).to_string()
                                on:click=move |_| filter.set(f)
                            >
                                {label}
                            </button>
                        }
                    })
                    .collect_view()}
                </div>
            </div>

            {failure(end_effect.value())}

            <Transition fallback=|| view! { <p class="loading-text">"Loading log…"</p> }>
                {move || {
                    snapshot.get().map(|res| match res {
                        Ok(snap) => {
                            let snapshot_now = snap.server_now;
                            let active_effects = snap.active_effects;
                            let entries = snap.entries;
                            view! {
                                <div class="space-y-5">
                                    {(show_effects && !active_effects.is_empty()).then(|| {
                                        view! {
                                            <div class="space-y-2">
                                                <div class="flex items-center justify-between">
                                                    <p class="field-label">"Active effects"</p>
                                                    <span class="meta-text">
                                                        {active_effects.len()}
                                                    </span>
                                                </div>
                                                <div class="space-y-2">
                                                    {active_effects
                                                        .into_iter()
                                                        .map(|eff| {
                                                            let eff_id = eff.id;
                                                            let can_be_broken = eff.breakable;
                                                            let label = eff.label.clone();
                                                            let rem_base = eff.remaining_secs;
                                                            let started_at = eff.started_at;
                                                            let target = eff
                                                                .target_team_name
                                                                .unwrap_or_else(|| "All teams".to_string());
                                                            let caster_text = eff.origin.map(|origin| format!(" · {origin}")).unwrap_or_default();

                                                            view! {
                                                                <div class="panel-row flex-wrap">
                                                                    <div class="min-w-0 space-y-1">
                                                                        <div class="flex flex-wrap items-center gap-2">
                                                                            <span class=tone_badge_class(eff.tone)>
                                                                                {eff.badge}
                                                                            </span>
                                                                            <span class="font-semibold text-slate-100">
                                                                                {eff.label}
                                                                            </span>
                                                                        </div>
                                                                        <EffectRules instructions=eff.instructions consequence=eff.consequence />
                                                                        <p class="meta-text">
                                                                            {format!("Target: {target}{caster_text}")}
                                                                        </p>
                                                                    </div>

                                                                    <div class="flex flex-wrap items-center gap-2">
                                                                        <span class="timer text-sm text-amber-300">
                                                                            {move || {
                                                                                let now = now_secs.get().max(snapshot_now);
                                                                                if rem_base == 0 && started_at.is_none() {
                                                                                    "Until cleared".to_string()
                                                                                } else {
                                                                                    effect_timer(rem_base, started_at, now)
                                                                                }
                                                                            }}
                                                                        </span>

                                                                        {is_admin.then(|| {
                                                                            let end = move |status| {
                                                                                Callback::new(move |()| {
                                                                                    end_effect.dispatch(AdminEndTimedEffect { game_id, effect_id: eff_id, status });
                                                                                })
                                                                            };
                                                                            view! {
                                                                                {can_be_broken.then(|| view! {
                                                                                    <Confirm label="Broken" class="btn-ghost" title=format!("Did {target} break {label}?")
                                                                                        text=breaking
                                                                                        action="They broke it" disabled=end_pending on_confirm=end(TimerStatus::Violated) />
                                                                                })}
                                                                                <Confirm label="End now" class="btn-ghost" title=format!("End {label} now?")
                                                                                    text="It ends as if its time ran out, with any penalty that brings."
                                                                                    action="End now" disabled=end_pending on_confirm=end(TimerStatus::Expired) />
                                                                                <Confirm label="Call off" title=format!("Call off {label}?")
                                                                                    text="It stops with no penalty."
                                                                                    action="Call it off" disabled=end_pending on_confirm=end(TimerStatus::Cancelled) />
                                                                            }
                                                                        })}
                                                                    </div>
                                                                </div>
                                                            }
                                                        })
                                                        .collect_view()}
                                                </div>
                                            </div>
                                        }
                                    })}

                                    <LogEntries entries=entries filter=filter now_secs=now_secs snapshot_now=snapshot_now />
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

#[component]
fn LogEntries(
    entries: Vec<LogEntry>,
    filter: RwSignal<Option<&'static str>>,
    now_secs: RwSignal<i64>,
    snapshot_now: i64,
) -> impl IntoView {
    view! {
        <div class="divider pt-4 space-y-2">
            {move || {
                let active_filter = filter.get();
                let visible: Vec<_> = entries
                    .iter()
                    .filter(|e| active_filter.is_none_or(|kept| e.category == kept))
                    .cloned()
                    .collect();

                let count = visible.len();
                view! {
                    <p class="meta-text text-right">{format!("{count} {}", if count == 1 { "event" } else { "events" })}</p>
                    {if visible.is_empty() {
                        view! {
                            <p class="empty-state">"No matching events."</p>
                        }
                            .into_any()
                    } else {
                        view! {
                            <div class="scroll-list log-list">
                                {visible
                                    .into_iter()
                                    .map(|entry| {
                                        let ts = entry.timestamp;
                                        let badge_cls = tone_badge_class(entry.tone);
                                        view! {
                                            <div class="flex items-start justify-between gap-3 rounded-lg border border-slate-800/70 bg-slate-950/50 px-3 py-2 text-xs">
                                                {entry.team_id.map(|team| view! { <TeamBubble team_id=team /> })}
                                                <div class="min-w-0 flex-1 space-y-0.5">
                                                    <div class="flex flex-wrap items-center gap-2">
                                                        <span class=badge_cls>{entry.badge}</span>
                                                        <span class="font-medium text-slate-100">
                                                            {entry.title}
                                                        </span>
                                                    </div>
                                                    <p class="meta-text">{entry.detail}</p>
                                                </div>
                                                <span class="shrink-0 font-mono text-[11px] tabular-nums text-slate-400">
                                                    {move || {
                                                        let now = now_secs.get().max(snapshot_now);
                                                        ago(now - ts)
                                                    }}
                                                </span>
                                            </div>
                                        }
                                    })
                                    .collect_view()}
                            </div>
                        }
                            .into_any()
                    }}
                }
            }}
        </div>
    }
}
