//! The browser's side of [`events`](crate::events): one connection for the
//! whole app, and which reads each message makes stale.
use std::collections::BTreeMap;

use leptos::{
    prelude::*,
    reactive::{owner::Owner, signal::MappedSignal},
};

use crate::events::{FlowEvent, LiveEvent};

mod changes;
pub use changes::{Changes, FeedKey, FlowFeed, Listener};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectionState {
    Connecting,
    Connected,
    Disconnected,
}

#[cfg(any(feature = "hydrate", test))]
impl ConnectionState {
    // Initial hydration and intentional stream replacements are silent. Once a
    // failure is detected, keep the warning up until the stream actually opens.
    fn opening(self) -> Self {
        match self {
            Self::Disconnected => Self::Disconnected,
            Self::Connecting | Self::Connected => Self::Connecting,
        }
    }
}

#[derive(Clone, Copy)]
pub struct LiveEvents {
    changes: RwSignal<Changes>,
    /// One memo per feed read so far, so a reader reruns only when its own
    /// feed moves rather than on every event. Owned by the app root, not by
    /// whichever reader asked first.
    feeds: StoredValue<BTreeMap<FeedKey, Memo<u64>>>,
    generation: Memo<u64>,
    owner: StoredValue<Owner>,
    pub connection: RwSignal<ConnectionState>,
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
        self.changes.update(|changes| changes.apply(&FlowEvent::Resync.into()));
    }

    /// The feed's version, tracking only that feed.
    pub fn version(self, feed: impl Into<FeedKey>) -> u64 {
        self.feed(feed.into()).get()
    }

    fn feed(self, feed: FeedKey) -> Memo<u64> {
        if let Some(memo) = self.feeds.with_value(|feeds| feeds.get(&feed).copied()) {
            return memo;
        }
        let changes = self.changes;
        let memo = self.owner.with_value(|owner| {
            owner.with(|| Memo::new(move |_| changes.with(|c| c.version(feed))))
        });
        self.feeds.update_value(|feeds| {
            feeds.insert(feed, memo);
        });
        memo
    }

    /// Changes whenever the stream reopens or lags, so a card table shows the
    /// next state as a new baseline instead of replaying arrivals.
    pub fn resync_generation(self) -> u64 {
        self.generation.get()
    }

    pub fn is_connected(self) -> bool {
        self.connection.get_untracked() == ConnectionState::Connected
    }

    /// This page changed something. The stream says so too, unless it's down.
    pub fn written(self, event: impl Into<LiveEvent>) {
        if !self.is_connected() {
            let event = event.into();
            self.changes.update(|changes| changes.apply(&event));
        }
    }

    // A committed write is normally observed through SSE. If the stream is down,
    // update the same dependencies locally, then reconcile when it opens again.
    pub fn after_write<T: Send + Sync + 'static>(
        self,
        result: MappedSignal<Option<Result<T, ServerFnError>>>,
        event: impl Into<LiveEvent>,
    ) {
        let event = event.into();
        Effect::new(move |_| {
            if result.with(|r| matches!(r, Some(Ok(_)))) {
                self.written(event.clone());
            }
        });
    }

    pub fn watch_auth<T: Send + Sync + 'static>(
        self,
        result: MappedSignal<Option<Result<T, ServerFnError>>>,
        changed: fn(&T) -> bool,
    ) {
        Effect::new(move |_| {
            if result.with(|r| matches!(r, Some(Ok(value)) if changed(value))) {
                self.reconnect();
            }
        });
    }
}

pub fn use_live_events() -> LiveEvents {
    expect_context::<LiveEvents>()
}

