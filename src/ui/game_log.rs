use leptos::prelude::*;

use crate::{
    api::effects::{get_game_log, AdminCreateTimedEffect, AdminEndTimedEffect},
    models::{GameLogCategory, GameStatus, TimedEffectKind, TimedEffectStatus, ViewerMode},
    ui::{events::use_live_events, scoreboard::format_duration},
};

#[cfg(feature = "hydrate")]
use crate::ui::scoreboard::start_clock_interval;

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
        TimedEffectKind::Immunity => "Immunity",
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

#[component]
pub fn GameLogUI(
    game_id: i64,
    is_admin: bool,
    #[prop(optional)] spectator_code: Option<String>,
) -> impl IntoView {
    let live = use_live_events();
    let create_effect = ServerAction::<AdminCreateTimedEffect>::new();
    let end_effect = ServerAction::<AdminEndTimedEffect>::new();
    let create_pending = create_effect.pending();
    let end_pending = end_effect.pending();

    let filter = RwSignal::new(LogFilter::All);
    let now_secs = RwSignal::new(0i64);
    let skew_secs = RwSignal::new(0i64);

    // GM quick-add timed effect form state
    let eff_kind = RwSignal::new("curse".to_string());
    let eff_label = RwSignal::new(String::new());
    let eff_channel = RwSignal::new("box_movement".to_string());
    let eff_target = RwSignal::new(String::new());
    let eff_source = RwSignal::new(String::new());
    let eff_duration = RwSignal::new("180".to_string());

    Effect::new(move |_| {
        if matches!(create_effect.value().get(), Some(Ok(_))) {
            eff_label.set(String::new());
        }
    });

    #[cfg(feature = "hydrate")]
    start_clock_interval(now_secs, skew_secs);

    let viewer_mode = if is_admin {
        ViewerMode::Admin
    } else if spectator_code.is_some() {
        ViewerMode::Spectator
    } else {
        ViewerMode::Player
    };

    let snapshot = Resource::new(
        move || {
            (
                game_id,
                viewer_mode,
                spectator_code.clone(),
                live.effects_tick.get(),
                live.scores_tick.get(),
                create_effect.version().get(),
                end_effect.version().get(),
            )
        },
        |(gid, vmode, scode, ..)| get_game_log(gid, vmode, scode, Some(80)),
    );

    Effect::new(move |_| {
        if let Some(Ok(snap)) = snapshot.get() {
            now_secs.set(snap.server_now);
            #[cfg(feature = "hydrate")]
            {
                let client_now = (js_sys::Date::now() / 1000.0) as i64;
                skew_secs.set(client_now - snap.server_now);
            }
            #[cfg(not(feature = "hydrate"))]
            {
                let _ = skew_secs;
            }
        }
    });

    view! {
        <section class="card space-y-5">
            <div class="flex flex-wrap items-center justify-between gap-2">
                <div>
                    <p class="eyebrow">"Live Feed & History"</p>
                    <h3 class="mt-0.5 section-title">"Active Effects & Game Log"</h3>
                </div>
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
                                on:click=move |_| filter.set(f)
                            >
                                {label}
                            </button>
                        }
                    })
                    .collect_view()}
                </div>
            </div>

            {move || match create_effect.value().get() {
                Some(Err(e)) => view! { <div class="alert-error">{format!("{e}")}</div> }.into_any(),
                _ => ().into_any(),
            }}
            {move || match end_effect.value().get() {
                Some(Err(e)) => view! { <div class="alert-error">{format!("{e}")}</div> }.into_any(),
                _ => ().into_any(),
            }}

            <Transition fallback=|| view! { <p class="loading-text">"Loading game log..."</p> }>
                {move || {
                    snapshot.get().map(|res| match res {
                        Ok(snap) => {
                            let status = snap.status;
                            let snapshot_now = snap.server_now;
                            let active_effects = snap.active_effects;
                            let entries = snap.entries;
                            let team_opts: Vec<(i64, String)> = snap
                                .teams
                                .into_iter()
                                .map(|t| (t.id, t.team_name))
                                .collect();
                            let can_add_effects = is_admin
                                && matches!(status, GameStatus::Running | GameStatus::Paused);

                            view! {
                                <div class="space-y-5">
                                    {(!active_effects.is_empty()).then(|| {
                                        view! {
                                            <div class="space-y-2">
                                                <div class="flex items-center justify-between">
                                                    <p class="field-label">"Active Timers & Curses"</p>
                                                    <span class="meta-text">
                                                        {format!("{} active", active_effects.len())}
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
                                                                <div class="list-item">
                                                                    <div class="min-w-0 space-y-1">
                                                                        <div class="flex flex-wrap items-center gap-2">
                                                                            <span class=kind_badge_class(eff.kind)>
                                                                                {kind_badge_label(eff.kind)}
                                                                            </span>
                                                                            <span class="truncate font-semibold text-slate-100">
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
                                                                        <p class="meta-text">
                                                                            {format!("Target: {target}{caster_text}")}
                                                                        </p>
                                                                    </div>

                                                                    <div class="flex items-center gap-2 shrink-0">
                                                                        <span class="font-mono text-sm font-semibold tabular-nums text-amber-300">
                                                                            {move || {
                                                                                let now = now_secs.get().max(snapshot_now);
                                                                                let rem = match started_at {
                                                                                    Some(s) => (rem_base - (now - s).max(0)).max(0),
                                                                                    None => rem_base.max(0),
                                                                                };
                                                                                if started_at.is_none() {
                                                                                    format!("Paused · {}", format_duration(rem))
                                                                                } else {
                                                                                    format_duration(rem)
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

                                    {can_add_effects.then(|| {
                                        let target_opts = team_opts.clone();
                                        let source_opts = team_opts;
                                        view! {
                                            <div class="divider pt-4 space-y-3">
                                                <p class="field-label">"GM Start Timed Effect / Curse"</p>
                                                <div class="grid grid-cols-1 gap-2 sm:grid-cols-12">
                                                    <select
                                                        class="input sm:col-span-2"
                                                        prop:value=move || eff_kind.get()
                                                        on:change=move |ev| eff_kind.set(event_target_value(&ev))
                                                    >
                                                        <option value="curse">"Curse"</option>
                                                        <option value="powerup">"Power-Up"</option>
                                                        <option value="channel_cooldown">"Cooldown"</option>
                                                        <option value="immunity">"Immunity"</option>
                                                        <option value="other">"Other"</option>
                                                    </select>
                                                    <input
                                                        type="text"
                                                        placeholder="Label (e.g. Fragile Box)"
                                                        class="input sm:col-span-3"
                                                        prop:value=move || eff_label.get()
                                                        on:input=move |ev| eff_label.set(event_target_value(&ev))
                                                    />
                                                    <input
                                                        type="text"
                                                        placeholder="Channel (optional)"
                                                        class="input font-mono sm:col-span-2"
                                                        prop:value=move || eff_channel.get()
                                                        on:input=move |ev| eff_channel.set(event_target_value(&ev))
                                                    />
                                                    <select
                                                        class="input sm:col-span-2"
                                                        prop:value=move || eff_target.get()
                                                        on:change=move |ev| eff_target.set(event_target_value(&ev))
                                                    >
                                                        <option value="">"Target: All"</option>
                                                        {target_opts
                                                            .into_iter()
                                                            .map(|(id, name)| {
                                                                view! { <option value=id.to_string()>{format!("Target: {name}")}</option> }
                                                            })
                                                            .collect_view()}
                                                    </select>
                                                    <select
                                                        class="input sm:col-span-2"
                                                        prop:value=move || eff_source.get()
                                                        on:change=move |ev| eff_source.set(event_target_value(&ev))
                                                    >
                                                        <option value="">"Caster: GM"</option>
                                                        {source_opts
                                                            .into_iter()
                                                            .map(|(id, name)| {
                                                                view! { <option value=id.to_string()>{format!("From: {name}")}</option> }
                                                            })
                                                            .collect_view()}
                                                    </select>
                                                    <input
                                                        type="number"
                                                        min="1"
                                                        placeholder="Secs"
                                                        class="input font-mono sm:col-span-1"
                                                        prop:value=move || eff_duration.get()
                                                        on:input=move |ev| eff_duration.set(event_target_value(&ev))
                                                    />
                                                </div>
                                                <div class="flex justify-end">
                                                    <button
                                                        type="button"
                                                        disabled=create_pending
                                                        class="btn-secondary"
                                                        on:click=move |_| {
                                                            let kind = match eff_kind.get_untracked().as_str() {
                                                                "powerup" => TimedEffectKind::Powerup,
                                                                "channel_cooldown" => TimedEffectKind::ChannelCooldown,
                                                                "immunity" => TimedEffectKind::Immunity,
                                                                "other" => TimedEffectKind::Other,
                                                                _ => TimedEffectKind::Curse,
                                                            };
                                                            let Ok(duration_secs) = eff_duration.get_untracked().trim().parse::<i64>() else {
                                                                return;
                                                            };
                                                            let target_team_id = eff_target.get_untracked().parse::<i64>().ok();
                                                            let source_team_id = eff_source.get_untracked().parse::<i64>().ok();
                                                            let ch = eff_channel.get_untracked();
                                                            let channel_key = (!ch.trim().is_empty()).then_some(ch);
                                                            create_effect.dispatch(AdminCreateTimedEffect {
                                                                game_id,
                                                                kind,
                                                                label: eff_label.get_untracked(),
                                                                channel_key,
                                                                target_team_id,
                                                                source_team_id,
                                                                duration_secs,
                                                            });
                                                        }
                                                    >
                                                        {move || if create_pending.get() { "Starting..." } else { "Start Timer" }}
                                                    </button>
                                                </div>
                                            </div>
                                        }
                                    })}

                                    <div class="divider pt-4 space-y-2">
                                        <div class="flex items-center justify-between">
                                            <p class="field-label">"Chronological Timeline"</p>
                                            <span class="meta-text">
                                                {format!("{} events", entries.len())}
                                            </span>
                                        </div>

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

                                            if visible.is_empty() {
                                                view! {
                                                    <p class="empty-state">"No events logged yet."</p>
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
                                            }
                                        }}
                                    </div>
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
            </Transition>
        </section>
    }
}
