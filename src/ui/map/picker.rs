//! Full-screen map location picker for card play inputs of type `location`.
//! Shows the game's drawn sectors and enforces picking inside a sector before
//! sending the chosen coordinates on play.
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
    /// When choosing this spot completes the whole play, holds the final
    /// button label (e.g. `"Play on Blue"`). Picking then commits directly.
    #[prop(default = None)]
    commit_label: Option<Signal<Option<String>>>,
    /// Called with the chosen `"lat,lon"` when committing directly from the picker.
    #[prop(default = None)]
    on_commit: Option<Callback<String>>,
    /// Disables direct commit while the game is paused or a request is out.
    #[prop(default = None)]
    busy: Option<Signal<bool>>,
) -> impl IntoView {
    let dialog = NodeRef::<html::Dialog>::new();
    let open = RwSignal::new(false);
    let chosen_sector = RwSignal::new(None::<String>);
    let picked = move || value.with(|v| Position::parse_lat_lon(v));

    // Load sectors up front so an empty or failed fetch shows its actionable
    // state before opening a picker the player cannot confirm.
    let live = use_live_events();
    let retry = RwSignal::new(0u64);
    let fetch_key = Memo::new(move |_| (live.version(Feed::Sectors(game_id)), retry.get()));
    let sectors = LocalResource::new(move || {
        let key = fetch_key.get();
        async move { (key, get_sectors().await) }
    });
    let sectors_fresh = Memo::new(move |_| {
        sectors.with(|res| matches!(res, Some((key, Ok(_))) if *key == fetch_key.get()))
    });
    let load_failed = Memo::new(move |_| {
        sectors.with(|res| matches!(res, Some((key, Err(_))) if *key == fetch_key.get()))
    });
    let no_sectors = Memo::new(move |_| {
        sectors.with(|res| {
            matches!(res, Some((key, Ok(list))) if *key == fetch_key.get() && list.is_empty())
        })
    });
    let can_open = Memo::new(move |_| {
        sectors.with(|res| {
            matches!(res, Some((key, Ok(list))) if *key == fetch_key.get() && !list.is_empty())
        })
    });

    let show = move |_| {
        if load_failed.get_untracked() {
            retry.update(|n| *n += 1);
            return;
        }
        if !can_open.get_untracked() {
            return;
        }
        #[cfg(feature = "hydrate")]
        if let Some(el) = dialog.get_untracked() {
            if el.show_modal().is_ok() {
                open.set(true);
            }
        }
    };
    let confirm = Callback::new(move |(pos, sector): (Position, Option<String>)| {
        chosen_sector.set(sector);
        let formatted = pos.format_lat_lon();
        let can_commit = commit_label.is_some_and(|s| s.get_untracked().is_some())
            && !busy.is_some_and(|b| b.get_untracked());
        #[cfg(feature = "hydrate")]
        if let Some(el) = dialog.get_untracked() {
            el.close();
        }
        open.set(false);
        if can_commit {
            if let Some(commit) = on_commit {
                commit.run(formatted);
                return;
            }
        }
        on_pick.run(formatted);
    });

    let prompt_text = {
        let trimmed = label.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("target location") {
            "Choose location".to_string()
        } else {
            trimmed.to_string()
        }
    };
    let heading = if label.trim().is_empty() {
        "Choose location".to_string()
    } else {
        label.clone()
    };
    let aria = heading.clone();
    view! {
        <button type="button" class="play-location-btn" class:picked=move || picked().is_some()
            aria-haspopup="dialog" aria-expanded=move || open.get().to_string()
            aria-label=aria.clone()
            disabled=move || !can_open.get() && !load_failed.get()
            on:click=show>
            <svg aria-hidden="true" width="18" height="18" viewBox="0 0 24 24" fill="none"
                stroke="currentColor" stroke-width="2" stroke-linejoin="round">
                <path d="M12 21s-6-5.3-6-10a6 6 0 1 1 12 0c0 4.7-6 10-6 10Z" />
                <circle cx="12" cy="11" r="2.2" />
            </svg>
            <span class="min-w-0 flex-1 truncate">
                {move || {
                    if load_failed.get() {
                        return "Couldn't load sectors".to_string();
                    }
                    if no_sectors.get() {
                        return "No sectors drawn yet".to_string();
                    }
                    if !sectors_fresh.get() {
                        return "Loading sectors…".to_string();
                    }
                    match (picked(), chosen_sector.get()) {
                        (Some(_), Some(sector)) => sector,
                        (Some(pos), None) => format!("{:.4}, {:.4}", pos.lat, pos.lon),
                        (None, _) => prompt_text.clone(),
                    }
                }}
            </span>
            {move || {
                if load_failed.get() {
                    Some(view! { <small>"Retry"</small> }.into_any())
                } else if !can_open.get() {
                    None
                } else if picked().is_some() {
                    Some(view! { <small>"Change"</small> }.into_any())
                } else {
                    Some(view! { <span aria-hidden="true" class="text-cyan-300 text-lg leading-none">"›"</span> }.into_any())
                }
            }}
        </button>
        <Show when=move || no_sectors.get()>
            <p class="play-location-empty" role="status">"Ask the Gamemaster to draw a map sector first."</p>
        </Show>
        <dialog node_ref=dialog class="player-map location-picker" aria-label=aria
            on:close=move |_| open.set(false)>
            <header>
                <h2 class="font-semibold truncate">{heading}</h2>
                <form method="dialog">
                    <button class="btn-ghost" aria-label="Back">"Back"</button>
                </form>
            </header>
            <Show when=move || open.get()>
                <PickerBody
                    sectors=sectors
                    fetch_key=fetch_key
                    retry=retry
                    initial=untrack(picked)
                    commit_label=commit_label
                    busy=busy
                    on_confirm=confirm
                />
            </Show>
        </dialog>
    }
}

