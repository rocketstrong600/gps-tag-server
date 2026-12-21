//! The game's map, for *Echo*'s sectors. The Gamemaster draws and names them
//! on the Setup tab ([`SectorEditor`]); a team sees them behind Echo's answer,
//! or where a team sent its proof from (*Radar*), in its Intel
//! ([`SectorMap`]). MapLibre GL draws the map and Terra Draw the outlines,
//! both loaded from `public/vendor` only when a map opens.
use card_studio::gps::{LonLat, Position};
use leptos::prelude::*;

use crate::{
    api::map::{admin_delete_sector, admin_get_sectors, admin_save_sector},
    models::{Sector, MAX_SECTOR_NAME},
    ui::error_text,
};

#[cfg(feature = "hydrate")]
mod ffi;

/// A map of the game's sectors, with *Echo*'s answer picked out.
#[component]
pub fn SectorMap(
    /// The game's sectors now.
    #[prop(into)]
    sectors: Signal<Vec<Sector>>,
    /// The sectors Echo named, as they were drawn then.
    #[prop(optional, into)]
    answer: Signal<Vec<Sector>>,
    /// Places to mark, which the map frames.
    #[prop(optional, into)]
    spots: Signal<Vec<Position>>,
) -> impl IntoView {
    let host = NodeRef::<leptos::html::Div>::new();
    let problem = RwSignal::new(None::<String>);
    #[cfg(feature = "hydrate")]
    {
        // Dropping the map, when this unmounts, frees its WebGL context.
        let map = StoredValue::new_local(None::<ffi::SectorView>);
        Effect::new(move |_| {
            let Some(el) = host.get() else { return };
            leptos::task::spawn_local(async move {
                match ffi::SectorView::open(&el).await {
                    Ok(view) => {
                        view.show(&sectors.get_untracked(), &answer.get_untracked(), &spots.get_untracked());
                        map.try_update_value(|slot| *slot = Some(view));
                    }
                    Err(e) => {
                        problem.try_set(Some(e));
                    }
                }
            });
        });
        Effect::new(move |_| {
            let (sectors, answer, spots) = (sectors.get(), answer.get(), spots.get());
            map.with_value(|view| {
                if let Some(view) = view {
                    view.show(&sectors, &answer, &spots);
                }
            });
        });
    }
    #[cfg(not(feature = "hydrate"))]
    let _ = (sectors, answer, spots);
    let label = move || match spots.with(Vec::is_empty) {
        true => "Map of the sectors",
        false => "Map of where they were",
    };
    view! {
        <div class="sector-map-frame">
            <div class="sector-map compact" node_ref=host role="region" aria-label=label></div>
            {move || problem.get().map(|p| view! { <p class="sector-map-note">{format!("The map couldn't open: {p}")}</p> })}
        </div>
    }
}

