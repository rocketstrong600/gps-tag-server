//! Client SSE diagnostics: a narrow tab on the right edge, above the History
//! drawer's handle, that opens a panel to its left. Vertical, so it keeps off
//! the cards. Completely hidden (renders nothing) when `dev_mode = false`.

use leptos::prelude::*;

use crate::{
    api::dev::get_dev_mode,
    ui::events::{use_live_events, ConnectionState},
};

#[component]
pub fn DevDiagnosticsBar() -> impl IntoView {
    let live = use_live_events();
    let expanded = RwSignal::new(false);
    let dev_mode = Resource::new(|| (), |_| get_dev_mode());

    view! {
        <Transition fallback=|| ()>
            {move || {
                match dev_mode.get() {
                    Some(Ok(true)) => view! {
                        <div
                            class="fixed right-0 z-50 text-xs"
                            style="bottom: calc(7.25rem + env(safe-area-inset-bottom));"
                        >
                            <Show when=move || expanded.get()>
                                <div class="absolute bottom-0 right-full mr-2 w-64 rounded-xl border border-cyan-500/40 bg-slate-950/95 p-3 shadow-2xl shadow-black/70 backdrop-blur space-y-2">
                                    <div class="flex items-center justify-between gap-2">
                                        <span class="font-mono text-[11px] font-bold uppercase tracking-wider text-cyan-300">
                                            "DEV · Client SSE"
                                        </span>
                                        <button
                                            type="button"
                                            class="text-slate-400 hover:text-slate-200 cursor-pointer"
                                            on:click=move |_| expanded.set(false)
                                        >
                                            "✕"
                                        </button>
                                    </div>

                                    <div class="grid grid-cols-2 gap-x-3 gap-y-1 font-mono text-[11px] text-slate-300">
                                        <span class="text-slate-500">"Status:"</span>
                                        <span>{move || format!("{:?}", live.connection.get())}</span>

                                        <span class="text-slate-500">"Connect:"</span>
                                        <span>
                                            {move || live.connect_ms.get().map_or("—".into(), |ms| format!("{ms} ms"))}
                                        </span>

                                        <span class="text-slate-500">"Events:"</span>
                                        <span>{move || live.events_received.get()}</span>

                                        <span class="text-slate-500">"Reconnects:"</span>
                                        <span>{move || live.reconnect_count.get()}</span>

                                        <span class="text-slate-500">"Resyncs:"</span>
                                        <span>{move || live.resync_count.get()}</span>

                                        <span class="text-slate-500">"Ping RTT:"</span>
                                        <span>
                                            {move || live.last_ping_rtt_ms.get().map_or("—".into(), |ms| format!("{ms} ms"))}
                                        </span>
                                    </div>

                                    <p class="truncate font-mono text-[11px] text-slate-400">
                                        {move || format!("last: {}", live.last_event_label.get())}
                                    </p>

                                    <div class="flex items-center gap-1.5 pt-1">
                                        <button
                                            type="button"
                                            class="btn-ghost flex-1 py-1 text-[11px]"
                                            on:click=move |_| live.resync()
                                        >
                                            "Force resync"
                                        </button>
                                        <button
                                            type="button"
                                            class="btn-ghost flex-1 py-1 text-[11px]"
                                            on:click=move |_| live.reconnect()
                                        >
                                            "Reconnect SSE"
                                        </button>
                                    </div>
                                </div>
                            </Show>

                            <button
                                type="button"
                                aria-label="Developer diagnostics"
                                aria-expanded=move || expanded.get().to_string()
                                class="flex flex-col items-center gap-1.5 rounded-l-lg border border-r-0 border-slate-700/90 bg-slate-950/90 px-1 py-2 font-mono text-[10px] text-slate-200 shadow-lg shadow-black/50 backdrop-blur transition hover:border-cyan-500/60 cursor-pointer"
                                on:click=move |_| expanded.update(|v| *v = !*v)
                            >
                                <span class=move || {
                                    if live.connection.get() == ConnectionState::Connected {
                                        "status-dot-emerald animate-pulse"
                                    } else {
                                        "status-dot-amber"
                                    }
                                }></span>
                                <span class="[writing-mode:vertical-rl] text-cyan-300 font-semibold">"DEV"</span>
                                <span class="[writing-mode:vertical-rl]">
                                    {move || {
                                        let ms = live
                                            .connect_ms
                                            .get()
                                            .map(|m| format!("{m}ms"))
                                            .unwrap_or_else(|| "…".to_string());
                                        format!("SSE {ms} · {} ev", live.events_received.get())
                                    }}
                                </span>
                            </button>
                        </div>
                    }
                    .into_any(),
                    _ => ().into_any(),
                }
            }}
        </Transition>
    }
}
