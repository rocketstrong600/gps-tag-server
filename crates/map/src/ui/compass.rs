//! The phone's compass.
//!
//! A phone gives its heading against magnetic north. An iPhone gives it as a
//! heading, once the player allows it, and only asks them after a tap. An
//! Android phone gives the angles it's held at; Chrome allows that unless the
//! player has changed the setting, and plans to ask as an iPhone does. Both
//! need a page on HTTPS, and a laptop has nothing to give.
//!
//! A bearing on the map is from true north. The server knows how far apart the
//! two are (`map::server::magnetic`).
use std::future::Future;
#[cfg(feature = "hydrate")]
use std::time::Duration;

use leptos::{prelude::*, task::spawn_local};

/// What the phone's compass says.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
pub enum Compass {
    /// Nothing yet.
    #[default]
    Starting,
    /// How far the phone points from magnetic north, in degrees. It isn't
    /// wrapped at 360, so a dial can follow it past north.
    Pointing(f64),
    /// It has to be asked for, from a tap.
    Asks,
    /// The player said no.
    Refused,
    /// The phone has said nothing for [`PATIENCE`].
    Silent,
}

/// How long to wait for a first heading before saying there isn't one.
#[cfg(feature = "hydrate")]
const PATIENCE: Duration = Duration::from_secs(3);

/// The player's answer to using the compass.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
pub enum Permission {
    Granted,
    Refused,
    /// They haven't been asked, and this wasn't the moment.
    NotAsked,
}

/// Ask to use the compass, on a phone that has to be asked. The question goes
/// out at once rather than when the answer is awaited, so call this in the tap
/// itself.
pub fn allow() -> impl Future<Output = Permission> + 'static {
    #[cfg(feature = "hydrate")]
    {
        browser::request()
    }
    #[cfg(not(feature = "hydrate"))]
    async {
        Permission::NotAsked
    }
}

/// The phone's compass, from [`use_compass`].
#[derive(Clone, Copy)]
pub struct PhoneCompass {
    pub says: RwSignal<Compass>,
    /// Bumped when the player allows it.
    allowed: RwSignal<u32>,
}

impl PhoneCompass {
    /// Ask the player, or find out what they've already said. A phone that has
    /// to ask only does from a tap.
    pub fn ask(self) {
        let answer = allow();
        spawn_local(async move {
            let says = match answer.await {
                Permission::Granted => Compass::Starting,
                Permission::Refused => Compass::Refused,
                Permission::NotAsked => Compass::Asks,
            };
            // A phone already giving its heading has nothing to ask about.
            if matches!(self.says.try_get_untracked(), None | Some(Compass::Pointing(_))) {
                return;
            }
            self.says.set(says);
            if says == Compass::Starting {
                self.allowed.update(|n| *n += 1);
            }
        });
    }
}

/// The phone's compass, read only while `on`.
pub fn use_compass(on: Signal<bool>) -> PhoneCompass {
    let phone = PhoneCompass {
        says: RwSignal::new(Compass::Starting),
        allowed: RwSignal::new(0),
    };
    phone.ask();
    #[cfg(feature = "hydrate")]
    {
        // Dropped with whatever shows it, which stops it.
        let listening = StoredValue::new_local(None::<browser::Listening>);
        Effect::new(move |_| {
            // It listens whatever the answer, in case a browser gives headings
            // without one, and afresh once it's allowed.
            phone.allowed.track();
            listening.set_value(on.get().then(|| browser::Listening::start(phone.says)));
        });
    }
    #[cfg(not(feature = "hydrate"))]
    let _ = on;
    phone
}

#[cfg(feature = "hydrate")]
mod browser {
    use flow::gps::{device_heading_deg, follow_heading};
    use js_sys::{Function, Promise, Reflect};
    use wasm_bindgen::{closure::Closure, JsCast, JsValue};
    use wasm_bindgen_futures::JsFuture;

    use super::*;

    /// Android's angles come in the first, against magnetic north. The second
    /// has the iPhone's heading, and on Android angles from any old start,
    /// which are no use.
    const EVENTS: [&str; 2] = ["deviceorientationabsolute", "deviceorientation"];

    /// The needle takes about this long to settle, which hides a phone's
    /// jitter without lagging behind a turn.
    const SETTLE_MS: f64 = 120.0;

