//! A private street map for the player: the sectors, and only the indicators
//! their team may see. Phone GPS stays on the device.
use flow::live::{use_live_events, FeedKey, FlowFeed};
use leptos::{html, prelude::*};

use crate::{
    api::get_player_map,
    events::MapFeed,
    model::{Indicator, MapView},
};

/// A button that opens the map. Put it outside whatever a live update draws
/// again, such as the scores, or that closes the map.
#[component]
pub fn PlayerMap(
    game_id: i64,
    /// What says who has which role. When it changes, what only a role may see
    /// goes at once.
    #[prop(default = None)]
    role: Option<FeedKey>,
    /// What else the game reads what's on the map from.
    #[prop(default = vec![])]
    watch: Vec<FeedKey>,
    /// When set to an indicator ID, opens the map and frames that indicator.
    #[prop(default = RwSignal::new(None))]
    focus_indicator: RwSignal<Option<String>>,
) -> impl IntoView {
    let dialog = NodeRef::<html::Dialog>::new();
    let open = RwSignal::new(false);
    let ready = ui_kit::hydrated();
    let show = move |_| {
        #[cfg(feature = "hydrate")]
        if let Some(el) = dialog.get_untracked() {
            if el.show_modal().is_ok() {
                open.set(true);
            }
        }
    };
    Effect::new(move |_| {
        if focus_indicator.with(Option::is_some) && !open.get_untracked() {
            #[cfg(feature = "hydrate")]
            if let Some(el) = dialog.get_untracked() {
                if el.show_modal().is_ok() {
                    open.set(true);
                }
            }
        }
    });
    view! {
        <button type="button" class="hud-map" aria-haspopup="dialog" disabled=move || !ready.get()
            aria-expanded=move || open.get().to_string() on:click=show>
            <svg aria-hidden="true" width="19" height="19" viewBox="0 0 24 24" fill="none"
                stroke="currentColor" stroke-width="1.8" stroke-linejoin="round">
                <path d="m2 5 7-3 6 3 7-3v17l-7 3-6-3-7 3zM9 2v17M15 5v17" />
            </svg>
            "Map"
        </button>
        <dialog node_ref=dialog class="player-map" aria-label="Map"
            on:close=move |_| {
                open.set(false);
                focus_indicator.set(None);
            }>
            <header>
                <h2 class="font-semibold">"Map"</h2>
                <form method="dialog">
                    <button class="btn-ghost" aria-label="Close map">"Close"</button>
                </form>
            </header>
            <Show when=move || open.get()>
                <MapBody game_id=game_id role=role watch=watch.clone() focus_indicator=focus_indicator />
            </Show>
        </dialog>
    }
}

