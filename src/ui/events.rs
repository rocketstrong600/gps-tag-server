use leptos::prelude::*;

#[derive(Clone, Copy)]
pub struct LiveEvents {
    pub game_tick: RwSignal<u64>,
    pub roster_tick: RwSignal<u64>,
    pub scores_tick: RwSignal<u64>,
    pub effects_tick: RwSignal<u64>,
    pub box_tick: RwSignal<u64>,
    pub connected: RwSignal<bool>,
    reconnect_tick: RwSignal<u64>,
}

impl LiveEvents {
    /// Close and re-open `/api/events` so newly set/cleared auth cookies take effect.
    pub fn reconnect(&self) {
        *self.reconnect_tick.write() += 1;
    }

    /// Force-refresh all subscribers.
    pub fn resync(&self) {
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
    use web_sys::{EventSource, MessageEvent};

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

    let active = StoredValue::new_local(Option::<ActiveStream>::None);
    let had_connected = Rc::new(Cell::new(false));

    Effect::new(move |_| {
        let _ = live.reconnect_tick.get();
        // Drop any existing stream cleanly before opening a new one.
        active.set_value(None);
        live.connected.set(false);

        let Ok(source) = EventSource::new("/api/events") else {
            return;
        };

        let seen_open = had_connected.clone();
        let on_open = Closure::<dyn FnMut()>::new(move || {
            live.connected.set(true);
            // On reconnect after a drop/sleep, catch up on anything missed offline.
            if seen_open.replace(true) {
                live.resync();
            }
        });

        let on_message = Closure::<dyn FnMut(MessageEvent)>::new(move |ev: MessageEvent| {
            let Some(raw) = ev.data().as_string() else {
                return;
            };
            match serde_json::from_str::<ServerEvent>(&raw) {
                Ok(ServerEvent::GameChanged { .. }) => {
                    *live.game_tick.write() += 1;
                    *live.scores_tick.write() += 1;
                    *live.effects_tick.write() += 1;
                }
                Ok(ServerEvent::RosterChanged { .. }) => *live.roster_tick.write() += 1,
                Ok(ServerEvent::ScoresChanged { .. }) => *live.scores_tick.write() += 1,
                Ok(ServerEvent::EffectsChanged { .. }) => *live.effects_tick.write() += 1,
                Ok(ServerEvent::BoxUpdated { .. }) => *live.box_tick.write() += 1,
                Ok(ServerEvent::Resync) => live.resync(),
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
    });
}