/// The Gamemaster's Echo sectors, on the Setup tab: a map to draw, reshape,
/// name and delete them on, and their names as a list.
#[component]
pub fn SectorEditor(
    game_id: i64,
    /// The Setup tab is showing. The map only exists while it is.
    #[prop(into)]
    open: Signal<bool>,
    /// The game is over, so the sectors are fixed.
    #[prop(into)]
    locked: Signal<bool>,
) -> impl IntoView {
    let loaded = LocalResource::new(move || admin_get_sectors(game_id));
    let sectors = RwSignal::new(Vec::<Sector>::new());
    let ready = RwSignal::new(false);
    #[cfg_attr(not(feature = "hydrate"), allow(unused_variables))]
    let box_at = RwSignal::new(None::<LonLat>);
    let load_error = RwSignal::new(None::<String>);
    Effect::new(move |_| match loaded.get() {
        Some(Ok(data)) => {
            sectors.set(data.sectors);
            box_at.set(data.box_at);
            ready.set(true);
        }
        Some(Err(e)) => load_error.set(Some(error_text(&e))),
        None => {}
    });

    // Dropping the map, when the tab is left or the page unmounts, frees its
    // WebGL context.
    #[cfg(feature = "hydrate")]
    let editor = StoredValue::new_local(None::<ffi::SectorDraw>);
    #[cfg(feature = "hydrate")]
    let apply = Callback::new(move |saved: Saved| {
        editor.try_with_value(|e| {
            let Some(e) = e else { return };
            match saved {
                Saved::Kept(sector, drawn) => {
                    if let Some(feature) = drawn {
                        e.remove_feature(&feature);
                        e.add(&sector);
                    }
                    e.label(&sectors.get_untracked());
                }
                Saved::Refused(id) => {
                    if let Some(sector) = sectors.with_untracked(|l| l.iter().find(|s| s.id == id).cloned()) {
                        e.reset(&sector);
                    }
                }
            }
        });
    });
    #[cfg(not(feature = "hydrate"))]
    let apply = Callback::new(|_: Saved| {});
    let tools = Tools::new(game_id, sectors, apply);
    let host = NodeRef::<leptos::html::Div>::new();
    let map_ready = RwSignal::new(false);
    let problem = RwSignal::new(None::<String>);

    #[cfg(feature = "hydrate")]
    {
        // Each opening gets a number, so a map that finishes loading after the
        // tab was left (or left and opened again) is thrown away.
        let opening = StoredValue::new(0u32);
        // A memo, so the map only opens or closes when this really changes.
        let wanted = Memo::new(move |_| open.get() && ready.get() && !locked.get());
        Effect::new(move |_| {
            let wanted = wanted.get();
            let Some(el) = host.get() else { return };
            if !wanted {
                opening.update_value(|n| *n += 1);
                editor.set_value(None);
                map_ready.set(false);
                tools.reset();
                return;
            }
            if editor.with_value(Option::is_some) {
                return;
            }
            opening.update_value(|n| *n += 1);
            let this = opening.get_value();
            let list = sectors.get_untracked();
            let at = box_at.get_untracked();
            let on_event = move |event| tools.on_event(event, editor);
            leptos::task::spawn_local(async move {
                let result = ffi::SectorDraw::open(&el, &list, at, on_event).await;
                if opening.try_get_value() != Some(this) {
                    return;
                }
                match result {
                    Ok(draw) => {
                        editor.try_update_value(|slot| *slot = Some(draw));
                        map_ready.try_set(true);
                    }
                    Err(e) => {
                        problem.try_set(Some(e));
                    }
                }
            });
        });
    }

    let start_drawing = move |_| {
        tools.error.set(None);
        #[cfg(feature = "hydrate")]
        editor.with_value(|e| {
            if let Some(e) = e {
                if let Some(id) = tools.selected.get_untracked() {
                    e.deselect(id);
                }
                e.drawing(true);
            }
        });
        tools.drawing.set(true);
    };
    let stop_drawing = move |_| {
        #[cfg(feature = "hydrate")]
        editor.with_value(|e| {
            if let Some(e) = e {
                e.drawing(false);
            }
        });
        tools.drawing.set(false);
    };
    let discard = move |_| {
        #[cfg(feature = "hydrate")]
        if let Some((feature, _)) = tools.fresh.get_untracked() {
            editor.with_value(|e| {
                if let Some(e) = e {
                    e.remove_feature(&feature);
                }
            });
        }
        tools.fresh.set(None);
        tools.error.set(None);
    };
    let save_new = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let Some((feature, outline)) = tools.fresh.get_untracked() else { return };
        tools.save(None, tools.name.get_untracked(), outline, Some(feature));
    };
    let rename = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let Some(id) = tools.selected.get_untracked() else { return };
        let Some(sector) = sectors.with_untracked(|l| l.iter().find(|s| s.id == id).cloned()) else { return };
        tools.save(Some(id), tools.name.get_untracked(), sector.outline, None);
    };
    let delete = move |_| {
        let Some(id) = tools.selected.get_untracked() else { return };
        tools.busy.set(true);
        leptos::task::spawn_local(async move {
            let result = admin_delete_sector(game_id, id).await;
            tools.busy.try_set(false);
            match result {
                Ok(()) => {
                    sectors.try_update(|l| l.retain(|s| s.id != id));
                    tools.selected.try_set(None);
                    tools.confirming.try_set(false);
                    #[cfg(feature = "hydrate")]
                    editor.try_with_value(|e| {
                        if let Some(e) = e {
                            e.remove(id);
                            e.label(&sectors.get_untracked());
                        }
                    });
                }
                Err(e) => {
                    tools.error.try_set(Some(error_text(&e)));
                }
            }
        });
    };
    let done = move |_| {
        #[cfg(feature = "hydrate")]
        if let Some(id) = tools.selected.get_untracked() {
            editor.with_value(|e| {
                if let Some(e) = e {
                    e.deselect(id);
                }
            });
        }
        tools.selected.set(None);
    };
    let choose = move |id: i64| {
        tools.error.set(None);
        #[cfg(feature = "hydrate")]
        editor.with_value(|e| {
            if let Some(e) = e {
                e.drawing(false);
                e.select(id);
            }
        });
        tools.drawing.set(false);
        tools.select(id);
    };

    let selected_name = move || {
        tools
            .selected
            .get()
            .and_then(|id| sectors.with(|l| l.iter().find(|s| s.id == id).map(|s| s.name.clone())))
    };
    let name_input = move || {
        view! {
            <input
                type="text"
                class="input"
                maxlength=MAX_SECTOR_NAME
                placeholder="e.g. Esplanade"
                required
                prop:value=tools.name
                on:input=move |ev| tools.name.set(event_target_value(&ev))
            />
        }
    };
    let controls = move || {
        if locked.get() {
            return view! { <p class="meta-text">"The game is over, so its sectors can't change."</p> }.into_any();
        }
        if !map_ready.get() {
            return ().into_any();
        }
        if tools.fresh.with(Option::is_some) {
            return view! {
                <form class="sector-form" on:submit=save_new>
                    <label class="field-label">"Name the new sector" {name_input()}</label>
                    <div class="form-actions">
                        <button type="button" class="btn-ghost" on:click=discard>"Discard"</button>
                        <button type="submit" class="btn-primary w-auto" disabled=tools.busy>"Save sector"</button>
                    </div>
                </form>
            }
            .into_any();
        }
        if let Some(current) = selected_name() {
            let confirm = move || {
                if tools.confirming.get() {
                    view! {
                        <button type="button" class="btn-ghost" on:click=move |_| tools.confirming.set(false)>"Keep it"</button>
                        <button type="button" class="btn-danger-sm" disabled=tools.busy on:click=delete>"Delete"</button>
                    }
                    .into_any()
                } else {
                    view! {
                        <button type="button" class="btn-danger-ghost" on:click=move |_| tools.confirming.set(true)>"Delete…"</button>
                    }
                    .into_any()
                }
            };
            return view! {
                <form class="sector-form" on:submit=rename>
                    <label class="field-label">"Sector name" {name_input()}</label>
                    <p class="field-hint">"Drag a corner to move it, or the dot between two corners to add one."</p>
                    <div class="form-actions">
                        {confirm}
                        <button type="button" class="btn-ghost" on:click=done>"Done"</button>
                        <button
                            type="submit"
                            class="btn-primary w-auto"
                            disabled=move || tools.busy.get() || tools.name.with(|n| n.trim() == current)
                        >
                            "Rename"
                        </button>
                    </div>
                </form>
            }
            .into_any();
        }
        if tools.drawing.get() {
            return view! {
                <div class="sector-tools">
                    <p class="text-sm text-slate-300">"Tap the map to add corners. Tap the first corner again to finish."</p>
                    <button type="button" class="btn-ghost" on:click=stop_drawing>"Cancel"</button>
                </div>
            }
            .into_any();
        }
        view! {
            <div class="sector-tools">
                <button type="button" class="btn-secondary" on:click=start_drawing>"Draw a sector"</button>
                <p class="text-sm text-slate-400">"Tap a sector to rename, reshape or delete it."</p>
            </div>
        }
        .into_any()
    };

    view! {
        <section class="card space-y-3" aria-labelledby="echo-sectors">
            <div class="space-y-1">
                <h2 id="echo-sectors" class="section-title">"Echo sectors"</h2>
                <p class="text-sm text-slate-400">
                    "Echo tells Hunters which of these holds The Box, or that it's outside them all. "
                    "Their map shows the sectors, never The Box. Echo needs at least two."
                </p>
            </div>
            {move || load_error.get().map(|e| view! { <p class="alert-error">{e}</p> })}
            <Show
                when=move || !locked.get()
                fallback=move || view! { <Show when=move || open.get()><SectorMap sectors=sectors /></Show> }
            >
                <div class="sector-map-frame">
                    <div class="sector-map" node_ref=host role="region" aria-label="Sector map"></div>
                    <Show when=move || !map_ready.get() && problem.with(Option::is_none)>
                        <p class="sector-map-note">"Loading the map…"</p>
                    </Show>
                    {move || problem.get().map(|p| view! { <p class="sector-map-note">{format!("The map couldn't open: {p}")}</p> })}
                </div>
            </Show>
            {controls}
            {move || tools.error.get().map(|e| view! { <p class="alert-error">{e}</p> })}
            <ul class="sector-list" aria-label="Sectors">
                {move || sectors.get().into_iter().map(|s| {
                    let id = s.id;
                    view! {
                        <li>
                            <button
                                type="button"
                                class="sector-chip"
                                class:selected=move || tools.selected.get() == Some(id)
                                aria-pressed=move || (tools.selected.get() == Some(id)).to_string()
                                disabled=move || !map_ready.get()
                                on:click=move |_| choose(id)
                            >
                                {s.name}
                            </button>
                        </li>
                    }
                }).collect_view()}
            </ul>
            <Show when=move || ready.get() && sectors.with(|l| l.len() < 2)>
                <p class="meta-text">
                    {move || match sectors.with(Vec::len) {
                        0 => "No sectors yet, so Echo can't be played.",
                        _ => "One sector so far. Echo needs at least two.",
                    }}
                </p>
            </Show>
        </section>
    }
}

