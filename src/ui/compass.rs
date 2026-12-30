//! The phone's compass, and the live one it turns on a *Dowsing* card.
//!
//! A phone gives its heading against magnetic north. An iPhone gives it as a
//! heading, once the player allows it, and only asks them after a tap. An
//! Android phone gives the angles it's held at; Chrome allows that unless the
//! player has changed the setting, and plans to ask as an iPhone does. Both
//! need a page on HTTPS, and a laptop has nothing to give.
use std::{future::Future, time::Duration};

use card_studio::{
    card_drawing::{CompassDial, DrawnOn, Reading},
    card_table::InstanceId,
};
use flow::gps::{turn_deg, turn_text};
use leptos::{prelude::*, task::spawn_local};
use proof::camera::position;
use ui_kit::error_text;

use crate::{api::readings::read_bearing, models::BearingReading};

/// What the phone's compass says.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
enum Compass {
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

#[derive(Clone, Copy)]
struct PhoneCompass {
    says: RwSignal<Compass>,
    /// Bumped when the player allows it.
    allowed: RwSignal<u32>,
}

impl PhoneCompass {
    /// Ask the player, or find out what they've already said.
    fn ask(self) {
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
fn use_compass(on: Signal<bool>) -> PhoneCompass {
    let phone = PhoneCompass {
        says: RwSignal::new(Compass::Starting),
        allowed: RwSignal::new(0),
    };
    phone.ask();
    #[cfg(feature = "hydrate")]
    {
        // Dropped with the card, which stops it.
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

/// How often the bearing is read again as the team walks.
const READ_EVERY: Duration = Duration::from_secs(4);
/// And after the server refuses, which may be for a while.
const AFTER_REFUSAL: Duration = Duration::from_secs(10);

/// Why there's no new bearing.
#[derive(Clone, Debug, PartialEq)]
struct Trouble {
    text: String,
    /// It won't try again until the player says so.
    stopped: bool,
}

/// *Dowsing* in play: a compass on the card that turns with the phone, its
/// needle on The Box's signature. While the card shows it, it keeps asking
/// where the phone is and which way the signature lies from there.
#[component]
pub fn DowsingCompass(id: InstanceId, paused: Signal<bool>) -> impl IntoView {
    let DrawnOn { shown, .. } = expect_context();
    let phone = use_compass(shown);
    let read = RwSignal::new(None::<BearingReading>);
    let trouble = RwSignal::new(None::<Trouble>);
    let stopped = move || trouble.with(|t| t.as_ref().is_some_and(|t| t.stopped));

    let on = Memo::new(move |_| shown.get() && !paused.get() && !stopped());
    let again = RwSignal::new(0u32);
    let asking = StoredValue::new(false);
    let timer = StoredValue::new_local(None::<TimeoutHandle>);
    let wait = move |next: Option<TimeoutHandle>| {
        if let Some(Some(waiting)) = timer.try_update_value(|t| std::mem::replace(t, next)) {
            waiting.clear();
        }
    };
    Effect::new(move |_| {
        again.track();
        if !on.get() || asking.get_value() {
            return;
        }
        asking.set_value(true);
        wait(None);
        spawn_local(async move {
            let fix = position().await;
            // Put away or turned over meanwhile: say nothing of where the
            // phone is. It asks again when the card next shows it.
            if !on.try_get_untracked().unwrap_or(false) {
                asking.try_set_value(false);
                return;
            }
            let next = match fix {
                Ok(fix) => read_bearing(id, fix).await.map_err(|e| Trouble { text: error_text(&e), stopped: false }),
                // Once it has worked, the phone has only lost its place.
                Err(text) => Err(Trouble { text, stopped: read.try_with_untracked(Option::is_none).unwrap_or(true) }),
            };
            // The card may have been put away meanwhile.
            if again.is_disposed() {
                return;
            }
            asking.set_value(false);
            let pause = if next.is_ok() { READ_EVERY } else { AFTER_REFUSAL };
            match next {
                Ok(found) => {
                    read.set(Some(found));
                    trouble.set(None);
                }
                Err(e) => trouble.set(Some(e)),
            }
            let retry = move || {
                again.try_update(|n| *n = n.wrapping_add(1));
            };
            wait(set_timeout_with_handle(retry, pause).ok());
        });
    });
    on_cleanup(move || wait(None));

    let bearing = Memo::new(move |_| read.with(|r| r.as_ref().map(|r| r.bearing_deg)));
    // Bearings are from true north and the compass from magnetic.
    let heading = Memo::new(move |_| {
        let Compass::Pointing(heading) = phone.says.get() else { return None };
        Some(heading + read.with(|r| r.as_ref().map_or(0.0, |r| r.declination_deg)))
    });
    let headline = Memo::new(move |_| match (heading.get(), bearing.get()) {
        (Some(heading), Some(bearing)) => turn_text(turn_deg(heading, bearing)),
        _ => String::new(),
    });
    let text = Memo::new(move |_| {
        if paused.get() {
            return "The game is paused.".to_string();
        }
        trouble
            .with(|t| t.as_ref().map(|t| t.text.clone()))
            .or_else(|| read.with(|r| r.as_ref().map(|r| r.text.clone())))
            .unwrap_or_else(|| "Finding your location…".into())
    });
    // One line about the compass at a time; the heading itself changes too
    // often to build this from.
    let stance = Memo::new(move |_| match phone.says.get() {
        Compass::Pointing(_) => Compass::Pointing(0.0),
        other => other,
    });
    let extra = move || {
        if stopped() {
            return view! {
                <button type="button" class="reading-button" on:click=move |_| trouble.set(None)>"Try again"</button>
            }
            .into_any();
        }
        let hint = match stance.get() {
            Compass::Starting => return ().into_any(),
            Compass::Asks => {
                return view! {
                    <button type="button" class="reading-button" on:click=move |_| phone.ask()>"Turn on compass"</button>
                    <p class="reading-hint">"Until then, north is at the top."</p>
                }
                .into_any()
            }
            Compass::Pointing(_) => {
                return view! { <span class="sr-only">"Hold your phone flat and away from metal."</span> }.into_any()
            }
            Compass::Refused => {
                "The compass is off, so north is at the top. Allow motion sensors in your browser's settings, or restart it to be asked again."
            }
            Compass::Silent => "Your phone isn't giving a direction, so north is at the top.",
        };
        view! { <p class="reading-hint">{hint}</p> }.into_any()
    };
    view! {
        <Reading headline=headline text=text extra=move || extra
            art=move || view! { <CompassDial bearing=bearing heading=heading /> } />
    }
}
