//! The Gamemaster's live tactical map on the Map tab: sectors, The Box's live
//! position, active *Decoy* / *Projection* spoofs, and every team's Radar and
//! card intel indicators. Only mounts MapLibre while the Map tab is open.
use leptos::{html, prelude::*};

use crate::{
    api::map::admin_get_live_map,
    ui::{
        events::{use_live_events, Feed},
        map::player::{indicator_dot_class, indicator_meta, indicator_stale},
    },
};

#[component]
pub fn GmLiveMap(
    game_id: i64,
    #[prop(into)]
    open: Signal<bool>,
) -> impl IntoView {
    view! {
        <section class="card space-y-3" aria-labelledby="gm-live-map-heading">
            <div class="space-y-1">
                <h2 id="gm-live-map-heading" class="section-title">"Live map"</h2>
                <p class="text-sm text-slate-400">
                    "Everything in play right now: The Box, active spoofs, sectors, Radar pins and team intel."
                </p>
            </div>
            <Show when=move || open.get()>
                <GmLiveMapBody game_id=game_id />
            </Show>
        </section>
    }
}

#[component]
fn GmLiveMapBody(game_id: i64) -> impl IntoView {
    let host = NodeRef::<html::Div>::new();
    let ready = RwSignal::new(false);
    let problem = RwSignal::new(None::<String>);
    let poll = RwSignal::new(0u64);
    let live = use_live_events();
    let data = LocalResource::new(move || {
        live.version(Feed::Sectors(game_id));
        live.version(Feed::Play(game_id));
        live.version(Feed::Packs(game_id));
        live.version(Feed::GameIntel(game_id));
        live.version(Feed::Boxes);
        live.version(Feed::ReviewQueue(game_id));
        poll.get();
        admin_get_live_map(game_id)
    });

    #[cfg(feature = "hydrate")]
    let map = StoredValue::new_local(None::<super::ffi::SectorView>);
    #[cfg(feature = "hydrate")]
    {
        use super::{
            ffi::{SectorView, ViewMode},
            Task,
        };
        use card_studio::card_drawing::Tone;

        let opening = StoredValue::new_local(None::<Task>);
        Effect::new(move |_| {
            let Some(el) = host.get() else { return };
            opening.set_value(Some(Task::spawn(async move {
                match SectorView::open(&el, Tone::Dark, ViewMode::Admin).await {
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
            if !ready.get() {
                return framed;
            }
            data.with(|result| match result {
                Some(Ok(view_data)) => {
                    let mut did_frame = framed;
                    map.with_value(|view| {
                        if let Some(view) = view {
                            if view.show_live(&view_data.sectors, &view_data.indicators, view_data.server_now, !framed) {
                                did_frame = true;
                            }
                        }
                    });
                    did_frame
                }
                Some(Err(_)) => {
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
        let needs_poll = Memo::new(move |_| {
            data.with(|result| match result {
                Some(Ok(v)) => {
                    v.live_tracking
                        || v.indicators
                            .iter()
                            .any(|i| i.expires_at.is_some() || i.at_unix.is_some())
                }
                Some(Err(_)) => true,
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
                    std::time::Duration::from_secs(3),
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
        #[cfg(feature = "hydrate")]
        data.with_untracked(|result| {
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
        #[cfg(feature = "hydrate")]
        data.with_untracked(|result| {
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
        <div class="sector-map-frame gm-live-map">
            <div class="sector-map" node_ref=host role="region" aria-label="Gamemaster live map"></div>
            {move || if let Some(reason) = problem.get() {
                Some(view! { <p class="sector-map-note" role="alert">{format!("The map couldn't open: {reason}")}</p> }.into_any())
            } else if !ready.get() {
                Some(view! { <p class="sector-map-note" role="status">"Opening map…"</p> }.into_any())
            } else { None }}
        </div>
        {move || data.with(|result| match result {
            None => view! { <p class="meta-text">"Loading map…"</p> }.into_any(),
            Some(Err(_)) => view! { <p class="meta-text">"Couldn't load the live map."</p> }.into_any(),
            Some(Ok(view_data)) => {
                let now = view_data.server_now;
                let has_sectors = !view_data.sectors.is_empty();
                let has_indicators = !view_data.indicators.is_empty();
                view! {
                    <div class="space-y-2">
                        {if has_indicators {
                            view! {
                                <div class="sector-list" aria-label="Active map indicators">
                                    {view_data.indicators.iter().map(|ind| {
                                        let id = ind.id.clone();
                                        let dot = indicator_dot_class(ind.kind);
                                        let meta = indicator_meta(ind, now);
                                        let stale = indicator_stale(ind, now);
                                        view! {
                                            <button type="button" class="sector-chip indicator-chip" class:ind-stale=stale
                                                disabled=move || !ready.get()
                                                on:click=move |_| frame_indicator(id.clone())>
                                                <span class=dot aria-hidden="true"></span>
                                                <span>{ind.label.clone()}</span>
                                                {meta.map(|m| view! { <span class="ind-meta">{m}</span> })}
                                            </button>
                                        }
                                    }).collect_view()}
                                </div>
                            }.into_any()
                        } else {
                            view! { <p class="meta-text">"No live Box fix or card indicators yet."</p> }.into_any()
                        }}
                        {has_sectors.then(|| view! {
                            <div class="sector-list" aria-label="Zoom to a sector">
                                <button type="button" class="sector-chip primary-chip" disabled=move || !ready.get()
                                    on:click=move |_| frame_sector(None)>"All sectors"</button>
                                {view_data.sectors.iter().map(|sector| {
                                    let id = sector.id;
                                    view! {
                                        <button type="button" class="sector-chip" disabled=move || !ready.get()
                                            on:click=move |_| frame_sector(Some(id))>{sector.name.clone()}</button>
                                    }
                                }).collect_view()}
                            </div>
                        })}
                    </div>
                }.into_any()
            }
        })}
    }
}