/// What the editor is doing: drawing, naming a new outline, or changing a
/// chosen sector.
#[derive(Clone, Copy)]
struct Tools {
    game_id: i64,
    sectors: RwSignal<Vec<Sector>>,
    /// Brings the map up to date with a save.
    apply: Callback<Saved>,
    drawing: RwSignal<bool>,
    /// A new outline waiting for a name: its Terra Draw id and corners.
    fresh: RwSignal<Option<(String, Vec<LonLat>)>>,
    selected: RwSignal<Option<i64>>,
    name: RwSignal<String>,
    confirming: RwSignal<bool>,
    busy: RwSignal<bool>,
    error: RwSignal<Option<String>>,
}

/// A save the server accepted or refused, for the map to show.
#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
enum Saved {
    /// Saved; the new outline's Terra Draw id when it was drawn just now.
    Kept(Sector, Option<String>),
    /// Refused: put this sector back as it was.
    Refused(i64),
}

impl Tools {
    fn new(game_id: i64, sectors: RwSignal<Vec<Sector>>, apply: Callback<Saved>) -> Self {
        Self {
            game_id,
            sectors,
            apply,
            drawing: RwSignal::new(false),
            fresh: RwSignal::new(None),
            selected: RwSignal::new(None),
            name: RwSignal::new(String::new()),
            confirming: RwSignal::new(false),
            busy: RwSignal::new(false),
            error: RwSignal::new(None),
        }
    }