/// Lives only while the dialog is open. The opening task and any map it
/// created are dropped together, even if the style hasn't finished loading.
#[component]
fn MapBody(
    game_id: i64,
    role: Option<FeedKey>,
    watch: Vec<FeedKey>,
    focus_indicator: RwSignal<Option<String>>,
) -> impl IntoView {
    let host = NodeRef::<html::Div>::new();
    let ready = RwSignal::new(false);
    let problem = RwSignal::new(None::<String>);
    let poll = RwSignal::new(0u64);
    let sectors_open = RwSignal::new(false);
    let live = use_live_events();
    let role_gen =
        Memo::new(move |_| (role.map_or(0, |role| live.version(role)), live.version(FlowFeed::Session)));
    let feeds = Memo::new(move |_| {
        (
            role_gen.get(),
            live.version(MapFeed::Sectors(game_id)),
            live.version(FlowFeed::Play(game_id)),
            watch.iter().map(|&feed| live.version(feed)).collect::<Vec<_>>(),
        )
    });
    let shown = RwSignal::new(None::<Result<MapView, ()>>);

    let data = LocalResource::new(move || {
        let snap = feeds.get();
        poll.get();
        async move { (snap, get_player_map().await) }
    });

    // On a player session change (reassignment/kick), clear all team-scoped
    // indicators while keeping sector outlines; on a role change alone, drop
    // those only a role may see immediately while refetching.
    Effect::new(move |prev_gen: Option<(u64, u64)>| {
        let (role, session) = role_gen.get();
        if let Some((prev_role, prev_session)) = prev_gen {
            if session != prev_session {
                shown.update(|slot| {
                    if let Some(Ok(view)) = slot {
                        view.indicators.clear();
                        view.live = false;
                    }
                });
            } else if role != prev_role {
                shown.update(|slot| {
                    if let Some(Ok(view)) = slot {
                        view.indicators.retain(|ind| !ind.role_only);
                    }
                });
            }
        }
        (role, session)
    });

    // Reject responses captured before a newer feed invalidation arrived.
    Effect::new(move |_| {
        data.with(|res| {
            let Some((snap, outcome)) = res else { return };
            if *snap != feeds.get_untracked() {
                return;
            }
            shown.set(Some(outcome.clone().map_err(|_| ())));
        });
    });

    #[cfg(not(feature = "hydrate"))]
    let _ = focus_indicator;
    #[cfg(feature = "hydrate")]
    let map = StoredValue::new_local(None::<super::ffi::SectorView>);
    #[cfg(feature = "hydrate")]
    {
        use super::{
            ffi::{SectorView, ViewMode},
            Task, Tone,
        };

        let opening = StoredValue::new_local(None::<Task>);
        Effect::new(move |_| {
            let Some(el) = host.get() else { return };
            opening.set_value(Some(Task::spawn(async move {
                match SectorView::open(&el, Tone::Dark, ViewMode::Player).await {
                    Ok(view) => {
                        map.try_update_value(|slot| *slot = Some(view));
                        ready.try_set(true);
                    }
                    Err(e) => {
                        problem.try_set(Some(e));
                    }
                }
            })));
        });
        Effect::new(move |framed: Option<bool>| {
            let framed = framed.unwrap_or(false);
            let target = focus_indicator.get();
            if !ready.get() {
                return framed;
            }
            shown.with(|result| match result {
                Some(Ok(view_data)) => {
                    let mut did_frame = framed;
                    let mut consume_focus = false;
                    map.with_value(|view| {
                        if let Some(view) = view {
                            if let Some(ref target_id) = target {
                                consume_focus = true;
                                if let Some(ind) = view_data.indicators.iter().find(|i| i.id == *target_id) {
                                    view.show_live(&view_data.sectors, &view_data.indicators, false);
                                    view.frame_indicator(ind);
                                    did_frame = true;
                                    return;
                                }
                            }
                            if view.show_live(&view_data.sectors, &view_data.indicators, !framed) {
                                did_frame = true;
                            }
                        }
                    });
                    if consume_focus {
                        focus_indicator.set(None);
                    }
                    did_frame
                }
                Some(Err(())) => {
                    map.with_value(|view| {
                        if let Some(view) = view {
                            view.clear_indicators();
                        }
                    });
                    framed
                }
                None => framed,
            })
        });
        // Refresh every 4 s while live-moving/expiring/aged indicators are present,
        // or after a failed load so stale/missing indicators recover.
        let needs_poll = Memo::new(move |_| {
            shown.with(|result| match result {
                Some(Ok(v)) => v.live,
                Some(Err(())) => true,
                None => false,
            })
        });
        let handle = StoredValue::new_local(None::<IntervalHandle>);
        Effect::new(move |_| {
            handle.update_value(|slot| {
                if let Some(h) = slot.take() {
                    h.clear();
                }
            });
            if needs_poll.get() {
                if let Ok(h) = set_interval_with_handle(
                    move || {
                        let _ = poll.try_update(|n| *n += 1);
                    },
                    std::time::Duration::from_secs(4),
                ) {
                    handle.set_value(Some(h));
                }
            }
        });
        on_cleanup(move || {
            if let Some(h) = handle.try_update_value(Option::take).flatten() {
                h.clear();
            }
        });
    }
    let frame_sector = move |id: Option<i64>| {
        sectors_open.set(false);
        #[cfg(feature = "hydrate")]
        shown.with_untracked(|result| {
            let Some(Ok(view_data)) = result else { return };
            map.with_value(|view| {
                let Some(view) = view else { return };
                match id {
                    None => {
                        view.frame(&view_data.sectors);
                    }
                    Some(id) => {
                        if let Some(sector) = view_data.sectors.iter().find(|s| s.id == id) {
                            view.frame(std::slice::from_ref(sector));
                        }
                    }
                }
            });
        });
        #[cfg(not(feature = "hydrate"))]
        let _ = id;
    };
    let frame_indicator = move |id: String| {
        sectors_open.set(false);
        #[cfg(feature = "hydrate")]
        shown.with_untracked(|result| {
            let Some(Ok(view_data)) = result else { return };
            map.with_value(|view| {
                let Some(view) = view else { return };
                if let Some(ind) = view_data.indicators.iter().find(|i| i.id == id) {
                    view.frame_indicator(ind);
                }
            });
        });
        #[cfg(not(feature = "hydrate"))]
        let _ = id;
    };
    view! {
        <div class="player-map-body">
            <div class="sector-map" node_ref=host role="region" aria-label="Street map"></div>
            {move || if let Some(reason) = problem.get() {
                Some(view! { <p class="sector-map-note" role="alert">{format!("The map couldn't open: {reason}")}</p> }.into_any())
            } else if !ready.get() || shown.with(Option::is_none) {
                Some(view! { <p class="sector-map-note" role="status">"Loading map…"</p> }.into_any())
            } else if shown.with(|r| matches!(r, Some(Err(())))) {
                Some(view! { <p class="sector-map-note" role="status">"Retrying…"</p> }.into_any())
            } else { None }}
        </div>
        {move || shown.with(|result| {
            let Some(Ok(view_data)) = result else { return None };
            if view_data.sectors.is_empty() && view_data.indicators.is_empty() {
                return None;
            }
            let mut sorted: Vec<&Indicator> = view_data.indicators.iter().collect();
            sorted.sort_by_key(|ind| ind.order);
            let has_sectors = !view_data.sectors.is_empty();
            let single_sector_only = sorted.is_empty() && view_data.sectors.len() == 1;
            let multiple_sectors = view_data.sectors.len() > 1;
            let sector_items: Vec<(i64, String)> = view_data
                .sectors
                .iter()
                .map(|s| (s.id, s.name.clone()))
                .collect();
            Some(view! {
                {move || (has_sectors && !single_sector_only && sectors_open.get()).then(|| {
                    let items = sector_items.clone();
                    view! {
                        <div class="sectors-menu" role="group" aria-label="Map sectors">
                            {multiple_sectors.then(|| view! {
                                <button type="button" class="sector-chip" disabled=move || !ready.get()
                                    on:click=move |_| frame_sector(None)>"All sectors"</button>
                            })}
                            {items.into_iter().map(|(id, name)| view! {
                                <button type="button" class="sector-chip" disabled=move || !ready.get()
                                    on:click=move |_| frame_sector(Some(id))>{name}</button>
                            }).collect_view()}
                        </div>
                    }
                })}
                <nav aria-label="Jump to an indicator or sector">
                    {sorted.into_iter().map(|ind| view! {
                        <IndicatorChip indicator=ind.clone() ready=ready go=Callback::new(frame_indicator) />
                    }).collect_view()}
                    {if single_sector_only {
                        let sector = &view_data.sectors[0];
                        let id = sector.id;
                        let name = sector.name.clone();
                        Some(view! {
                            <button type="button" class="sector-chip" disabled=move || !ready.get()
                                on:click=move |_| frame_sector(Some(id))>{name}</button>
                        }.into_any())
                    } else if has_sectors {
                        Some(view! {
                            <button type="button" class="sector-chip sectors-toggle"
                                aria-expanded=move || sectors_open.get().to_string()
                                disabled=move || !ready.get()
                                on:click=move |_| sectors_open.update(|v| *v = !*v)>
                                "Sectors"
                                <span aria-hidden="true">{move || if sectors_open.get() { " ▴" } else { " ▾" }}</span>
                            </button>
                        }.into_any())
                    } else {
                        None
                    }}
                </nav>
            })
        })}
    }
}

/// A button that jumps to `indicator` on the map.
#[component]
pub(super) fn IndicatorChip(indicator: Indicator, ready: RwSignal<bool>, go: Callback<String>) -> impl IntoView {
    let Indicator { id, label, colour, note, title, stale, .. } = indicator;
    let dot = format!("background:{}", if stale { super::STALE_COLOUR } else { &colour });
    view! {
        <button type="button" class="sector-chip indicator-chip" class:ind-stale=stale
            title=title
            disabled=move || !ready.get()
            on:click=move |_| go.run(id.clone())>
            <span class="ind-dot" style=dot aria-hidden="true"></span>
            <span>{label}</span>
            {note.map(|note| view! { <span class="ind-meta">{note}</span> })}
        </button>
    }
}