type SectorFetch = ((u64, u64), Result<Vec<Sector>, ServerFnError>);

#[component]
fn PickerBody(
    sectors: LocalResource<SectorFetch>,
    fetch_key: Memo<(u64, u64)>,
    retry: RwSignal<u64>,
    initial: Option<Position>,
    commit_label: Option<Signal<Option<String>>>,
    busy: Option<Signal<bool>>,
    on_confirm: Callback<(Position, Option<String>)>,
) -> impl IntoView {
    let host = NodeRef::<html::Div>::new();
    let ready = RwSignal::new(false);
    let problem = RwSignal::new(None::<String>);
    let draft = RwSignal::new(initial);
    let sectors_fresh = Memo::new(move |_| {
        sectors.with(|res| matches!(res, Some((key, Ok(_))) if *key == fetch_key.get()))
    });
    let load_failed = Memo::new(move |_| {
        sectors.with(|res| matches!(res, Some((key, Err(_))) if *key == fetch_key.get()))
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
                Some((key, Ok(list))) if *key == fetch_key.get_untracked() => {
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
                    Some((pos, inside, _)) => view.show_pick(Some(pos), inside, ""),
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

    let pin_centre = move |_| {
        #[cfg(feature = "hydrate")]
        map.with_value(|view| {
            if let Some(pos) = view.as_ref().and_then(|v| v.center()) {
                draft.set(Some(pos));
            }
        });
    };

    let action_label = move || {
        commit_label
            .and_then(|s| s.get())
            .unwrap_or_else(|| "Use spot".to_string())
    };
    let action_disabled = move || {
        !sectors_fresh.get()
            || !sector_state.get().is_some_and(|(_, ok, _)| ok)
            || (commit_label.is_some_and(|s| s.get().is_some())
                && busy.is_some_and(|b| b.get()))
    };

    view! {
        <div class="player-map-body">
            <div class="sector-map" node_ref=host role="region" aria-label="Pick a location on the map"></div>
            {move || if let Some(reason) = problem.get() {
                Some(view! { <p class="sector-map-note" role="alert">{format!("The map couldn't open: {reason}")}</p> }.into_any())
            } else if !ready.get() {
                Some(view! { <p class="sector-map-note" role="status">"Loading map…"</p> }.into_any())
            } else { None }}
        </div>
        {move || sectors.with(|res| match res {
            Some((_, Ok(list))) if !list.is_empty() => {
                let multiple = list.len() > 1;
                Some(view! {
                    <nav aria-label="Jump to a sector">
                        <button type="button" class="sector-chip" disabled=move || !ready.get()
                            on:click=pin_centre>"Pin centre"</button>
                        {multiple.then(|| view! {
                            <button type="button" class="sector-chip" disabled=move || !ready.get()
                                on:click=move |_| frame_sector(None)>"All sectors"</button>
                        })}
                        {list.iter().map(|sector| {
                            let id = sector.id;
                            view! {
                                <button type="button" class="sector-chip" disabled=move || !ready.get()
                                    on:click=move |_| frame_sector(Some(id))>{sector.name.clone()}</button>
                            }
                        }).collect_view()}
                    </nav>
                })
            }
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
                    (Some((key, Err(_))), _, _) if key == fetch_key.get() => {
                        "Couldn't load sectors.".to_string()
                    }
                    (Some(_), false, _) => "Updating sectors…".to_string(),
                    (Some((_, Ok(list))), true, _) if list.is_empty() => {
                        "No sectors drawn yet — ask the Gamemaster to draw one.".to_string()
                    }
                    (Some((_, Ok(_))), true, None) => "Choose a spot inside a sector.".to_string(),
                    (Some((_, Ok(_))), true, Some((_, true, Some(name)))) => format!("Inside {name}."),
                    (Some((_, Ok(_))), true, Some((_, _, _))) => "Outside the sectors.".to_string(),
                    (Some((_, Err(_))), true, _) => "Couldn't load sectors.".to_string(),
                }}
            </p>
            {move || if load_failed.get() {
                view! {
                    <button type="button" class="btn-secondary w-auto picker-confirm"
                        on:click=move |_| retry.update(|n| *n += 1)>
                        "Retry"
                    </button>
                }.into_any()
            } else {
                view! {
                    <button type="button" class="btn-primary w-auto picker-confirm"
                        disabled=action_disabled
                        on:click=move |_| {
                            if sectors_fresh.get_untracked() {
                                if let Some((pos, true, name)) = sector_state.get_untracked() {
                                    on_confirm.run((pos, name));
                                }
                            }
                        }>
                        {action_label}
                    </button>
                }.into_any()
            }}
        </div>
    }
}