    fn get(from: &JsValue, key: &str) -> Option<JsValue> {
        Reflect::get(from, &key.into()).ok().filter(|v| !v.is_undefined() && !v.is_null())
    }

    fn number(from: &JsValue, key: &str) -> Option<f64> {
        get(from, key)?.as_f64().filter(|n| n.is_finite())
    }

    pub fn request() -> impl Future<Output = Permission> + 'static {
        // Only a browser that has to ask has the function.
        let asked = get(&window(), "DeviceOrientationEvent").and_then(|class| {
            let ask = get(&class, "requestPermission")?.dyn_into::<Function>().ok()?;
            // Chrome takes `true` to mean the magnetometer as well, which is
            // what points north. Safari takes no arguments.
            Some(ask.call1(&class, &JsValue::TRUE))
        });
        async move {
            let Some(asked) = asked else { return Permission::Granted };
            let answer = match asked {
                Ok(promise) => JsFuture::from(Promise::resolve(&promise)).await,
                Err(e) => Err(e),
            };
            // Asked without a tap it throws, or says "prompt", if the player
            // hasn't decided.
            match answer.ok().and_then(|a| a.as_string()).as_deref() {
                Some("granted") => Permission::Granted,
                Some("denied") => Permission::Refused,
                _ => Permission::NotAsked,
            }
        }
    }

    /// How far the page is turned from the phone's natural way up.
    fn page_turn() -> f64 {
        let window: JsValue = window().into();
        get(&window, "screen")
            .and_then(|screen| number(&get(&screen, "orientation")?, "angle"))
            .or_else(|| number(&window, "orientation"))
            .unwrap_or(0.0)
    }

    /// Where the top of the page points, in degrees from magnetic north.
    fn heading(ev: &web_sys::Event) -> Option<f64> {
        if let Some(heading) = number(ev, "webkitCompassHeading") {
            // The accuracy is negative while the iPhone isn't sure.
            let sure = number(ev, "webkitCompassAccuracy").is_none_or(|a| a >= 0.0);
            return sure.then(|| heading + page_turn());
        }
        let absolute = ev.type_() == EVENTS[0] || get(ev, "absolute").is_some_and(|a| a.is_truthy());
        if !absolute {
            return None;
        }
        Some(device_heading_deg(number(ev, "alpha")?, number(ev, "beta")?, number(ev, "gamma")?, page_turn()))
    }

    /// Keeps a compass up to date until it's dropped.
    pub struct Listening {
        on_turn: Closure<dyn FnMut(web_sys::Event)>,
        patience: Option<TimeoutHandle>,
    }

    impl Listening {
        pub fn start(says: RwSignal<Compass>) -> Self {
            let pointing = move || match says.try_get_untracked() {
                Some(Compass::Pointing(heading)) => Some(heading),
                _ => None,
            };
            // Carries on from the heading it stopped at, or the dial would
            // unwind any full turns it had made.
            let mut last = pointing().map(|heading| (heading, f64::NEG_INFINITY));
            let on_turn = Closure::<dyn FnMut(web_sys::Event)>::new(move |ev: web_sys::Event| {
                let Some(next) = heading(&ev) else { return };
                let at = ev.time_stamp();
                let share = last.map_or(1.0, |(_, then)| 1.0 - (-(at - then).max(0.0) / SETTLE_MS).exp());
                let next = follow_heading(last.map(|(heading, _)| heading), next, share);
                last = Some((next, at));
                // Phones send 60 a second, most of them no different.
                if pointing().is_none_or(|drawn| (drawn - next).abs() >= 0.5) {
                    says.try_set(Compass::Pointing(next));
                }
            });
            for event in EVENTS {
                let _ = window().add_event_listener_with_callback(event, on_turn.as_ref().unchecked_ref());
            }
            let patience = set_timeout_with_handle(
                move || {
                    if says.try_get_untracked() == Some(Compass::Starting) {
                        says.set(Compass::Silent);
                    }
                },
                PATIENCE,
            )
            .ok();
            Self { on_turn, patience }
        }
    }

    impl Drop for Listening {
        fn drop(&mut self) {
            for event in EVENTS {
                let _ = window().remove_event_listener_with_callback(event, self.on_turn.as_ref().unchecked_ref());
            }
            if let Some(patience) = self.patience.take() {
                patience.clear();
            }
        }
    }
}
