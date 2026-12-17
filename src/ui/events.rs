use leptos::prelude::*;

#[derive(Clone, Copy)]
pub struct LiveEvents {
    pub game_tick: RwSignal<u64>,
    pub roster_tick: RwSignal<u64>,
    pub scores_tick: RwSignal<u64>,
    pub effects_tick: RwSignal<u64>,
    pub box_tick: RwSignal<u64>,
    pub connected: RwSignal<bool>,
    // Lightweight client-side SSE diagnostics (read by dev-mode bar / panel)
    pub connect_ms: RwSignal<Option<u32>>,
    pub events_received: RwSignal<u64>,
    pub reconnect_count: RwSignal<u64>,
    pub resync_count: RwSignal<u64>,
    pub last_event_label: RwSignal<String>,
    pub last_ping_rtt_ms: RwSignal<Option<i64>>,
    reconnect_tick: RwSignal<u64>,
}

impl LiveEvents {
    /// Close and re-open `/api/events` so newly set/cleared auth cookies take effect.
    pub fn reconnect(&self) {
        *self.reconnect_count.write() += 1;
        *self.reconnect_tick.write() += 1;
    }

    /// Force-refresh all subscribers.
    pub fn resync(&self) {
        *self.resync_count.write() += 1;
        *self.game_tick.write() += 1;
        *self.roster_tick.write() += 1;
        *self.scores_tick.write() += 1;
        *self.effects_tick.write() += 1;
        *self.box_tick.write() += 1;
    }
}

pub fn use_live_events() -> LiveEvents {
    expect_context::<LiveEvents>()
}

/// Provide a single app-wide SSE connection in Leptos context.
/// No-op on SSR; connects via `EventSource("/api/events")` on WASM hydration.
pub fn provide_live_events() -> LiveEvents {
    let live = LiveEvents {
        game_tick: RwSignal::new(0),
        roster_tick: RwSignal::new(0),
        scores_tick: RwSignal::new(0),
        effects_tick: RwSignal::new(0),
        box_tick: RwSignal::new(0),
        connected: RwSignal::new(false),
        connect_ms: RwSignal::new(None),
        events_received: RwSignal::new(0),
        reconnect_count: RwSignal::new(0),
        resync_count: RwSignal::new(0),
        last_event_label: RwSignal::new("none".to_string()),
        last_ping_rtt_ms: RwSignal::new(None),
        reconnect_tick: RwSignal::new(0),
    };
    provide_context(live);

    #[cfg(feature = "hydrate")]
    connect_sse(live);

    live
}

