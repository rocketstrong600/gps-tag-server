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
        _on_error: Closure<dyn FnMut()>,
    }

    impl Drop for ActiveStream {
        fn drop(&mut self) {
            self.source.set_onopen(None);
            self.source.set_onmessage(None);
            self.source.set_onerror(None);
            self.source.close();
        }
    }

    struct LifecycleGuards {
        _on_vis: Option<Closure<dyn FnMut()>>,
        _on_online: Option<Closure<dyn FnMut()>>,
        _on_pagehide: Option<Closure<dyn FnMut()>>,
    }

    impl Drop for LifecycleGuards {
        fn drop(&mut self) {
            if let Some(window) = web_sys::window() {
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
            }
        }
    }

    let active = StoredValue::new_local(Option::<ActiveStream>::None);
    let had_connected = Rc::new(Cell::new(false));

    // Attach browser lifecycle listeners once:
    // - `visibilitychange`: instant resync (and reconnect if socket dropped) when tab/phone wakes
    // - `online`: immediate reconnect + resync when LTE/Wi-Fi returns
    // - `pagehide`: close EventSource immediately so refreshes/closed tabs don't hog HTTP/1.1 slots
    let lifecycle = StoredValue::new_local(Option::<LifecycleGuards>::None);
    if let Some(window) = web_sys::window() {
        let on_vis = window.document().map(|doc| {
            let doc_chk = doc.clone();
            let cb = Closure::<dyn FnMut()>::new(move || {
                if doc_chk.visibility_state() == VisibilityState::Visible {
                    live.resync();
                    let needs_reconnect = !live.connected.get_untracked()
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

        lifecycle.set_value(Some(LifecycleGuards {
            _on_vis: on_vis,
            _on_online: on_online,
            _on_pagehide: on_pagehide,
        }));
    }

    Effect::new(move |_| {
        let _ = live.reconnect_tick.get();
        // Drop any existing stream cleanly before opening a new one.
        active.set_value(None);
        live.connected.set(false);

        let Ok(source) = EventSource::new("/api/events") else {
            return;
        };
        let connect_started_ms = js_sys::Date::now();

        let seen_open = had_connected.clone();
        let on_open = Closure::<dyn FnMut()>::new(move || {
            let elapsed = (js_sys::Date::now() - connect_started_ms).max(0.0) as u32;
            live.connect_ms.set(Some(elapsed));
            live.connected.set(true);
            // On reconnect after a drop/sleep/auth change, catch up on anything missed offline.
            if seen_open.replace(true) {
                live.resync();
            }
        });

        let on_message = Closure::<dyn FnMut(MessageEvent)>::new(move |ev: MessageEvent| {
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

        let on_error = Closure::<dyn FnMut()>::new(move || {
            live.connected.set(false);
        });

        source.set_onopen(Some(on_open.as_ref().unchecked_ref()));
        source.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
        source.set_onerror(Some(on_error.as_ref().unchecked_ref()));

        active.set_value(Some(ActiveStream {
            source,
            _on_open: on_open,
            _on_message: on_message,
            _on_error: on_error,
        }));
    });

    on_cleanup(move || {
        active.set_value(None);
        lifecycle.set_value(None);
    });
}
