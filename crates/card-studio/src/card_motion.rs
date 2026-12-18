//! Browser motion decorates the keyed cards supplied by the caller. Game state never
//! depends on animation callbacks or the current scroll position.
use leptos::{html, prelude::*};

#[cfg(feature = "hydrate")]
mod browser {
    use wasm_bindgen::prelude::*;

    #[wasm_bindgen(module = "/src/card_motion.js")]
    extern "C" {
        pub fn fan(root: &web_sys::Element) -> js_sys::Function;
        pub fn inspect(dialog: &web_sys::Element, source: Option<web_sys::Element>);
    }
}

pub type CardAnchor = NodeRef<html::Div>;

/// Source element IDs refer to the visible face or back of a pile.
#[derive(Clone, Copy, Default)]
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

/// Native horizontal scrolling owns the gesture. Keep each child's key stable as
/// the hand changes so only newly mounted slots receive an entrance.
#[component]
pub fn CardFan(
    #[prop(optional)] initial: usize,
    #[prop(default = None)] locked: Option<Signal<bool>>,
    #[prop(default = "Hand")] label: &'static str,
    children: Children,
) -> impl IntoView {
    let root = CardAnchor::new();
    let locked = move || locked.is_some_and(|value| value.get());
    #[cfg(feature = "hydrate")]
    Effect::new(move |_| {
        if let Some(el) = root.get() {
            let dispose = StoredValue::new_local(browser::fan(&el));
            on_cleanup(move || {
                dispose.with_value(|f| {
                    let _ = f.call0(&wasm_bindgen::JsValue::NULL);
                })
            });
        }
    });
    view! {
        <div class="card-fan" data-initial=initial class:locked=locked node_ref=root role="region" aria-label=label aria-roledescription="carousel">
            <div class="fan-track">{children()}</div>
            <div class="fan-nav" inert=locked>
                <button data-step="-1" aria-label="Previous card">"‹"</button>
                <div class="fan-dots" aria-hidden="true"></div>
                <button data-step="1" aria-label="Next card">"›"</button>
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
    let (motion, source) = match arrival {
        Arrival::Resting => ("rest", ""),
        Arrival::Deal(id) => ("deal", id),
        Arrival::FaceUp(id) => ("face-up", id),
        Arrival::Reveal(id) => ("reveal", id),
        Arrival::Incoming => ("incoming", ""),
        Arrival::Lottery { backfire } => {
            (if backfire { "backfire" } else { "lottery" }, "curse-stack")
        }
    };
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
    Effect::new(move |_| {
        if let Some(el) = dialog.get() {
            browser::inspect(&el, origin.and_then(|r| r.get_untracked()).map(Into::into));
        }
    });
    #[cfg(not(feature = "hydrate"))]
    let _ = origin;
    view! {
        <dialog class="card-inspection" aria-label=label node_ref=dialog on:close=move |_| on_close.run(())>
            <form method="dialog">
                <button aria-label="Close" autofocus>"×"</button>
            </form>
            {children()}
        </dialog>
    }
}