#[cfg(feature = "hydrate")]
fn connect_sse(live: LiveEvents) {
    use std::{cell::Cell, rc::Rc};

    use wasm_bindgen::{closure::Closure, JsCast};
    use web_sys::{EventSource, MessageEvent, VisibilityState};

    use crate::models::ServerEvent;

    struct ActiveStream {
        source: EventSource,
        _on_open: Closure<dyn FnMut()>,
        _on_message: Closure<dyn FnMut(MessageEvent)>,
        _on_ping: Closure<dyn FnMut(MessageEvent)>,
        _on_error: Closure<dyn FnMut()>,
    }

    impl Drop for ActiveStream {
        fn drop(&mut self) {
            self.source.set_onopen(None);
            self.source.set_onmessage(None);
            self.source.set_onerror(None);
            let _ = self
                .source
                .remove_event_listener_with_callback("ping", self._on_ping.as_ref().unchecked_ref());
            self.source.close();
        }
    }

    struct LifecycleGuards {
        _on_vis: Option<Closure<dyn FnMut()>>,
        _on_online: Option<Closure<dyn FnMut()>>,
        _on_pagehide: Option<Closure<dyn FnMut()>>,
        _on_pageshow: Option<Closure<dyn FnMut()>>,
        watchdog_handle: Option<i32>,
        _on_watchdog: Option<Closure<dyn FnMut()>>,
    }

    impl Drop for LifecycleGuards {
        fn drop(&mut self) {
            if let Some(window) = web_sys::window() {
                if let Some(h) = self.watchdog_handle {
                    window.clear_interval_with_handle(h);
                }
                if let (Some(doc), Some(cb)) = (window.document(), &self._on_vis) {
                    let _ = doc.remove_event_listener_with_callback(
                        "visibilitychange",
                        cb.as_ref().unchecked_ref(),
                    );
                }
                if let Some(cb) = &self._on_online {
                    let _ = window
                        .remove_event_listener_with_callback("online", cb.as_ref().unchecked_ref());
                }
                if let Some(cb) = &self._on_pagehide {
                    let _ = window.remove_event_listener_with_callback(
                        "pagehide",
                        cb.as_ref().unchecked_ref(),
                    );
                }
                if let Some(cb) = &self._on_pageshow {
                    let _ = window.remove_event_listener_with_callback(
                        "pageshow",
                        cb.as_ref().unchecked_ref(),
                    );
                }
            }
        }
    }

    let active = StoredValue::new_local(Option::<ActiveStream>::None);
    let last_activity_ms = Rc::new(Cell::new(js_sys::Date::now()));

    // Attach browser lifecycle listeners + 5s heartbeat watchdog once:
    // - `visibilitychange` & `pageshow`: instant resync + reconnect if socket dropped or stale
    // - `online`: immediate reconnect + resync when LTE/Wi-Fi returns
    // - `pagehide`: close EventSource so refreshes/closed tabs don't hog HTTP/1.1 slots
    // - watchdog: detects half-open zombie mobile TCP sockets (missed `ping`s) or permanent `CLOSED`
    let lifecycle = StoredValue::new_local(Option::<LifecycleGuards>::None);
    if let Some(window) = web_sys::window() {
        let act_vis = last_activity_ms.clone();
        let on_vis = window.document().map(|doc| {
            let doc_chk = doc.clone();
            let cb = Closure::<dyn FnMut()>::new(move || {
                if doc_chk.visibility_state() == VisibilityState::Visible {
                    live.resync();
                    let stale = (js_sys::Date::now() - act_vis.get()) > 15_000.0;
                    let needs_reconnect = !live.connected.get_untracked()
                        || stale
                        || active.with_value(|a| {
                            a.as_ref()
                                .is_none_or(|s| s.source.ready_state() == EventSource::CLOSED)
                        });
                    if needs_reconnect {
                        live.reconnect();
                    }
                }
            });
            let _ = doc
                .add_event_listener_with_callback("visibilitychange", cb.as_ref().unchecked_ref());
            cb
        });

        let on_online = {
            let cb = Closure::<dyn FnMut()>::new(move || {
                live.reconnect();
                live.resync();
            });
            let _ = window.add_event_listener_with_callback("online", cb.as_ref().unchecked_ref());
            Some(cb)
        };

        let on_pagehide = {
            let cb = Closure::<dyn FnMut()>::new(move || {
                active.set_value(None);
                live.connected.set(false);
            });
            let _ =
                window.add_event_listener_with_callback("pagehide", cb.as_ref().unchecked_ref());
            Some(cb)
        };

        let act_ps = last_activity_ms.clone();
        let on_pageshow = {
            let cb = Closure::<dyn FnMut()>::new(move || {
                let stale = (js_sys::Date::now() - act_ps.get()) > 15_000.0;
                let missing_or_closed = active.with_value(|a| {
                    a.as_ref()
                        .is_none_or(|s| s.source.ready_state() == EventSource::CLOSED)
                });
                if missing_or_closed || !live.connected.get_untracked() || stale {
                    live.reconnect();
                }
            });
            let _ =
                window.add_event_listener_with_callback("pageshow", cb.as_ref().unchecked_ref());
            Some(cb)
        };

        let act_wd = last_activity_ms.clone();
        let doc_wd = window.document();
        let wd_cb = Closure::<dyn FnMut()>::new(move || {
            let visible = doc_wd
                .as_ref()
                .is_none_or(|d| d.visibility_state() == VisibilityState::Visible);
            if !visible {
                return;
            }
            let age_ms = js_sys::Date::now() - act_wd.get();
            let closed_or_missing = active.with_value(|a| {
                a.as_ref()
                    .is_none_or(|s| s.source.ready_state() == EventSource::CLOSED)
            });
            let zombie_open = live.connected.get_untracked() && age_ms > 25_000.0;
            let stuck_connecting = !live.connected.get_untracked() && age_ms > 8_000.0;
            if closed_or_missing || zombie_open || stuck_connecting {
                act_wd.set(js_sys::Date::now());
                live.reconnect();
            }
        });
        let watchdog_handle = window
            .set_interval_with_callback_and_timeout_and_arguments_0(
                wd_cb.as_ref().unchecked_ref(),
                5000,
            )
            .ok();

        lifecycle.set_value(Some(LifecycleGuards {
            _on_vis: on_vis,
            _on_online: on_online,
            _on_pagehide: on_pagehide,
            _on_pageshow: on_pageshow,
            watchdog_handle,
            _on_watchdog: Some(wd_cb),
        }));
    }

    let act_effect = last_activity_ms;
    Effect::new(move |_| {
        let _ = live.reconnect_tick.get();
        // Drop any existing stream cleanly before opening a new one.
        active.set_value(None);
        live.connected.set(false);
        act_effect.set(js_sys::Date::now());

        let Ok(source) = EventSource::new("/api/events") else {
            return;
        };
        let connect_started_ms = js_sys::Date::now();

        let act_open = act_effect.clone();
        let on_open = Closure::<dyn FnMut()>::new(move || {
            let now = js_sys::Date::now();
            act_open.set(now);
            let elapsed = (now - connect_started_ms).max(0.0) as u32;
            live.connect_ms.set(Some(elapsed));
            live.connected.set(true);
            // Always resync on open (both initial open to close the SSR->hydration gap
            // and subsequent reconnects after sleep/drop/auth change) (R11).
            live.resync();
        });

        let act_ping = act_effect.clone();
        let on_ping = Closure::<dyn FnMut(MessageEvent)>::new(move |_ev: MessageEvent| {
            act_ping.set(js_sys::Date::now());
            if !live.connected.get_untracked() {
                live.connected.set(true);
            }
        });

        let act_msg = act_effect.clone();
        let on_message = Closure::<dyn FnMut(MessageEvent)>::new(move |ev: MessageEvent| {
            act_msg.set(js_sys::Date::now());
            if !live.connected.get_untracked() {
                live.connected.set(true);
            }
            let Some(raw) = ev.data().as_string() else {
                return;
            };
            *live.events_received.write() += 1;
            match serde_json::from_str::<ServerEvent>(&raw) {
                Ok(ServerEvent::GameChanged { .. }) => {
                    live.last_event_label.set("game_changed".to_string());
                    *live.game_tick.write() += 1;
                    *live.scores_tick.write() += 1;
                    *live.effects_tick.write() += 1;
                }
                Ok(ServerEvent::RosterChanged { .. }) => {
                    live.last_event_label.set("roster_changed".to_string());
                    *live.roster_tick.write() += 1;
                }
                Ok(ServerEvent::ScoresChanged { .. }) => {
                    live.last_event_label.set("scores_changed".to_string());
                    *live.scores_tick.write() += 1;
                }
                Ok(ServerEvent::EffectsChanged { .. }) => {
                    live.last_event_label.set("effects_changed".to_string());
                    *live.effects_tick.write() += 1;
                }
                Ok(ServerEvent::BoxUpdated { .. }) => {
                    live.last_event_label.set("box_updated".to_string());
                    *live.box_tick.write() += 1;
                }
                Ok(ServerEvent::DevPing { seq, sent_at_ms }) => {
                    let rtt = (js_sys::Date::now() as i64 - sent_at_ms).max(0);
                    live.last_ping_rtt_ms.set(Some(rtt));
                    live.last_event_label.set(format!("dev_ping #{seq} ({rtt}ms)"));
                }
                Ok(ServerEvent::Resync) => {
                    live.last_event_label.set("resync".to_string());
                    live.resync();
                }
                Err(_) => {}
            }
        });

        let source_err = source.clone();
        let on_error = Closure::<dyn FnMut()>::new(move || {
            live.connected.set(false);
            // If the browser permanently closed the EventSource instead of auto-retrying,
            // force a clean re-open after a short backoff (also backed up by the 5s watchdog).
            if source_err.ready_state() == EventSource::CLOSED {
                if let Some(w) = web_sys::window() {
                    let retry = Closure::once_into_js(move || {
                        if !live.connected.get_untracked() {
                            live.reconnect();
                        }
                    });
                    let _ = w.set_timeout_with_callback_and_timeout_and_arguments_0(
                        retry.unchecked_ref(),
                        1500,
                    );
                }
            }
        });

        source.set_onopen(Some(on_open.as_ref().unchecked_ref()));
        source.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
        source.set_onerror(Some(on_error.as_ref().unchecked_ref()));
        let _ =
            source.add_event_listener_with_callback("ping", on_ping.as_ref().unchecked_ref());

        active.set_value(Some(ActiveStream {
            source,
            _on_open: on_open,
            _on_message: on_message,
            _on_ping: on_ping,
            _on_error: on_error,
        }));
    });

    on_cleanup(move || {
        active.set_value(None);
        lifecycle.set_value(None);
    });
}