    #[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
    fn reset(self) {
        self.drawing.set(false);
        self.fresh.set(None);
        self.selected.set(None);
        self.confirming.set(false);
    }

    fn select(self, id: i64) {
        let name = self.sectors.with_untracked(|l| l.iter().find(|s| s.id == id).map(|s| s.name.clone()));
        self.selected.set(Some(id));
        self.name.set(name.unwrap_or_default());
        self.confirming.set(false);
        self.error.set(None);
    }

    /// Save a sector's name and outline. `feature` is the Terra Draw id of an
    /// outline drawn just now, which the saved sector replaces.
    fn save(self, id: Option<i64>, name: String, outline: Vec<LonLat>, feature: Option<String>) {
        let sectors = self.sectors;
        self.busy.set(true);
        self.error.set(None);
        leptos::task::spawn_local(async move {
            let result = admin_save_sector(self.game_id, id, name, outline).await;
            self.busy.try_set(false);
            match result {
                Ok(sector) => {
                    sectors.try_update(|list| match list.iter_mut().find(|s| s.id == sector.id) {
                        Some(s) => *s = sector.clone(),
                        None => list.push(sector.clone()),
                    });
                    if feature.is_some() {
                        self.fresh.try_set(None);
                    }
                    self.apply.run(Saved::Kept(sector, feature));
                }
                Err(e) => {
                    self.error.try_set(Some(error_text(&e)));
                    if let Some(id) = id {
                        self.apply.run(Saved::Refused(id));
                    }
                }
            }
        });
    }

    /// Something happened on the map.
    #[cfg(feature = "hydrate")]
    fn on_event(self, event: ffi::DrawEvent, editor: StoredValue<Option<ffi::SectorDraw>, LocalStorage>) {
        use ffi::DrawEvent;
        match event {
            DrawEvent::Drawn(feature) => {
                let outline = editor.with_value(|e| e.as_ref().and_then(|e| e.outline(&feature)));
                if let Some((old, _)) = self.fresh.get_untracked() {
                    editor.with_value(|e| {
                        if let Some(e) = e {
                            e.remove_feature(&old);
                        }
                    });
                }
                self.drawing.set(false);
                self.name.set(String::new());
                self.fresh.set(outline.map(|o| (feature, o)));
                // Leave Terra Draw to finish its own event before changing mode.
                set_timeout(
                    move || {
                        editor.try_with_value(|e| {
                            if let Some(e) = e {
                                e.drawing(false);
                            }
                        });
                    },
                    std::time::Duration::ZERO,
                );
            }
            DrawEvent::Reshaped(id) => {
                let outline = editor.with_value(|e| e.as_ref().and_then(|e| e.sector_outline(id)));
                let name = self.sectors.with_untracked(|l| l.iter().find(|s| s.id == id).map(|s| s.name.clone()));
                if let (Some(outline), Some(name)) = (outline, name) {
                    self.save(Some(id), name, outline, None);
                }
            }
            DrawEvent::Selected(id) => self.select(id),
            DrawEvent::Deselected => {
                self.selected.set(None);
                self.confirming.set(false);
            }
        }
    }
}
