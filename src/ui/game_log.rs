use leptos::prelude::*;

use crate::{
    api::effects::{AdminCreateTimedEffect, AdminEndTimedEffect},
    models::{
        GameLogCategory, GameLogEntry, GameStatus, ServerEvent, TimedEffectKind, TimedEffectStatus,
    },
    ui::{
        admin::controls::TimerForm, events::use_live_events, live_game::LiveGame,
        scoreboard::format_duration,
    },
};

fn tone_badge_class(tone: &str) -> &'static str {
    match tone {
        "amber" => "badge-amber",
        "emerald" => "badge-emerald",
        "rose" => "badge-rose",
        "cyan" => "badge-cyan",
        _ => "badge-muted",
    }
}

fn kind_badge_label(kind: TimedEffectKind) -> &'static str {
    match kind {
        TimedEffectKind::Curse => "Curse",
        TimedEffectKind::Powerup => "Power-Up",
        TimedEffectKind::ChannelCooldown => "Cooldown",
        TimedEffectKind::Immunity => "Reminder",
        TimedEffectKind::Other => "Effect",
    }
}

fn kind_badge_class(kind: TimedEffectKind) -> &'static str {
    match kind {
        TimedEffectKind::Curse => "badge-rose",
        TimedEffectKind::Powerup => "badge-cyan",
        TimedEffectKind::ChannelCooldown => "badge-amber",
        TimedEffectKind::Immunity => "badge-emerald",
        TimedEffectKind::Other => "badge-muted",
    }
}

