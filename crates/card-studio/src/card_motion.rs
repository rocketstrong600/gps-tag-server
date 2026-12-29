//! Card motion. The browser runs every animation natively from
//! `style/card-motion.css`: the fan pose follows the scroll position, and
//! arrivals, the shuffle and inspection play CSS keyframes. The app only
//! measures a path once, starts the motion and cleans up. Game state never
//! depends on animation callbacks or the current scroll position.
use leptos::{html, prelude::*};

use crate::card_type::CardKind;

#[cfg(feature = "hydrate")]
mod browser;

pub type CardAnchor = NodeRef<html::Div>;

/// How a card reaches the hand. One that names a type comes from its pile.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Arrival {
    #[default]
    Resting,
    Deal(CardKind),
    FaceUp(CardKind),
    Reveal(CardKind),
    /// From off the table, as a card another team plays.
    Incoming,
    /// Back from off the table, with an answer.
    Returned,
    /// Bought unseen, out of a shuffle.
    Lottery {
        kind: CardKind,
        backfire: bool,
    },
}

impl Arrival {
    /// The `data-arrival` motion and the `data-source` element it starts from.
    pub fn motion(self) -> (&'static str, String) {
        let (motion, pile) = match self {
            Self::Resting => ("rest", None),
            Self::Deal(kind) => ("deal", Some(kind)),
            Self::FaceUp(kind) => ("face-up", Some(kind)),
            Self::Reveal(kind) => ("reveal", Some(kind)),
            Self::Incoming => ("incoming", None),
            Self::Returned => ("returned", None),
            Self::Lottery { kind, backfire: false } => ("lottery", Some(kind)),
            Self::Lottery { kind, backfire: true } => ("backfire", Some(kind)),
        };
        (motion, pile.map(CardKind::pile_id).unwrap_or_default())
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
    #[prop(default = "Hand".to_string())]
    label: String,
    /// The host's, to follow which card is in front.
    #[prop(optional)]
    dots: RwSignal<FanDots>,
    /// A control for the row of dots under the cards.
    #[prop(optional, into)]
    tools: ViewFn,
    children: Children,
) -> impl IntoView {
    let root = CardAnchor::new();
    let locked = move || locked.is_some_and(|value| value.get());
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
                {tools.run()}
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
            on:cancel=dismiss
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

/// Bring a card to the centre of its fan, as tapping one there does.
pub fn centre(card: CardAnchor) {
    #[cfg(feature = "hydrate")]
    if let Some(el) = card.get_untracked() {
        browser::centre(&el);
    }
    #[cfg(not(feature = "hydrate"))]
    let _ = card;
}

/// Have the swipeable card in a clicked element hop up, to show the way to go.
pub fn hop(ev: &leptos::ev::MouseEvent) {
    #[cfg(feature = "hydrate")]
    browser::hop(ev);
    #[cfg(not(feature = "hydrate"))]
    let _ = ev;
}

/// Swipe a card up to commit its main action: play it, or buy it. The card
/// follows the finger, and settles back unless it's let go far or fast
/// enough. A tap still reaches the card. The cue on its lower edge names the
/// action, with arrows for the way to go and a tick once letting go will do
/// it, or says why it can't; tapped like a button, it has the card hop up
/// instead, unless `taps`. Keyboards and screen readers get the action as a button, hidden
/// until it's focused.
#[component]
pub fn SwipeUp(
    /// What a swipe does, as the button says it ("Play", "Buy"), or
    /// `None` when the card has nothing to commit.
    #[prop(into)]
    action: Signal<Option<String>>,
    /// Drawn beside the action's word, such as a camera.
    #[prop(optional, into)]
    icon: ViewFn,
    /// The action only opens something that can be closed again, such as the
    /// camera, so a tap on the cue does it too.
    #[prop(optional)]
    taps: bool,
    /// Why the action can't go now, shown in the cue instead.
    #[prop(optional, into)]
    blocked: Signal<Option<String>>,
    /// How long it's held up, under the reason.
    #[prop(optional, into)]
    wait: Signal<Option<String>>,
    /// Hold the card up, as while the host asks what to play it on.
    #[prop(optional, into)]
    raised: Signal<bool>,
    /// Throw the card off the top, as while its request is in flight. The
    /// card falls back if this clears while it's still here.
    #[prop(optional, into)]
    thrown: Signal<bool>,
    /// For a card in a row that scrolls sideways, as in the shop: whether
    /// it's the row's chosen card. Every card in the row swipes, chosen or
    /// not, and a sideways flick still scrolls the row. The cue follows
    /// the centre until a card is chosen, when its keyboard button appears.
    #[prop(optional, into)]
    chosen: Option<Signal<bool>>,
    on_commit: Callback<()>,
    children: Children,
) -> impl IntoView {
    let root = CardAnchor::new();
    let in_row = chosen.is_some();
    let chosen = chosen.unwrap_or(Signal::stored(true));
    let shown = move || chosen.get() && action.with(Option::is_some);
    let ready = move || action.with(Option::is_some) && blocked.with(Option::is_none);
    let live = move || ready() && !raised.get() && !thrown.get();
    #[cfg(feature = "hydrate")]
    Effect::new(move |_| {
        if let Some(el) = root.get() {
            let live = move || {
                action.with_untracked(Option::is_some)
                    && blocked.with_untracked(Option::is_none)
                    && !raised.get_untracked()
                    && !thrown.get_untracked()
            };
            let swipe = StoredValue::new_local(Some(browser::Swipe::mount(el.into(), live, move || {
                on_commit.run(())
            })));
            on_cleanup(move || {
                swipe.update_value(|swipe| {
                    if let Some(swipe) = swipe.take() {
                        swipe.dispose();
                    }
                })
            });
        }
    });
    view! {
        <div class="swipe-up" node_ref=root class:chosen=shown class:in-row=in_row
            class:live=live class:raised=raised class:thrown=thrown>
            {children()}
            <button type="button" class="swipe-commit" hidden=move || !shown()
                disabled=move || !live() on:click=move |ev| {
                    ev.stop_propagation();
                    on_commit.run(());
                }>{move || [action.get(), blocked.get(), wait.get()].into_iter().flatten().collect::<Vec<_>>().join(" · ")}</button>
            <p class="swipe-cue" aria-hidden="true" class:taps=taps class:blocked=move || blocked.with(Option::is_some)
                hidden=move || action.with(Option::is_none) || raised.get() || thrown.get()
                on:click=move |ev| if taps && live() {
                    ev.stop_propagation();
                    on_commit.run(());
                }>
                <svg class="way" viewBox="0 0 24 24" aria-hidden="true">
                    <path class="lift-arrow" d="M5 18l7-7 7 7M5 11l7-7 7 7"/>
                    <path class="release-mark" d="M4 12l5 5L20 6"/>
                </svg>
                {move || icon.run()}
                <span>{move || blocked.get().or_else(|| action.get())}{move || wait.get().map(|wait| view! { <b>{wait}</b> })}</span>
            </p>
        </div>
    }
}
