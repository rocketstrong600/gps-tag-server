//! Gamemaster `dev_mode`-gated diagnostics & regression invariant panel on `/admin`.
//! Renders nothing when `dev_mode = false`.

use leptos::prelude::*;

use crate::{
    api::dev::{admin_get_dev_diagnostics, AdminDevSsePing},
    models::DevCheckStatus,
    ui::events::use_live_events,
};

fn status_badge(status: DevCheckStatus) -> (&'static str, &'static str) {
    match status {
        DevCheckStatus::Pass => ("PASS", "badge-emerald"),
        DevCheckStatus::Warn => ("WARN", "badge-amber"),
        DevCheckStatus::Fail => ("FAIL", "badge-rose"),
    }
}

#[component]
pub fn AdminDevDiagnosticsPanel() -> impl IntoView {
    let live = use_live_events();
    let refresh_tick = RwSignal::new(0u64);
    let ping_seq = RwSignal::new(0u64);
    let ping_action = ServerAction::<AdminDevSsePing>::new();

    let diag = Resource::new(
        move || (refresh_tick.get(), ping_action.version().get()),
        |_| admin_get_dev_diagnostics(),
    );

    view! {
        <Transition fallback=|| ()>
            {move || {
                diag.get().map(|res| match res {
                    Ok(Some(snap)) => {
                        let any_fail = snap.checks.iter().any(|c| c.status == DevCheckStatus::Fail);
                        let any_warn = snap.checks.iter().any(|c| c.status == DevCheckStatus::Warn);
                        let now = snap.server_now;

                        view! {
                            <section class="card space-y-5 border-cyan-500/30">
                                <div class="flex flex-wrap items-center justify-between gap-2">
                                    <div>
                                        <div class="flex items-center gap-2">
                                            <p class="eyebrow">"dev_mode = true"</p>
                                            {if any_fail {
                                                view! { <span class="badge-rose">"Regression Detected"</span> }.into_any()
                                            } else if any_warn {
                                                view! { <span class="badge-amber">"Warnings"</span> }.into_any()
                                            } else {
                                                view! { <span class="badge-emerald">"All Invariants Healthy"</span> }.into_any()
                                            }}
                                        </div>
                                        <h2 class="mt-0.5 section-title">"Dev Diagnostics & Invariants"</h2>
                                    </div>

                                    <div class="flex items-center gap-2">
                                        <button
                                            type="button"
                                            disabled=ping_action.pending()
                                            class="btn-ghost"
                                            on:click=move |_| {
                                                let next = ping_seq.get_untracked() + 1;
                                                ping_seq.set(next);
                                                #[cfg(feature = "hydrate")]
                                                let now_ms = js_sys::Date::now() as i64;
                                                #[cfg(not(feature = "hydrate"))]
                                                let now_ms = 0i64;
                                                ping_action.dispatch(AdminDevSsePing {
                                                    seq: next,
                                                    client_sent_ms: now_ms,
                                                });
                                            }
                                        >
                                            "Ping SSE"
                                        </button>
                                        <button
                                            type="button"
                                            class="btn-secondary py-1.5 text-xs"
                                            on:click=move |_| refresh_tick.update(|n| *n += 1)
                                        >
                                            "Run Checks"
                                        </button>
                                    </div>
                                </div>

                                // Quick telemetry stats
                                <div class="grid grid-cols-2 gap-3 sm:grid-cols-4">
                                    <div class="stat-box">
                                        <p class="stat-label">"SSE Subscribers"</p>
                                        <p class="stat-value">{snap.sse_subscribers}</p>
                                    </div>
                                    <div class="stat-box">
                                        <p class="stat-label">"Emitted / Lagged"</p>
                                        <p class="stat-value">
                                            {format!("{} / {}", snap.sse_emitted_total, snap.sse_lagged_total)}
                                        </p>
                                    </div>
                                    <div class="stat-box">
                                        <p class="stat-label">"Client Ping RTT"</p>
                                        <p class="stat-value">
                                            {move || {
                                                live.last_ping_rtt_ms
                                                    .get()
                                                    .map_or("—".into(), |ms| format!("{ms}ms"))
                                            }}
                                        </p>
                                    </div>
                                    <div class="stat-box">
                                        <p class="stat-label">"SQLite Pool"</p>
                                        <p class="stat-value">
                                            {format!("{}/{}", snap.db_pool_idle, snap.db_pool_size)}
                                        </p>
                                    </div>
                                </div>

                                // Invariant checks
                                <div class="space-y-2">
                                    <p class="field-label">"Invariant Self-Checks"</p>
                                    {snap
                                        .checks
                                        .into_iter()
                                        .map(|chk| {
                                            let (lbl, cls) = status_badge(chk.status);
                                            view! {
                                                <div class="panel-row py-2.5">
                                                    <div class="min-w-0">
                                                        <p class="text-sm font-medium text-slate-100">{chk.name}</p>
                                                        <p class="meta-text">{chk.detail}</p>
                                                    </div>
                                                    <span class=format!("{cls} shrink-0 whitespace-nowrap")>{lbl}</span>
                                                </div>
                                            }
                                        })
                                        .collect_view()}
                                </div>

                                // Recent server EventBus emissions
                                <div class="divider pt-4 space-y-2">
                                    <div class="flex items-center justify-between">
                                        <p class="field-label">"Recent Server SSE Emissions"</p>
                                        <span class="meta-text">
                                            {format!("last {}", snap.recent_bus_events.len())}
                                        </span>
                                    </div>
                                    {if snap.recent_bus_events.is_empty() {
                                        view! { <p class="empty-state text-xs">"No SSE events emitted since server boot."</p> }.into_any()
                                    } else {
                                        view! {
                                            <div class="scroll-list max-h-48">
                                                {snap
                                                    .recent_bus_events
                                                    .into_iter()
                                                    .map(|ev| {
                                                        let age = (now - ev.unix_secs).max(0);
                                                        view! {
                                                            <div class="flex items-center justify-between gap-2 rounded-lg border border-slate-800/70 bg-slate-950/50 px-3 py-1.5 font-mono text-[11px]">
                                                                <div class="flex items-center gap-2 min-w-0">
                                                                    <span class="text-slate-500">{format!("#{}", ev.seq)}</span>
                                                                    <span class="badge-muted py-0 text-[10px]">{ev.audience}</span>
                                                                    <span class="truncate text-cyan-300">{ev.event_type}</span>
                                                                </div>
                                                                <span class="shrink-0 text-slate-500">{format!("{age}s ago")}</span>
                                                            </div>
                                                        }
                                                    })
                                                    .collect_view()}
                                            </div>
                                        }
                                        .into_any()
                                    }}
                                </div>
                            </section>
                        }
                        .into_any()
                    }
                    _ => ().into_any(),
                })
            }}
        </Transition>
    }
}
