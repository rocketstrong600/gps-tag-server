//! Card motion. The browser runs every animation natively from
//! `style/card-motion.css`: the fan pose follows the scroll position, and
//! arrivals, the curse shuffle and inspection play CSS keyframes. The app only
//! measures a path once, starts the motion and cleans up. Game state never
//! depends on animation callbacks or the current scroll position.
use leptos::{html, prelude::*};

#[cfg(feature = "hydrate")]
mod browser;

pub type CardAnchor = NodeRef<html::Div>;

/// Source element IDs refer to the visible face or back of a pile.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Arrival {
    #[default]
    Resting,
    Deal(&'static str),
    FaceUp(&'static str),
    Reveal(&'static str),
    Incoming,
    Lottery {
        backfire: bool,
    },
}

impl Arrival {
    /// The `data-arrival` motion and the `data-source` element it starts from.
    pub fn motion(self) -> (&'static str, &'static str) {
        match self {
            Self::Resting => ("rest", ""),
            Self::Deal(id) => ("deal", id),
            Self::FaceUp(id) => ("face-up", id),
            Self::Reveal(id) => ("reveal", id),
            Self::Incoming => ("incoming", ""),
            Self::Lottery { backfire } => {
                (if backfire { "backfire" } else { "lottery" }, "curse-stack")
            }
        }
    }
}

/// Position markers below the fan. The browser controller keeps them in step
/// with the scroll position and the slots in the track.
#[derive(Clone, Default, PartialEq)]
pub struct FanDots {
    pub count: usize,
    pub current: usize,
    pub lit: Vec<bool>,
}

/// Native horizontal scrolling owns the gesture and CSS owns the pose. Keep each
/// child's key stable as the hand changes so only newly mounted slots receive an
/// entrance.
#[component]
pub fn CardFan(
    #[prop(optional)] initial: usize,
    #[prop(default = None)] locked: Option<Signal<bool>>,
    #[prop(default = "Hand")] label: &'static str,
    children: Children,
) -> impl IntoView {
    let root = CardAnchor::new();
    let locked = move || locked.is_some_and(|value| value.get());
    let dots = RwSignal::new(FanDots::default());
    #[cfg(feature = "hydrate")]
    Effect::new(move |_| {
        if let Some(el) = root.get() {
            let fan = StoredValue::new_local(Some(browser::Fan::mount(el.into(), initial, dots)));
            on_cleanup(move || {
                fan.update_value(|fan| {
                    if let Some(fan) = fan.take() {
                        fan.dispose();
                    }
                })
            });
        }
    });
    let at_end = move || dots.with(|d| d.current + 1 >= d.count);
    view! {
        <div class="card-fan" data-initial=initial class:locked=locked node_ref=root role="region" aria-label=label aria-roledescription="carousel">
            <div class="fan-track">{children()}</div>
            <div class="fan-nav" inert=locked>
                <button data-step="-1" aria-label="Previous card" disabled=move || dots.with(|d| d.current == 0)>"‹"</button>
                <div class="fan-dots" aria-hidden="true">
                    {move || dots.with(|d| (0..d.count).map(|i| view! {
                        <i class:current=i == d.current class:lit=d.lit.get(i).copied().unwrap_or(false)></i>
                    }).collect_view())}
                </div>
                <button data-step="1" aria-label="Next card" disabled=at_end>"›"</button>
            </div>
        </div>
    }
}

#[component]
pub fn CardSlot(
    anchor: CardAnchor,
    #[prop(optional)] arrival: Arrival,
    children: Children,
) -> impl IntoView {
    let (motion, source) = arrival.motion();
    view! {
        <div class="card-slot" data-arrival=motion data-source=source>
            <div class="card-leaf" node_ref=anchor>{children()}</div>
        </div>
    }
}

/// Native dialog dismissal, focus containment and focus return. Callers supply
/// the face and any contextual actions.
#[component]
pub fn CardInspection(
    label: String,
    #[prop(default = None)] origin: Option<CardAnchor>,
    on_close: Callback<()>,
    children: Children,
) -> impl IntoView {
    let dialog = NodeRef::<html::Dialog>::new();
    #[cfg(feature = "hydrate")]
    let inspection = StoredValue::new_local(None::<browser::Inspection>);
    #[cfg(feature = "hydrate")]
    Effect::new(move |_| {
        if let Some(el) = dialog.get() {
            let source = origin.and_then(|r| r.get_untracked()).map(Into::into);
            inspection.set_value(Some(browser::Inspection::open(el, source)));
        }
    });
    #[cfg(not(feature = "hydrate"))]
    let _ = origin;
    // Every way out returns the card to its slot first.
    let dismiss = move |ev: leptos::ev::Event| {
        #[cfg(feature = "hydrate")]
        inspection.with_value(|i| {
            if let Some(i) = i {
                i.dismiss(&ev);
            }
        });
        #[cfg(not(feature = "hydrate"))]
        let _ = ev;
    };
    view! {
        // Focusable, so opening a card can focus the dialog rather than Close.
        <dialog class="card-inspection" aria-label=label node_ref=dialog tabindex="-1"
            on:close=move |_| on_close.run(())
            on:cancel=move |ev| dismiss(ev)
            on:click=move |ev| {
                #[cfg(feature = "hydrate")]
                if browser::Inspection::backdrop_dismisses(&ev) {
                    dismiss(ev.into());
                }
                #[cfg(not(feature = "hydrate"))]
                let _ = ev;
            }>
            <form method="dialog" on:submit=move |ev| dismiss(ev.into())>
                <button aria-label="Close">"×"</button>
            </form>
            {children()}
        </dialog>
    }
}
