//! The live compass a *Dowsing* card shows while it's in play.
use std::time::Duration;

use card_studio::{
    card_drawing::{CompassDial, DrawnOn, Reading},
    card_table::InstanceId,
};
use flow::gps::{turn_deg, turn_text};
use leptos::{prelude::*, task::spawn_local};
use map::ui::compass::{use_compass, Compass};
use proof::camera::position;
use ui_kit::error_text;

use crate::{api::readings::read_bearing, models::BearingReading};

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