/// Provide a single app-wide SSE connection in Leptos context. `listener` says
/// what each of the app's own messages makes stale. No-op on SSR; connects on
/// WASM hydration.
pub fn provide_live_events(listener: Listener) -> LiveEvents {
    let changes = RwSignal::new(Changes::new(listener));
    let live = LiveEvents {
        changes,
        feeds: StoredValue::new(BTreeMap::new()),
        generation: Memo::new(move |_| changes.with(Changes::resync_generation)),
        owner: StoredValue::new(Owner::current().expect("live events are provided under the app's owner")),
        connection: RwSignal::new(ConnectionState::Connecting),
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
            let _ = self.source.remove_event_listener_with_callback(
                "ping",
                self._on_ping.as_ref().unchecked_ref(),
            );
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

    let lifecycle = StoredValue::new_local(Option::<LifecycleGuards>::None);
    let suspended = StoredValue::new(false);
    if let Some(window) = web_sys::window() {
        let doc = window.document();
        let activity = last_activity_ms.clone();
        // Only an open, healthy stream needs a foreground refresh. Native retry
        // owns CONNECTING until it times out. Replacement streams refresh on open.
        let recover = Rc::new(move |foreground: bool| {
            if suspended.get_value()
                || doc
                    .as_ref()
                    .is_some_and(|d| d.visibility_state() != VisibilityState::Visible)
            {
                return;
            }
            let state = active.with_value(|a| a.as_ref().map(|s| s.source.ready_state()));
            let age = js_sys::Date::now() - activity.get();
            match state {
                Some(EventSource::OPEN) if age <= 25_000.0 => {
                    if foreground {
                        live.resync();
                    }
                }
                Some(EventSource::CONNECTING) if age <= 8_000.0 => {}
                _ => {
                    if state.is_some() {
                        live.connection.set(ConnectionState::Disconnected);
                    }
                    live.reconnect();
                }
            }
        });
        let on_vis = window.document().map(|doc| {
            let recover = recover.clone();
            let cb = Closure::<dyn FnMut()>::new(move || recover(true));
            let _ = doc
                .add_event_listener_with_callback("visibilitychange", cb.as_ref().unchecked_ref());
            cb
        });
        let online = recover.clone();
        let on_online = Closure::<dyn FnMut()>::new(move || online(false));
        let _ =
            window.add_event_listener_with_callback("online", on_online.as_ref().unchecked_ref());
        let on_pagehide = Closure::<dyn FnMut()>::new(move || {
            suspended.set_value(true);
            active.set_value(None);
            live.connection.update(|state| *state = state.opening());
        });
        let _ = window
            .add_event_listener_with_callback("pagehide", on_pagehide.as_ref().unchecked_ref());
        let on_pageshow = Closure::<dyn FnMut()>::new(move || {
            if suspended.get_value() {
                suspended.set_value(false);
                live.reconnect();
            }
        });
        let _ = window
            .add_event_listener_with_callback("pageshow", on_pageshow.as_ref().unchecked_ref());
        let wd_cb = Closure::<dyn FnMut()>::new(move || recover(false));
        let watchdog_handle = window
            .set_interval_with_callback_and_timeout_and_arguments_0(
                wd_cb.as_ref().unchecked_ref(),
                5000,
            )
            .ok();

        lifecycle.set_value(Some(LifecycleGuards {
            _on_vis: on_vis,
            _on_online: Some(on_online),
            _on_pagehide: Some(on_pagehide),
            _on_pageshow: Some(on_pageshow),
            watchdog_handle,
            _on_watchdog: Some(wd_cb),
        }));
    }

    let act_effect = last_activity_ms;
    Effect::new(move |_| {
        let _ = live.reconnect_tick.get();
        if suspended.get_value() {
            return;
        }
        // Drop any existing stream cleanly before opening a new one.
        active.set_value(None);
        live.connection.update(|state| *state = state.opening());
        act_effect.set(js_sys::Date::now());

        let Ok(source) = EventSource::new(crate::events::PATH) else {
            live.connection.set(ConnectionState::Disconnected);
            return;
        };
        let connect_started_ms = js_sys::Date::now();

        let act_open = act_effect.clone();
        let on_open = Closure::<dyn FnMut()>::new(move || {
            let now = js_sys::Date::now();
            act_open.set(now);
            let elapsed = (now - connect_started_ms).max(0.0) as u32;
            live.connect_ms.set(Some(elapsed));
            live.connection.set(ConnectionState::Connected);
            // Always resync on open (both initial open to close the SSR->hydration gap
            // and subsequent reconnects after sleep/drop/auth change).
            live.resync();
        });

        let act_ping = act_effect.clone();
        let on_ping = Closure::<dyn FnMut(MessageEvent)>::new(move |_ev: MessageEvent| {
            act_ping.set(js_sys::Date::now());
        });

        let act_msg = act_effect.clone();
        let on_message = Closure::<dyn FnMut(MessageEvent)>::new(move |ev: MessageEvent| {
            act_msg.set(js_sys::Date::now());
            let Some(raw) = ev.data().as_string() else {
                return;
            };
            *live.events_received.write() += 1;
            let Ok(event) = serde_json::from_str::<LiveEvent>(&raw) else {
                return;
            };
            let label = match event.read() {
                Some(FlowEvent::DevPing { seq, sent_at_ms }) => {
                    let rtt = (js_sys::Date::now() as i64 - sent_at_ms).max(0);
                    live.last_ping_rtt_ms.set(Some(rtt));
                    format!("dev_ping #{seq} ({rtt}ms)")
                }
                Some(FlowEvent::Resync) => {
                    live.resync();
                    "resync".to_string()
                }
                _ => {
                    live.changes.try_update(|changes| changes.apply(&event));
                    event.name().to_string()
                }
            };
            live.last_event_label.set(label);
        });

        // EventSource retries transient failures. The single watchdog covers
        // permanently closed and silent streams, without an orphaned retry timer.
        let on_error = Closure::<dyn FnMut()>::new(move || {
            live.connection.set(ConnectionState::Disconnected);
        });

        source.set_onopen(Some(on_open.as_ref().unchecked_ref()));
        source.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
        source.set_onerror(Some(on_error.as_ref().unchecked_ref()));
        let _ = source.add_event_listener_with_callback("ping", on_ping.as_ref().unchecked_ref());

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

#[cfg(test)]
mod tests {
    use super::ConnectionState::{Connected, Connecting, Disconnected};

    #[test]
    fn opening_is_silent_unless_recovering_from_a_failure() {
        assert_eq!(Connecting.opening(), Connecting);
        assert_eq!(Connected.opening(), Connecting);
        assert_eq!(Disconnected.opening(), Disconnected);
    }
}
