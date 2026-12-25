//! Full-screen map location picker for card play inputs of type `location`.
//! Shows the game's drawn sectors and enforces tapping inside a sector when
//! sectors are configured, before sending the chosen coordinates on play.
use card_studio::gps::{self, Position};
use leptos::{html, prelude::*};

use crate::{
    api::map::get_sectors,
    models::Sector,
    ui::events::{use_live_events, Feed},
};

fn top_sector(sectors: &[Sector], pos: Position) -> Option<&Sector> {
    sectors
        .iter()
        .rev()
        .find(|s| gps::outline_contains(&s.outline, pos))
}

#[component]
pub fn LocationPicker(
    game_id: i64,
    #[prop(into)] label: String,
    value: Memo<String>,
    on_pick: Callback<String>,
) -> impl IntoView {
    let dialog = NodeRef::<html::Dialog>::new();
    let open = RwSignal::new(false);
    let chosen_sector = RwSignal::new(None::<String>);
    let picked = move || value.with(|v| Position::parse_lat_lon(v));
    let show = move |_| {
        #[cfg(feature = "hydrate")]
        if let Some(el) = dialog.get_untracked() {
            if el.show_modal().is_ok() {
                open.set(true);
            }
        }
    };
    let confirm = Callback::new(move |(pos, sector): (Position, Option<String>)| {
        chosen_sector.set(sector);
        on_pick.run(pos.format_lat_lon());
        #[cfg(feature = "hydrate")]
        if let Some(el) = dialog.get_untracked() {
            el.close();
        }
        open.set(false);
    });

    let heading = label.clone();
    view! {
        <button type="button" class="play-location-btn" class:picked=move || picked().is_some()
            aria-haspopup="dialog" aria-expanded=move || open.get().to_string()
            on:click=show>
            <svg aria-hidden="true" width="18" height="18" viewBox="0 0 24 24" fill="none"
                stroke="currentColor" stroke-width="2" stroke-linejoin="round">
                <path d="M12 21s-6-5.3-6-10a6 6 0 1 1 12 0c0 4.7-6 10-6 10Z" />
                <circle cx="12" cy="11" r="2.2" />
            </svg>
            <span class="min-w-0 flex-1 truncate">
                {move || match (picked(), chosen_sector.get()) {
                    (Some(_), Some(sector)) => format!("Spot in {sector}"),
                    (Some(pos), None) => format!("{:.4}, {:.4}", pos.lat, pos.lon),
                    (None, _) => "Pick spot on map".to_string(),
                }}
            </span>
            <small>{move || if picked().is_some() { "Change" } else { "Map ›" }}</small>
        </button>
        <dialog node_ref=dialog class="player-map location-picker" aria-label=label
            on:close=move |_| open.set(false)>
            <header>
                <div>
                    <h2 class="font-semibold">{heading}</h2>
                    <p class="meta-text">"Tap inside a sector to drop the pin."</p>
                </div>
                <form method="dialog">
                    <button class="btn-ghost" aria-label="Cancel picking location">"Cancel"</button>
                </form>
            </header>
            <Show when=move || open.get()>
                <PickerBody game_id=game_id initial=untrack(picked) on_confirm=confirm />
            </Show>
        </dialog>
    }
}

