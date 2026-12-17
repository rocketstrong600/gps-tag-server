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
    /// paired with subtle swipe indicator pills above the track.
    BottomFixed,
}

#[cfg(feature = "hydrate")]
fn prefers_reduced_motion() -> bool {
    web_sys::window()
        .and_then(|w| w.match_media("(prefers-reduced-motion: reduce)").ok().flatten())
        .is_some_and(|mql| mql.matches())
}

#[cfg(feature = "hydrate")]
fn schedule_initial_snap(
    track: web_sys::HtmlDivElement,
    target_idx: usize,
    ready: RwSignal<bool>,
    attempts_left: u8,
) {
    use wasm_bindgen::{closure::Closure, JsCast};

    let width = track.client_width();
    if width > 0 {
        let want = width * (target_idx as i32);
        track.set_scroll_left(want);
        // Verify on the next animation frame that the browser didn't reset scroll_left
        // during initial scroll-snap/hydration layout before unlocking scroll sync.
        if let Some(window) = web_sys::window() {
            let track2 = track.clone();
            let cb = Closure::once_into_js(move || {
                let w2 = track2.client_width();
                if w2 > 0 {
                    let want2 = w2 * (target_idx as i32);
                    if (track2.scroll_left() - want2).abs() > 2 {
                        track2.set_scroll_left(want2);
                    }
                }
                let _ = ready.try_set(true);
            });
            let _ = window.request_animation_frame(cb.unchecked_ref());
        } else {
            let _ = ready.try_set(true);
        }
        return;
    }

    if attempts_left == 0 {
        let _ = ready.try_set(true);
        return;
    }

    if let Some(window) = web_sys::window() {
        let cb = Closure::once_into_js(move || {
            schedule_initial_snap(track, target_idx, ready, attempts_left - 1);
        });
        let _ = window.request_animation_frame(cb.unchecked_ref());
    } else {
        let _ = ready.try_set(true);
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
    /// Optional external signal if the parent wants to observe or jump to a tab index.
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
    let initialized = RwSignal::new(false);
    // Ignore browser scroll noise during initial mount/hydration layout until the initial snap settles.
    let ready = RwSignal::new(false);
    let last_scroll_idx = RwSignal::new(clamped_initial);

    // Snap instantaneously to `active` once laid out on first mount, and sync any external
    // `active_index` changes afterwards without creating a scroll feedback loop (U6).
    Effect::new(move |_| {
        let target_idx = active.get().min(pane_count.saturating_sub(1));
        let Some(track) = track_ref.get() else {
            return;
        };
        if !initialized.get_untracked() {
            initialized.set(true);
            last_scroll_idx.set(target_idx);
            #[cfg(feature = "hydrate")]
            {
                schedule_initial_snap(track, target_idx, ready, 15);
            }
            #[cfg(not(feature = "hydrate"))]
            {
                let _ = (track, ready);
            }
        } else if ready.get_untracked() && last_scroll_idx.get_untracked() != target_idx {
            last_scroll_idx.set(target_idx);
            #[cfg(feature = "hydrate")]
            scroll_track_to_pane(&track, target_idx, true);
        }
    });

    let jump_to = move |idx: usize| {
        if idx >= pane_count {
            return;
        }
        ready.set(true);
        last_scroll_idx.set(idx);
        active.set(idx);
        #[cfg(feature = "hydrate")]
        if let Some(track) = track_ref.get_untracked() {
            scroll_track_to_pane(&track, idx, true);
        }
    };

    let on_track_scroll = move |_| {
        #[cfg(feature = "hydrate")]
        {
            if !ready.get_untracked() {
                return;
            }
            if let Some(track) = track_ref.get_untracked() {
                let width = track.client_width();
                if width <= 0 {
                    return;
                }
                let raw = ((track.scroll_left() as f64) / (width as f64)).round();
                let idx = (raw.max(0.0) as usize).min(pane_count.saturating_sub(1));
                last_scroll_idx.set(idx);
                if active.get_untracked() != idx {
                    active.set(idx);
                }
            }
        }
    };

    let nav_items: Vec<(&'static str, &'static str, Option<Signal<Option<String>>>)> = panes
        .iter()
        .map(|p| (p.id, p.label, p.badge))
        .collect();
    let nav_items_top = nav_items.clone();
    let nav_items_bottom = nav_items;

    let wrapper_class = match nav_position {
        SwipeTabsNavPosition::Top => "space-y-4",
        SwipeTabsNavPosition::BottomFixed => "space-y-3 pb-24",
    };

    view! {
        <div class=wrapper_class>
            {match nav_position {
                SwipeTabsNavPosition::Top => view! {
                    <div class="tab-bar" role="tablist">
                        {nav_items_top
                            .into_iter()
                            .enumerate()
                            .map(|(idx, (_id, label, badge))| {
                                view! {
                                    <button
                                        type="button"
                                        role="tab"
                                        aria-selected=move || if active.get() == idx { "true" } else { "false" }
                                        class=move || {
                                            if active.get() == idx {
                                                "tab-active flex items-center justify-center gap-1.5"
                                            } else {
                                                "tab flex items-center justify-center gap-1.5"
                                            }
                                        }
                                        on:click=move |_| jump_to(idx)
                                    >
                                        <span>{label}</span>
                                        {badge.map(|sig| {
                                            move || sig.get().map(|text| view! {
                                                <span class="badge-cyan py-0 px-1.5 text-[10px]">{text}</span>
                                            })
                                        })}
                                    </button>
                                }
                            })
                            .collect_view()}
                    </div>
                }
                .into_any(),
                SwipeTabsNavPosition::BottomFixed => view! {
                    // Subtle page-indicator pills at top so users immediately see they can swipe left/right
                    <div class="flex items-center justify-center gap-2">
                        {nav_items_top
                            .into_iter()
                            .enumerate()
                            .map(|(idx, (_id, label, _badge))| {
                                view! {
                                    <button
                                        type="button"
                                        aria-current=move || (active.get() == idx).then_some("page")
                                        class=move || {
                                            if active.get() == idx {
                                                "rounded-full bg-cyan-400/20 border border-cyan-400/50 px-3 py-1 text-xs font-semibold text-cyan-200 transition cursor-pointer"
                                            } else {
                                                "rounded-full bg-slate-900/70 border border-slate-700 px-3 py-1 text-xs font-medium text-slate-300 hover:text-slate-100 transition cursor-pointer"
                                            }
                                        }
                                        on:click=move |_| jump_to(idx)
                                    >
                                        {label}
                                    </button>
                                }
                            })
                            .collect_view()}
                    </div>
                }
                .into_any(),
            }}

            // Native CSS scroll-snap track
            <div
                node_ref=track_ref
                class="swipe-tabs-track"
                on:scroll=on_track_scroll
            >
                {panes
                    .into_iter()
                    .map(|pane| {
                        view! {
                            <div class="swipe-tabs-pane px-0.5 space-y-5" data-tab-id=pane.id>
                                {pane.view}
                            </div>
                        }
                    })
                    .collect_view()}
            </div>

            {(nav_position == SwipeTabsNavPosition::BottomFixed).then(|| view! {
                <nav class="bottom-nav" aria-label="Game sections">
                    <div class="bottom-nav-inner">
                        {nav_items_bottom
                            .into_iter()
                            .enumerate()
                            .map(|(idx, (_id, label, badge))| {
                                view! {
                                    <button
                                        type="button"
                                        role="tab"
                                        aria-selected=move || if active.get() == idx { "true" } else { "false" }
                                        class=move || {
                                            if active.get() == idx {
                                                "bottom-nav-item-active flex-1 cursor-pointer"
                                            } else {
                                                "bottom-nav-item flex-1 cursor-pointer"
                                            }
                                        }
                                        on:click=move |_| jump_to(idx)
                                    >
                                        <span class="flex items-center gap-1">
                                            <span>{label}</span>
                                            {badge.map(|sig| {
                                                move || sig.get().map(|text| view! {
                                                    <span class="rounded-full bg-cyan-500/20 px-1.5 text-[10px] font-mono text-cyan-200">
                                                        {text}
                                                    </span>
                                                })
                                            })}
                                        </span>
                                    </button>
                                }
                            })
                            .collect_view()}
                    </div>
                </nav>
            })}
        </div>
    }
}
