//! A private street map for the player. Only sector outlines come from the
//! game. Echo and Radar answers stay with their cards in the Log.
use leptos::{html, prelude::*};

use crate::{
    api::map::get_sectors,
    ui::events::{use_live_events, Feed},
};

/// Outside the live score row so a score update can't close the map.
#[component]
pub fn PlayerMap(game_id: i64) -> impl IntoView {
    let dialog = NodeRef::<html::Dialog>::new();
    let open = RwSignal::new(false);
    let ready = crate::ui::hydrated();
    let show = move |_| {
        #[cfg(feature = "hydrate")]
        if let Some(el) = dialog.get_untracked() {
            if el.show_modal().is_ok() {
                open.set(true);
            }
        }
    };
    view! {
        <button type="button" class="hud-map" aria-haspopup="dialog" disabled=move || !ready.get()
            aria-expanded=move || open.get().to_string() on:click=show>
            <svg aria-hidden="true" width="19" height="19" viewBox="0 0 24 24" fill="none"
                stroke="currentColor" stroke-width="1.8" stroke-linejoin="round">
                <path d="m2 5 7-3 6 3 7-3v17l-7 3-6-3-7 3zM9 2v17M15 5v17" />
            </svg>
            "Map"
        </button>
        <dialog node_ref=dialog class="player-map" aria-label="Map" on:close=move |_| open.set(false)>
            <header>
                <div>
                    <h2 class="font-semibold">"Map"</h2>
                    <p class="meta-text">"Your location stays on this phone."</p>
                </div>
                <form method="dialog">
                    <button class="btn-ghost" aria-label="Close map">"Close"</button>
                </form>
            </header>
            <Show when=move || open.get()>
                <MapBody game_id=game_id />
            </Show>
        </dialog>
    }
}

/// Lives only while the dialog is open. The opening task and any map it
/// created are dropped together, even if the style hasn't finished loading.
#[component]
fn MapBody(game_id: i64) -> impl IntoView {
    let host = NodeRef::<html::Div>::new();
    let ready = RwSignal::new(false);
    let problem = RwSignal::new(None::<String>);
    let live = use_live_events();
    let sectors = LocalResource::new(move || {
        live.version(Feed::Sectors(game_id));
        get_sectors()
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
            if !ready.get() {
                return framed;
            }
            sectors.with(|result| {
                let Some(Ok(list)) = result else {
                    return framed;
                };
                map.with_value(|view| {
                    if let Some(view) = view {
                        view.player_sectors(list, !framed);
                    }
                });
                framed || !list.is_empty()
            })
        });
    }
    let frame = move |id: Option<i64>| {
        #[cfg(feature = "hydrate")]
        sectors.with_untracked(|result| {
            let Some(Ok(list)) = result else { return };
            map.with_value(|view| {
                let Some(view) = view else { return };
                match id {
                    None => view.frame(list),
                    Some(id) => {
                        if let Some(sector) = list.iter().find(|s| s.id == id) {
                            view.frame(std::slice::from_ref(sector));
                        }
                    }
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
            } else if !ready.get() {
                Some(view! { <p class="sector-map-note" role="status">"Opening map…"</p> }.into_any())
            } else { None }}
        </div>
        {move || sectors.with(|result| match result {
            None => view! { <p class="meta-text">"Loading sectors…"</p> }.into_any(),
            Some(Err(_)) => view! { <p class="meta-text">"Couldn't load sectors. Reopen the map to retry."</p> }.into_any(),
            Some(Ok(list)) if list.is_empty() => view! { <p class="meta-text">"No sectors drawn yet."</p> }.into_any(),
            Some(Ok(list)) => view! {
                <nav aria-label="Zoom to a sector">
                    <button type="button" class="sector-chip" disabled=move || !ready.get() on:click=move |_| frame(None)>"All sectors"</button>
                    {list.iter().map(|sector| {
                        let id = sector.id;
                        view! {
                            <button type="button" class="sector-chip" disabled=move || !ready.get()
                                on:click=move |_| frame(Some(id))>{sector.name.clone()}</button>
                        }
                    }).collect_view()}
                </nav>
            }.into_any(),
        })}
    }
}