fn format_relative_age(now: i64, ts: i64) -> String {
    let diff = (now - ts).max(0);
    if diff < 60 {
        format!("{diff}s ago")
    } else if diff < 3600 {
        format!("{}m ago", diff / 60)
    } else {
        format!("{}h {}m ago", diff / 3600, (diff % 3600) / 60)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LogFilter {
    All,
    Hold,
    Economy,
    Effect,
}

pub fn effect_timer(remaining: i64, started_at: Option<i64>, now: i64) -> String {
    match started_at {
        Some(start) => format_duration(remaining - (now - start).max(0)),
        None => format!("Paused · {}", format_duration(remaining)),
    }
}

#[component]
pub fn EffectRules(instructions: Option<String>, consequence: Option<String>) -> impl IntoView {
    view! {
        {instructions.map(|text| view! { <p class="text-sm text-slate-100 whitespace-pre-line">{text}</p> })}
        {consequence.map(|text| view! {
            <p class="text-sm text-amber-200 whitespace-pre-line"><strong>"If broken · "</strong>{text}</p>
        })}
    }
}

#[component]
pub fn GameLogUI(
    game: LiveGame,
    /// List the effects running now above the log. A player's table shows
    /// their own on the cards and in the HUD instead.
    #[prop(default = true)]
    active_effects: bool,
) -> impl IntoView {
    let show_effects = active_effects;
    let LiveGame {
        id: game_id,
        admin: is_admin,
        log: snapshot,
        now: now_secs,
        ..
    } = game;
    let live = use_live_events();
    let create_effect = ServerAction::<AdminCreateTimedEffect>::new();
    let end_effect = ServerAction::<AdminEndTimedEffect>::new();
    let end_pending = end_effect.pending();

    let filter = RwSignal::new(LogFilter::All);

    live.after_write(
        create_effect.value(),
        ServerEvent::EffectsChanged { game_id },
    );
    live.after_write(end_effect.value(), ServerEvent::EffectsChanged { game_id });

    view! {
        <section class="card space-y-5">
            <div class="flex flex-wrap items-center justify-between gap-2">
                <h2 class="section-title">"Game log"</h2>
                <div class="flex flex-wrap items-center gap-1.5">
                    {[
                        (LogFilter::All, "All"),
                        (LogFilter::Hold, "Box"),
                        (LogFilter::Economy, "Economy"),
                        (LogFilter::Effect, "Effects"),
                    ]
                    .into_iter()
                    .map(|(f, label)| {
                        view! {
                            <button
                                type="button"
                                class=move || {
                                    if filter.get() == f {
                                        "badge-cyan cursor-pointer"
                                    } else {
                                        "badge-muted cursor-pointer hover:text-slate-100"
                                    }
                                }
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

            {move || match end_effect.value().get() {
                Some(Err(e)) => view! { <div class="alert-error">{format!("{e}")}</div> }.into_any(),
                _ => ().into_any(),
            }}

            <Transition fallback=|| view! { <p class="loading-text">"Loading game log..."</p> }>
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
                                                            let rem_base = eff.remaining_secs;
                                                            let started_at = eff.started_at;
                                                            let target = eff
                                                                .target_team_name
                                                                .unwrap_or_else(|| "All teams".to_string());
                                                            let caster_text = match eff.source_team_name {
                                                                Some(src) if !eff.is_caster_redacted => {
                                                                    format!(" · from {src}")
                                                                }
                                                                Some(_) => " · caster hidden until expiry".to_string(),
                                                                None => String::new(),
                                                            };
                                                            let channel = eff.channel_key;

                                                            view! {
                                                                <div class="panel-row flex-wrap">
                                                                    <div class="min-w-0 space-y-1">
                                                                        <div class="flex flex-wrap items-center gap-2">
                                                                            <span class=kind_badge_class(eff.kind)>
                                                                                {kind_badge_label(eff.kind)}
                                                                            </span>
                                                                            <span class="font-semibold text-slate-100">
                                                                                {eff.label}
                                                                            </span>
                                                                            {channel.map(|ch| {
                                                                                view! {
                                                                                    <span class="badge-muted font-mono text-[11px]">
                                                                                        {ch}
                                                                                    </span>
                                                                                }
                                                                            })}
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
                                                                            view! {
                                                                                <button
                                                                                    type="button"
                                                                                    disabled=end_pending
                                                                                    class="btn-ghost py-0.5 text-xs"
                                                                                    on:click=move |_| {
                                                                                        end_effect.dispatch(AdminEndTimedEffect {
                                                                                            game_id,
                                                                                            effect_id: eff_id,
                                                                                            status: TimedEffectStatus::Expired,
                                                                                        });
                                                                                    }
                                                                                >
                                                                                    "Expire"
                                                                                </button>
                                                                                <button
                                                                                    type="button"
                                                                                    disabled=end_pending
                                                                                    class="btn-danger-ghost py-0.5 text-xs"
                                                                                    on:click=move |_| {
                                                                                        end_effect.dispatch(AdminEndTimedEffect {
                                                                                            game_id,
                                                                                            effect_id: eff_id,
                                                                                            status: TimedEffectStatus::Cancelled,
                                                                                        });
                                                                                    }
                                                                                >
                                                                                    "Cancel"
                                                                                </button>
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

                                    <GameHistory entries=entries filter=filter now_secs=now_secs snapshot_now=snapshot_now />
                                </div>
                            }
                                .into_any()
                        }
                        Err(e) => {
                            view! {
                                <div class="alert-error">
                                    {format!("Could not load game log: {e}")}
                                </div>
                            }
                                .into_any()
                        }
                    })
                }}
                {is_admin.then(|| {
                    let teams = Signal::derive(move || snapshot.with(|result| {
                        match result {
                            Some(Ok(log)) => log.teams.iter().map(|t| (t.id, t.team_name.clone())).collect(),
                            _ => Vec::new(),
                        }
                    }));
                    view! {
                        <Show when=move || snapshot.with(|result| matches!(result,
                            Some(Ok(log)) if matches!(log.status, GameStatus::Running | GameStatus::Paused)
                        ))>
                            <TimerForm game_id=game_id teams=teams action=create_effect />
                        </Show>
                    }
                })}
            </Transition>
        </section>
    }
}

#[component]
fn GameHistory(
    entries: Vec<GameLogEntry>,
    filter: RwSignal<LogFilter>,
    now_secs: RwSignal<i64>,
    snapshot_now: i64,
) -> impl IntoView {
    view! {
        <div class="divider pt-4 space-y-2">
            {move || {
                let active_filter = filter.get();
                let visible: Vec<_> = entries
                    .iter()
                    .filter(|e| match active_filter {
                        LogFilter::All => true,
                        LogFilter::Hold => e.category == GameLogCategory::Hold,
                        LogFilter::Economy => e.category == GameLogCategory::Economy,
                        LogFilter::Effect => e.category == GameLogCategory::Effect,
                    })
                    .cloned()
                    .collect();

                let count = visible.len();
                view! {
                    <div class="flex items-center justify-between">
                        <p class="field-label">"History"</p>
                        <span class="meta-text">{format!("{count} {}", if count == 1 { "event" } else { "events" })}</span>
                    </div>
                    {if visible.is_empty() {
                        view! {
                            <p class="empty-state">"No matching events."</p>
                        }
                            .into_any()
                    } else {
                        view! {
                            <div class="scroll-list max-h-72">
                                {visible
                                    .into_iter()
                                    .map(|entry| {
                                        let ts = entry.timestamp;
                                        let badge_cls = tone_badge_class(&entry.tone);
                                        view! {
                                            <div class="flex items-start justify-between gap-3 rounded-lg border border-slate-800/70 bg-slate-950/50 px-3 py-2 text-xs">
                                                <div class="min-w-0 space-y-0.5">
                                                    <div class="flex flex-wrap items-center gap-2">
                                                        <span class=badge_cls>{entry.badge}</span>
                                                        <span class="font-medium text-slate-100">
                                                            {entry.title}
                                                        </span>
                                                    </div>
                                                    <p class="meta-text">{entry.detail}</p>
                                                </div>
                                                <span class="shrink-0 font-mono text-[11px] tabular-nums text-slate-500">
                                                    {move || {
                                                        let now = now_secs.get().max(snapshot_now);
                                                        format_relative_age(now, ts)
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
