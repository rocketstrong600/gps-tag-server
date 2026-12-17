//! Reusable mobile-first Swipeable Tabs component (`SwipeTabs`).
//!
//! Uses native CSS Scroll-Snap (`overflow-x: auto; scroll-snap-type: x mandatory;`)
//! for 60/120 Hz touch inertia and vertical-vs-horizontal scroll disambiguation,
//! synced two-way with either a top `.tab-bar` or a fixed mobile `.bottom-nav`.

use leptos::{html, prelude::*};

/// One pane inside a `SwipeTabs` container.
pub struct SwipeTabPane {
    pub id: &'static str,
    pub label: &'static str,
    pub badge: Option<Signal<Option<String>>>,
    pub view: AnyView,
}

impl SwipeTabPane {
    pub fn new(id: &'static str, label: &'static str, view: AnyView) -> Self {
        Self {
            id,
            label,
            badge: None,
            view,
        }
    }

    pub fn with_badge(mut self, badge: Signal<Option<String>>) -> Self {
        self.badge = Some(badge);
        self
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum SwipeTabsNavPosition {
    /// Inline `.tab-bar` rendered above the swipe track.
    #[default]
    Top,
    /// Fixed `.bottom-nav` docked to the bottom of the viewport (ideal for mobile player HUD),
    /// with safe-area clearance for mobile browsers.
    BottomFixed,
}

#[cfg(feature = "hydrate")]
fn prefers_reduced_motion() -> bool {
    web_sys::window()
        .and_then(|w| {
            w.match_media("(prefers-reduced-motion: reduce)")
                .ok()
                .flatten()
        })
        .is_some_and(|mql| mql.matches())
}

#[cfg(feature = "hydrate")]
fn observe_track(track: web_sys::HtmlDivElement, active: RwSignal<usize>, width: RwSignal<i32>) {
    use wasm_bindgen::{closure::Closure, JsCast};
    let element = track.clone();
    let resize = move || {
        let measured = element.client_width();
        if measured > 0 && measured != width.get_untracked() {
            width.set(measured);
            scroll_track_to_pane(&element, active.get_untracked(), false);
        }
    };
    resize();
    let callback = Closure::<dyn FnMut()>::new(resize);
    if let Ok(observer) = web_sys::ResizeObserver::new(callback.as_ref().unchecked_ref()) {
        observer.observe(&track);
        let guard = StoredValue::new_local((observer, callback));
        on_cleanup(move || guard.with_value(|(observer, _)| observer.disconnect()));
    }
}

#[cfg(feature = "hydrate")]
fn scroll_track_to_pane(track: &web_sys::HtmlDivElement, index: usize, smooth: bool) {
    use web_sys::{ScrollBehavior, ScrollToOptions};

    let width = track.client_width();
    if width <= 0 {
        return;
    }
    let use_smooth = smooth && !prefers_reduced_motion();
    if !use_smooth {
        track.set_scroll_left(width * (index as i32));
        return;
    }
    let opts = ScrollToOptions::new();
    opts.set_left((width as f64) * (index as f64));
    opts.set_top(0.0);
    opts.set_behavior(ScrollBehavior::Smooth);
    track.scroll_to_with_scroll_to_options(&opts);
}

#[component]
pub fn SwipeTabs(
    panes: Vec<SwipeTabPane>,
    /// Starting tab index (e.g. `1` to land on the center pane of a 3-pane layout).
    #[prop(default = 0)]
    initial_index: usize,
    /// Where to render the synced tab navigation bar.
    #[prop(default = SwipeTabsNavPosition::Top)]
    nav_position: SwipeTabsNavPosition,
    /// Optional selection retained by the parent across phase changes.
    #[prop(default = None)]
    active_index: Option<RwSignal<usize>>,
) -> impl IntoView {
    let pane_count = panes.len();
    let clamped_initial = if pane_count == 0 {
        0
    } else {
        initial_index.min(pane_count - 1)
    };

    let active = active_index.unwrap_or_else(|| RwSignal::new(clamped_initial));
    let track_ref = NodeRef::<html::Div>::new();
    let width = RwSignal::new(0i32);
    let buttons = StoredValue::new(
        (0..pane_count)
            .map(|_| NodeRef::<html::Button>::new())
            .collect::<Vec<_>>(),
    );

    #[cfg(feature = "hydrate")]
    Effect::new(move |_| {
        if let Some(track) = track_ref.get() {
            observe_track(track, active, width);
        }
    });

    let jump_to = move |idx: usize| {
        active.set(idx);
        #[cfg(feature = "hydrate")]
        if let Some(track) = track_ref.get_untracked() {
            scroll_track_to_pane(&track, idx, true);
        }
    };
    let on_track_scroll = move |_| {
        if let Some(track) = track_ref.get_untracked() {
            let measured = width.get_untracked();
            if measured <= 0 || measured != track.client_width() {
                return;
            }
            let idx = (track.scroll_left().max(0) as f64 / measured as f64).round() as usize;
            if idx < pane_count && idx != active.get_untracked() {
                active.set(idx);
            }
        }
    };

    let bottom = nav_position == SwipeTabsNavPosition::BottomFixed;
    let tabs = panes
        .iter()
        .enumerate()
        .map(|(idx, pane)| {
            let id = pane.id;
            let button = buttons.with_value(|refs| refs[idx]);
            let keydown = move |event: leptos::ev::KeyboardEvent| {
                let next = match event.key().as_str() {
                    "ArrowRight" => (idx + 1) % pane_count,
                    "ArrowLeft" => (idx + pane_count - 1) % pane_count,
                    "Home" => 0,
                    "End" => pane_count - 1,
                    _ => return,
                };
                event.prevent_default();
                jump_to(next);
                if let Some(button) = buttons.with_value(|refs| refs[next].get_untracked()) {
                    let _ = button.focus();
                }
            };
            view! {
                <button
                    node_ref=button type="button" role="tab"
                    id=format!("tab-{id}") aria-controls=format!("pane-{id}")
                    aria-selected=move || (active.get() == idx).to_string()
                    tabindex=move || if active.get() == idx { "0" } else { "-1" }
                    class=move || match (bottom, active.get() == idx) {
                        (true, true) => "bottom-nav-item-active flex-1 cursor-pointer",
                        (true, false) => "bottom-nav-item flex-1 cursor-pointer",
                        (false, true) => "tab-active",
                        (false, false) => "tab",
                    }
                    on:click=move |_| jump_to(idx) on:keydown=keydown
                >
                    {pane.label}
                    {pane.badge.map(|badge| move || badge.get().map(|text| view! {
                        <span class="badge-cyan">{text}</span>
                    }))}
                </button>
            }
        })
        .collect_view();

    view! {
        <div class=if bottom { "pb-24" } else { "space-y-4" }>
            <nav class=if bottom { "bottom-nav" } else { "block" }>
                <div role="tablist" aria-label="Game sections" class=if bottom { "bottom-nav-inner" } else { "tab-bar" }>
                    {tabs}
                </div>
            </nav>
            <div node_ref=track_ref class="swipe-tabs-track" on:scroll=on_track_scroll>
                {panes.into_iter().enumerate().map(|(idx, pane)| view! {
                    <div class="swipe-tabs-pane px-0.5 space-y-5" data-tab-id=pane.id
                        id=format!("pane-{}", pane.id) role="tabpanel"
                        aria-labelledby=format!("tab-{}", pane.id)
                        inert=move || (active.get() != idx).then_some("")
                        tabindex="0"
                    >
                        {pane.view}
                    </div>
                }).collect_view()}
            </div>
        </div>
    }
}
