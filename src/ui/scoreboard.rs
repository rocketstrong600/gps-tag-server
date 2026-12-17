use std::collections::HashMap;

use leptos::prelude::*;

use crate::{
    api::ledger::{get_scoreboard, AdminAdjustTeamLedger, AdminSetHunted},
    models::{GameStatus, LedgerCurrency, TeamScore, ViewerMode},
    ui::events::use_live_events,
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

#[cfg(feature = "hydrate")]
pub(crate) fn start_clock_interval(now_secs: RwSignal<i64>, skew_secs: RwSignal<i64>) {
    use wasm_bindgen::{closure::Closure, JsCast};

    struct IntervalGuard {
        handle: i32,
        _cb: Closure<dyn FnMut()>,
    }

    impl Drop for IntervalGuard {
        fn drop(&mut self) {
            if let Some(window) = web_sys::window() {
                window.clear_interval_with_handle(self.handle);
            }
        }
    }

    let guard = StoredValue::new_local(Option::<IntervalGuard>::None);

    if let Some(window) = web_sys::window() {
        let cb = Closure::<dyn FnMut()>::new(move || {
            let client_now = (js_sys::Date::now() / 1000.0) as i64;
            now_secs.set(client_now - skew_secs.get_untracked());
        });
        if let Ok(handle) = window
            .set_interval_with_callback_and_timeout_and_arguments_0(cb.as_ref().unchecked_ref(), 1000)
        {
            guard.set_value(Some(IntervalGuard { handle, _cb: cb }));
        }
    }

    on_cleanup(move || {
        guard.set_value(None);
    });
}

#[component]
pub fn ScoreboardUI(
    game_id: i64,
    my_team_id: Option<i64>,
    allow_admin_handoff: bool,
    #[prop(optional)] spectator_code: Option<String>,
) -> impl IntoView {
    let live = use_live_events();
    let set_hunted = ServerAction::<AdminSetHunted>::new();
    let adjust_ledger = ServerAction::<AdminAdjustTeamLedger>::new();
    let handoff_pending = set_hunted.pending();
    let adjust_pending = adjust_ledger.pending();
    let confirm_handoff_tid = RwSignal::new(Option::<i64>::None);

    let now_secs = RwSignal::new(0i64);
    let skew_secs = RwSignal::new(0i64);

    // GM manual adjustment form state
    let adj_team_id = RwSignal::new(String::new());
    let adj_currency = RwSignal::new("cash".to_string());
    let adj_delta = RwSignal::new(String::new());
    let adj_reason = RwSignal::new(String::new());

    Effect::new(move |_| {
        if matches!(adjust_ledger.value().get(), Some(Ok(()))) {
            adj_delta.set(String::new());
            adj_reason.set(String::new());
        }
    });

    #[cfg(feature = "hydrate")]
    start_clock_interval(now_secs, skew_secs);

    let viewer_mode = if allow_admin_handoff {
        ViewerMode::Admin
    } else if spectator_code.is_some() {
        ViewerMode::Spectator
    } else {
        ViewerMode::Player
    };

    let scoreboard = Resource::new(
        move || {
            (
                game_id,
                viewer_mode,
                spectator_code.clone(),
                set_hunted.version().get(),
                adjust_ledger.version().get(),
                live.scores_tick.get(),
            )
        },
        |(gid, vmode, scode, ..)| get_scoreboard(gid, vmode, scode),
    );

    // Sync client clock skew whenever a fresh scoreboard snapshot arrives.
    Effect::new(move |_| {
        if let Some(Ok(sb)) = scoreboard.get() {
            now_secs.set(sb.server_now);
            #[cfg(feature = "hydrate")]
            {
                let client_now = (js_sys::Date::now() / 1000.0) as i64;
                skew_secs.set(client_now - sb.server_now);
            }
            #[cfg(not(feature = "hydrate"))]
            {
                let _ = skew_secs;
            }
        }
    });

    view! {
        <section class="card space-y-5">
            <div class="flex items-center justify-between gap-2">
                <div>
                    <p class="eyebrow">"Hold & Economy Ledger"</p>
                    <h3 class="mt-0.5 section-title">"Scoreboard"</h3>
                </div>
                <span class="meta-text">"Time Held"</span>
            </div>

            {move || match set_hunted.value().get() {
                Some(Err(e)) => {
                    view! { <div class="alert-error">{format!("{e}")}</div> }.into_any()
                }
                _ => ().into_any(),
            }}
            {move || match adjust_ledger.value().get() {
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
                            let team_options: Vec<(i64, String)> = sb
                                .teams
                                .iter()
                                .map(|t| (t.team_id, t.team_name.clone()))
                                .collect();

                            view! {
                                <div class="space-y-5">
                                    {if sb.teams.is_empty() {
                                        view! {
                                            <p class="empty-state">"No teams in this game."</p>
                                        }
                                            .into_any()
                                    } else {
                                        let timing: Vec<(i64, i64, Option<i64>, i64)> = sb
                                            .teams
                                            .iter()
                                            .map(|t| {
                                                (
                                                    t.team_id,
                                                    t.banked_secs,
                                                    t.holding_since,
                                                    t.bonus_secs,
                                                )
                                            })
                                            .collect();
                                        let teams_map: HashMap<i64, TeamScore> = sb
                                            .teams
                                            .into_iter()
                                            .map(|t| (t.team_id, t))
                                            .collect();
                                        let teams_store = StoredValue::new(teams_map);

                                        // Only notifies when two teams actually swap rank.
                                        let sorted_ids = Memo::new(move |_| {
                                            let now = now_secs.get().max(snapshot_now);
                                            let mut ranked: Vec<(i64, i64)> = timing
                                                .iter()
                                                .map(|&(tid, banked, since, bonus)| {
                                                    let total_secs = (banked
                                                        + since.map_or(0, |s| (now - s).max(0))
                                                        + bonus)
                                                        .max(0);
                                                    (tid, total_secs)
                                                })
                                                .collect();
                                            ranked.sort_by(|a, b| {
                                                b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0))
                                            });
                                            ranked.into_iter().map(|(tid, _)| tid).collect::<Vec<_>>()
                                        });

                                        view! {
                                            <div class="space-y-2.5">
                                                <For
                                                    each=move || sorted_ids.get()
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
                                                            let banked = team.banked_secs;
                                                            let holding_since = team.holding_since;
                                                            let bonus_secs = team.bonus_secs;
                                                            let cash = team.cash;
                                                            let active_curses = team.active_curse_count;
                                                            let final_secs = (banked + bonus_secs).max(0);
                                                            let is_winner = status == GameStatus::Completed
                                                                && sorted_ids.get_untracked().first() == Some(&tid)
                                                                && final_secs > 0;

                                                            let row_class = if is_hunted && status != GameStatus::Completed {
                                                                "list-item border-amber-500/50 bg-amber-500/10"
                                                            } else if is_winner {
                                                                "list-item-active"
                                                            } else if is_mine {
                                                                "list-item-selected"
                                                            } else {
                                                                "list-item"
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
                                                                                    let rank = sorted_ids
                                                                                        .get()
                                                                                        .iter()
                                                                                        .position(|&id| id == tid)
                                                                                        .map_or(1, |i| i + 1);
                                                                                    format!("#{rank}")
                                                                                }}
                                                                            </span>
                                                                            <span class="truncate font-semibold text-slate-100">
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
                                                                            {is_winner.then(|| {
                                                                                view! { <span class="badge-emerald">"Winner"</span> }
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
                                                                                    "1 cursed".to_string()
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

                                                                    <div class="flex items-center gap-3 shrink-0">
                                                                        <span class="timer text-xl">
                                                                            {move || {
                                                                                let now = now_secs.get().max(snapshot_now);
                                                                                let live_extra = holding_since
                                                                                    .map_or(0, |s| (now - s).max(0));
                                                                                format_duration((banked + live_extra + bonus_secs).max(0))
                                                                            }}
                                                                        </span>

                                                                        {(can_handoff && !is_hunted).then(|| {
                                                                            view! {
                                                                                {move || {
                                                                                    if confirm_handoff_tid.get() == Some(tid) {
                                                                                        view! {
                                                                                            <div class="flex items-center gap-1.5">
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

                                    {(allow_admin_handoff && !team_options.is_empty()).then(|| {
                                        let default_tid = team_options.first().map(|(id, _)| id.to_string()).unwrap_or_default();
                                        if adj_team_id.get_untracked().is_empty() {
                                            adj_team_id.set(default_tid);
                                        }
                                        view! {
                                            <div class="divider pt-4 space-y-3">
                                                <p class="field-label">"GM Cash / Time Adjustment"</p>
                                                <div class="grid grid-cols-1 gap-2 sm:grid-cols-12">
                                                    <select
                                                        class="input sm:col-span-3"
                                                        prop:value=move || adj_team_id.get()
                                                        on:change=move |ev| adj_team_id.set(event_target_value(&ev))
                                                    >
                                                        {team_options
                                                            .into_iter()
                                                            .map(|(id, name)| {
                                                                view! { <option value=id.to_string()>{name}</option> }
                                                            })
                                                            .collect_view()}
                                                    </select>
                                                    <select
                                                        class="input sm:col-span-2"
                                                        prop:value=move || adj_currency.get()
                                                        on:change=move |ev| adj_currency.set(event_target_value(&ev))
                                                    >
                                                        <option value="cash">"Cash ($)"</option>
                                                        <option value="time_secs">"Time (sec)"</option>
                                                    </select>
                                                    <input
                                                        type="number"
                                                        placeholder="+50 or -120"
                                                        class="input font-mono sm:col-span-2"
                                                        prop:value=move || adj_delta.get()
                                                        on:input=move |ev| adj_delta.set(event_target_value(&ev))
                                                    />
                                                    <input
                                                        type="text"
                                                        placeholder="Reason (e.g. Challenge reward / curse penalty)"
                                                        class="input sm:col-span-3"
                                                        prop:value=move || adj_reason.get()
                                                        on:input=move |ev| adj_reason.set(event_target_value(&ev))
                                                    />
                                                    <button
                                                        type="button"
                                                        disabled=adjust_pending
                                                        class="btn-secondary sm:col-span-2"
                                                        on:click=move |_| {
                                                            let Ok(tid) = adj_team_id.get_untracked().parse::<i64>() else {
                                                                return;
                                                            };
                                                            let Ok(delta) = adj_delta.get_untracked().trim().parse::<i64>() else {
                                                                return;
                                                            };
                                                            let currency = if adj_currency.get_untracked() == "time_secs" {
                                                                LedgerCurrency::TimeSecs
                                                            } else {
                                                                LedgerCurrency::Cash
                                                            };
                                                            let reason = adj_reason.get_untracked();
                                                            adjust_ledger.dispatch(AdminAdjustTeamLedger {
                                                                game_id,
                                                                team_id: tid,
                                                                currency,
                                                                delta,
                                                                reason,
                                                            });
                                                        }
                                                    >
                                                        {move || if adjust_pending.get() { "Saving..." } else { "Apply" }}
                                                    </button>
                                                </div>
                                            </div>
                                        }
                                    })}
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
            </Transition>
        </section>
    }
}