#[component]
fn PickerBody(
    game_id: i64,
    initial: Option<Position>,
    on_confirm: Callback<(Position, Option<String>)>,
) -> impl IntoView {
    let host = NodeRef::<html::Div>::new();
    let ready = RwSignal::new(false);
    let problem = RwSignal::new(None::<String>);
    let draft = RwSignal::new(initial);
    let live = use_live_events();
    let sector_gen = Memo::new(move |_| live.version(Feed::Sectors(game_id)));
    let sectors = LocalResource::new(move || {
        let gen = sector_gen.get();
        async move { (gen, get_sectors().await) }
    });
    let sectors_fresh = Memo::new(move |_| {
        sectors.with(|res| matches!(res, Some((gen, Ok(_))) if *gen == sector_gen.get()))
    });

    let sector_state = Memo::new(move |_| {
        let pos = draft.get()?;
        sectors.with(|res| match res {
            Some((_, Ok(list))) => match top_sector(list, pos) {
                Some(sec) => Some((pos, true, Some(sec.name.clone()))),
                None => Some((pos, false, None)),
            },
            _ => Some((pos, false, None)),
        })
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
                match SectorView::open(&el, Tone::Dark, ViewMode::Picker).await {
                    Ok(mut view) => {
                        view.on_click(move |pos| {
                            draft.try_set(Some(pos));
                        });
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
            sectors.with(|result| match result {
                Some((gen, Ok(list))) if *gen == sector_gen.get_untracked() => {
                    let mut did_frame = framed;
                    map.with_value(|view| {
                        if let Some(view) = view {
                            if view.set_sectors(list, !framed) {
                                did_frame = true;
                            }
                        }
                    });
                    did_frame
                }
                _ => framed,
            })
        });
        Effect::new(move |_| {
            if !ready.get() {
                return;
            }
            let state = sector_state.get();
            map.with_value(|view| {
                let Some(view) = view else { return };
                match state {
                    Some((pos, inside, sector)) => {
                        let label = match (&sector, inside) {
                            (Some(name), true) => format!("Target · {name}"),
                            (None, true) => "Target spot".to_string(),
                            (_, false) => "Outside sectors".to_string(),
                        };
                        view.show_pick(Some(pos), inside, &label);
                    }
                    None => view.show_pick(None, true, ""),
                }
            });
        });
    }

    let frame_sector = move |id: Option<i64>| {
        #[cfg(feature = "hydrate")]
        sectors.with_untracked(|result| {
            let Some((_, Ok(list))) = result else { return };
            map.with_value(|view| {
                let Some(view) = view else { return };
                match id {
                    None => {
                        view.frame(list);
                    }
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
            <div class="sector-map" node_ref=host role="region" aria-label="Pick a location on the map"></div>
            {move || if let Some(reason) = problem.get() {
                Some(view! { <p class="sector-map-note" role="alert">{format!("The map couldn't open: {reason}")}</p> }.into_any())
            } else if !ready.get() {
                Some(view! { <p class="sector-map-note" role="status">"Opening map…"</p> }.into_any())
            } else { None }}
        </div>
        {move || sectors.with(|res| match res {
            Some((_, Ok(list))) if !list.is_empty() => Some(view! {
                <nav aria-label="Jump to a sector">
                    <button type="button" class="sector-chip primary-chip" disabled=move || !ready.get()
                        on:click=move |_| frame_sector(None)>"All sectors"</button>
                    {list.iter().map(|sector| {
                        let id = sector.id;
                        view! {
                            <button type="button" class="sector-chip" disabled=move || !ready.get()
                                on:click=move |_| frame_sector(Some(id))>{sector.name.clone()}</button>
                        }
                    }).collect_view()}
                </nav>
            }),
            _ => None,
        })}
        <div class="picker-footer">
            <p class="picker-status" role="status"
                class:picker-invalid=move || {
                    sectors_fresh.get()
                        && (sectors.with(|r| matches!(r, Some((_, Ok(list))) if list.is_empty()))
                            || sector_state.get().is_some_and(|(_, ok, _)| !ok))
                }>
                {move || match (sectors.get(), sectors_fresh.get(), sector_state.get()) {
                    (None, _, _) => "Loading sectors…".to_string(),
                    (Some((gen, Err(_))), _, _) if gen == sector_gen.get() => {
                        "Couldn't load sectors. Reopen to retry.".to_string()
                    }
                    (Some(_), false, _) => "Updating sectors…".to_string(),
                    (Some((_, Ok(list))), true, _) if list.is_empty() => {
                        "No sectors drawn yet — ask the Gamemaster to draw one.".to_string()
                    }
                    (Some((_, Ok(_))), true, None) => "Tap the map to drop a pin.".to_string(),
                    (Some((_, Ok(_))), true, Some((_, true, Some(name)))) => format!("Inside {name}."),
                    (Some((_, Ok(_))), true, Some((_, _, _))) => "Outside the sectors — tap inside a sector.".to_string(),
                    (Some((_, Err(_))), true, _) => "Couldn't load sectors. Reopen to retry.".to_string(),
                }}
            </p>
            <button type="button" class="btn-primary w-auto picker-confirm"
                disabled=move || !sectors_fresh.get() || !sector_state.get().is_some_and(|(_, ok, _)| ok)
                on:click=move |_| {
                    if sectors_fresh.get_untracked() {
                        if let Some((pos, true, name)) = sector_state.get_untracked() {
                            on_confirm.run((pos, name));
                        }
                    }
                }>
                "Confirm spot"
            </button>
        </div>
    }
}
