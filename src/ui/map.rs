//! The game's map, for *Echo*'s sectors. The Gamemaster draws and names them
//! on the Setup tab ([`SectorEditor`]); a team sees them behind Echo's answer,
//! or where a team sent its proof from (*Radar*), on the card that asked
//! ([`SectorMap`]). MapLibre GL draws the map and Terra Draw the outlines,
//! both loaded from `public/vendor` only when a map opens.
use std::collections::VecDeque;

use card_studio::card_drawing::DrawnOn;
use flow::gps::{LonLat, Position};
use leptos::prelude::*;

use crate::{
    api::map::{
        admin_add_sector, admin_delete_sector, admin_get_sectors, admin_rename_sector, admin_reshape_sector,
        admin_restack_sector, SectorWrite,
    },
    models::{Sector, MAX_SECTOR_NAME},
};
use ui_kit::{alert, error_text};

#[cfg(feature = "hydrate")]
mod ffi;
mod gm;
mod picker;
mod player;
pub use gm::GmLiveMap;
pub use picker::LocationPicker;
pub use player::PlayerMap;

/// What an indicator last seen a while ago is drawn in, whatever its colour.
const STALE_COLOUR: &str = "#f59e0b";

/// Work that stops when this is dropped. A map still opening when its
/// component goes, or its tab closes, goes with it: it can't keep a WebGL
/// context or reach the component's signals after they're gone.
#[cfg(feature = "hydrate")]
struct Task(futures::future::AbortHandle);

#[cfg(feature = "hydrate")]
impl Task {
    fn spawn(work: impl std::future::Future<Output = ()> + 'static) -> Self {
        let (handle, registration) = futures::future::AbortHandle::new_pair();
        leptos::task::spawn_local(async move {
            let _ = futures::future::Abortable::new(work, registration).await;
        });
        Self(handle)
    }
}

#[cfg(feature = "hydrate")]
impl Drop for Task {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// A place marked on a [`SectorMap`], with a name beside it if it has one.
#[derive(Clone, Debug, PartialEq)]
pub struct Spot {
    pub at: Position,
    pub name: String,
}

impl From<Position> for Spot {
    fn from(at: Position) -> Self {
        Self { at, name: String::new() }
    }
}

/// A map of the game's sectors, with *Echo*'s answer picked out. Drawn on a
/// card it fills the space it's given, in light or dark to suit the card.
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
    spots: Signal<Vec<Spot>>,
) -> impl IntoView {
    let host = NodeRef::<leptos::html::Div>::new();
    let problem = RwSignal::new(None::<String>);
    let card = use_context::<DrawnOn>();
    #[cfg(feature = "hydrate")]
    {
        // Dropping the map, when this unmounts, frees its WebGL context, and
        // dropping its opening stops that.
        let map = StoredValue::new_local(None::<ffi::SectorView>);
        let opening = StoredValue::new_local(None::<Task>);
        Effect::new(move |_| {
            let Some(el) = host.get() else { return };
            let tone = card.map(|c| c.tone.get()).unwrap_or_default();
            // Opened again if the card turns out lighter or darker than it
            // looked: the old map goes first, as phones allow few at once.
            opening.set_value(None);
            map.set_value(None);
            let task = Task::spawn(async move {
                let mode = if card.is_some() { ffi::ViewMode::Card } else { ffi::ViewMode::Inline };
                match ffi::SectorView::open(&el, tone, mode).await {
                    Ok(view) => {
                        let shown = (sectors.try_get_untracked(), answer.try_get_untracked(), spots.try_get_untracked());
                        if let (Some(sectors), Some(answer), Some(spots)) = shown {
                            view.show(&sectors, &answer, &spots);
                            map.try_update_value(|slot| *slot = Some(view));
                        }
                    }
                    Err(e) => {
                        problem.try_set(Some(e));
                    }
                }
            });
            opening.set_value(Some(task));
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
        <div class="sector-map-frame" class:on-card=card.is_some() data-control=card.map(|_| "")>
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
    let near = RwSignal::new(Vec::<LonLat>::new());
    let load_error = RwSignal::new(None::<String>);
    Effect::new(move |_| match loaded.get() {
        Some(Ok(data)) => {
            sectors.set(data.sectors);
            near.set(data.near);
            ready.set(true);
        }
        Some(Err(e)) => load_error.set(Some(error_text(&e))),
        None => {}
    });

    let tools = Tools::new(game_id, sectors);
    let host = NodeRef::<leptos::html::Div>::new();
    let map_ready = RwSignal::new(false);
    let problem = RwSignal::new(None::<String>);

    #[cfg(feature = "hydrate")]
    {
        // Leaving the tab drops the opening, which stops it, and the editor,
        // which frees the map's WebGL context.
        let opening = StoredValue::new_local(None::<Task>);
        // A memo, so the map only opens or closes when this really changes.
        let wanted = Memo::new(move |_| open.get() && ready.get() && !locked.get());
        Effect::new(move |_| {
            let wanted = wanted.get();
            let Some(el) = host.get() else { return };
            if !wanted {
                opening.set_value(None);
                tools.editor.set_value(None);
                map_ready.set(false);
                tools.reset();
                return;
            }
            if opening.with_value(Option::is_some) {
                return;
            }
            problem.set(None);
            let list = sectors.get_untracked();
            let near = near.get_untracked();
            let on_event = move |event| tools.on_event(event);
            opening.set_value(Some(Task::spawn(async move {
                match ffi::SectorDraw::open(&el, &list, &near, on_event).await {
                    Ok(draw) => {
                        tools.editor.try_update_value(|slot| *slot = Some(draw));
                        map_ready.try_set(true);
                    }
                    Err(e) => {
                        problem.try_set(Some(e));
                    }
                }
            })));
        });
    }

    let start_drawing = move |_| {
        tools.error.set(None);
        #[cfg(feature = "hydrate")]
        tools.map(|e| {
            if let Some(id) = tools.selected.get_untracked() {
                e.deselect(id);
            }
            e.drawing(true);
        });
        tools.drawing.set(true);
    };
    let stop_drawing = move |_| {
        #[cfg(feature = "hydrate")]
        tools.map(|e| e.drawing(false));
        tools.drawing.set(false);
    };
    let discard = move |_| {
        #[cfg(feature = "hydrate")]
        if let Some(feature) = tools.fresh.get_untracked() {
            tools.map(|e| e.remove_feature(&feature));
        }
        tools.fresh.set(None);
        tools.error.set(None);
    };
    let save_new = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let Some(feature) = tools.fresh.get_untracked() else { return };
        // The outline as it is now: it may have been reshaped since it was drawn.
        #[cfg(feature = "hydrate")]
        let Some(outline) = tools.map(|e| e.outline(&feature)).flatten() else { return };
        #[cfg(not(feature = "hydrate"))]
        let outline = Vec::new();
        tools.send(Write::Add {
            feature,
            name: tools.name.get_untracked(),
            outline,
        });
    };
    let rename = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let Some(id) = tools.selected.get_untracked() else { return };
        tools.send(Write::Rename {
            id,
            name: tools.name.get_untracked(),
        });
    };
    let delete = move |_| {
        let Some(id) = tools.selected.get_untracked() else { return };
        tools.send(Write::Delete { id });
    };
    let restack = move |front: bool| {
        let Some(id) = tools.selected.get_untracked() else { return };
        tools.send(Write::Restack { id, front });
    };
    // The list runs from the bottom of the stack to the top.
    let at_end = move |top: bool| {
        let id = tools.selected.get();
        sectors.with(|l| if top { l.last() } else { l.first() }.map(|s| s.id) == id)
    };
    let done = move |_| {
        #[cfg(feature = "hydrate")]
        if let Some(id) = tools.selected.get_untracked() {
            tools.map(|e| e.deselect(id));
        }
        tools.selected.set(None);
    };
    let choose = move |id: i64| {
        tools.error.set(None);
        #[cfg(feature = "hydrate")]
        tools.map(|e| {
            e.drawing(false);
            e.select(id);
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
                    <Show when=move || sectors.with(|l| l.len() > 1)>
                        <div class="sector-tools">
                            <p class="field-hint">"Where sectors overlap, Echo names the one on top."</p>
                            <button type="button" class="btn-ghost" disabled=move || tools.busy.get() || at_end(true)
                                on:click=move |_| restack(true)>"Bring to front"</button>
                            <button type="button" class="btn-ghost" disabled=move || tools.busy.get() || at_end(false)
                                on:click=move |_| restack(false)>"Send to back"</button>
                        </div>
                    </Show>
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
                <p class="text-sm text-slate-400">
                    {move || if sectors.with(|l| !l.is_empty()) {
                        "Tap a sector to rename, reshape or delete it."
                    } else if near.with(Vec::is_empty) {
                        "First find the town: zoom in, or press the target on the map to go to where you are."
                    } else {
                        ""
                    }}
                </p>
            </div>
        }
        .into_any()
    };

    view! {
        <section id="sectors" class="card space-y-3" aria-labelledby="map-sectors">
            <div class="space-y-1">
                <h2 id="map-sectors" class="section-title">"Map sectors"</h2>
                <p class="text-sm text-slate-400">
                    "Used by Echo to name which sector holds The Box, and by location-picking cards to bound chosen spots. "
                    "Where sectors overlap, the top one wins (newest unless reordered). Echo needs at least two."
                </p>
            </div>
            {move || load_error.get().map(alert)}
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
            {move || tools.error.get().map(alert)}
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
/// chosen sector, and the changes on their way to the server.
#[derive(Clone, Copy)]
struct Tools {
    game_id: i64,
    sectors: RwSignal<Vec<Sector>>,
    #[cfg(feature = "hydrate")]
    editor: StoredValue<Option<ffi::SectorDraw>, LocalStorage>,
    drawing: RwSignal<bool>,
    /// The Terra Draw id of a new outline waiting for a name.
    fresh: RwSignal<Option<String>>,
    selected: RwSignal<Option<i64>>,
    name: RwSignal<String>,
    confirming: RwSignal<bool>,
    /// A change is with the server. They go one at a time, in order, each
    /// from the sector as the one before left it.
    busy: RwSignal<bool>,
    waiting: StoredValue<VecDeque<Write>>,
    error: RwSignal<Option<String>>,
}

/// A change to a sector, waiting to be sent.
#[derive(Clone, Debug)]
enum Write {
    /// Save the new outline drawn as Terra Draw feature `feature`.
    Add {
        feature: String,
        name: String,
        outline: Vec<LonLat>,
    },
    Rename {
        id: i64,
        name: String,
    },
    /// Its outline after a drag. A later drag waiting replaces this one.
    #[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
    Reshape {
        id: i64,
        outline: Vec<LonLat>,
    },
    Delete {
        id: i64,
    },
    /// To the top of the stack (`front`), or the bottom.
    Restack {
        id: i64,
        front: bool,
    },
}

impl Write {
    fn sector(&self) -> Option<i64> {
        match self {
            Write::Add { .. } => None,
            Write::Rename { id, .. } | Write::Reshape { id, .. } | Write::Delete { id } | Write::Restack { id, .. } => {
                Some(*id)
            }
        }
    }
}

impl Tools {
    fn new(game_id: i64, sectors: RwSignal<Vec<Sector>>) -> Self {
        Self {
            game_id,
            sectors,
            #[cfg(feature = "hydrate")]
            editor: StoredValue::new_local(None),
            drawing: RwSignal::new(false),
            fresh: RwSignal::new(None),
            selected: RwSignal::new(None),
            name: RwSignal::new(String::new()),
            confirming: RwSignal::new(false),
            busy: RwSignal::new(false),
            waiting: StoredValue::new(VecDeque::new()),
            error: RwSignal::new(None),
        }
    }

    /// Do something with the map, if it's open.
    #[cfg(feature = "hydrate")]
    fn map<T>(self, f: impl FnOnce(&ffi::SectorDraw) -> T) -> Option<T> {
        self.editor.try_with_value(|e| e.as_ref().map(f)).flatten()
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

    fn saved(self, id: i64) -> Option<Sector> {
        self.sectors
            .try_with_untracked(|l| l.iter().find(|s| s.id == id).cloned())
            .flatten()
    }

    /// Send `write` once the changes before it are done.
    fn send(self, write: Write) {
        let idle = !self.busy.get_untracked();
        if idle {
            self.error.set(None);
        }
        self.waiting.update_value(|waiting| {
            if let Write::Reshape { id, outline } = &write {
                let later = waiting.iter_mut().find_map(|w| match w {
                    Write::Reshape { id: other, outline } if other == id => Some(outline),
                    _ => None,
                });
                if let Some(waiting) = later {
                    *waiting = outline.clone();
                    return;
                }
            }
            waiting.push_back(write);
        });
        if idle {
            self.next();
        }
    }

    /// Send the next change waiting, if there is one.
    fn next(self) {
        let Some(write) = self.waiting.try_update_value(VecDeque::pop_front).flatten() else {
            self.busy.try_set(false);
            return;
        };
        // Each change is made to the sector as the one before left it.
        let revision = write.sector().map(|id| self.saved(id).map(|s| s.revision));
        if revision == Some(None) {
            // Deleted meanwhile.
            return self.next();
        }
        let revision = revision.flatten().unwrap_or_default();
        self.busy.try_set(true);
        let game = self.game_id;
        leptos::task::spawn_local(async move {
            match write {
                Write::Add { feature, name, outline } => self.added(feature, admin_add_sector(game, name, outline).await),
                Write::Rename { id, name } => self.changed(id, admin_rename_sector(game, id, revision, name).await),
                Write::Reshape { id, outline } => {
                    self.changed(id, admin_reshape_sector(game, id, revision, outline).await)
                }
                Write::Delete { id } => self.deleted(id, admin_delete_sector(game, id).await),
                Write::Restack { id, front } => self.restacked(admin_restack_sector(game, id, front).await),
            }
            self.relabel();
            self.next();
        });
    }

    fn added(self, feature: String, result: Result<Sector, ServerFnError>) {
        let sector = match result {
            Ok(sector) => sector,
            Err(e) => {
                // The new outline stays, to try another name.
                self.error.try_set(Some(error_text(&e)));
                return;
            }
        };
        self.sectors.try_update(|l| l.push(sector.clone()));
        if self.fresh.try_get_untracked().flatten().as_ref() == Some(&feature) {
            self.fresh.try_set(None);
        }
        #[cfg(feature = "hydrate")]
        self.map(|e| {
            e.remove_feature(&feature);
            e.add(&sector);
        });
        #[cfg(not(feature = "hydrate"))]
        let _ = feature;
    }

    fn changed(self, id: i64, result: Result<SectorWrite, ServerFnError>) {
        let reshape_waiting = || {
            self.waiting
                .try_with_value(|w| w.iter().any(|w| matches!(w, Write::Reshape { id: other, .. } if *other == id)))
                .unwrap_or(false)
        };
        let shown = match result {
            Ok(SectorWrite::Saved(sector)) => {
                self.keep(&sector);
                // As the server tidied it, unless a newer drag is on its way.
                (!reshape_waiting()).then_some(sector)
            }
            Ok(SectorWrite::Changed(sector)) => {
                // Another tab's change stands: drop this tab's, waiting or not.
                self.keep(&sector);
                self.waiting.try_update_value(|w| w.retain(|w| w.sector() != Some(id)));
                if self.selected.try_get_untracked().flatten() == Some(id) {
                    self.name.try_set(sector.name.clone());
                }
                self.error.try_set(Some(format!(
                    "{} was changed in another tab, so this is how it is now.",
                    sector.name
                )));
                Some(sector)
            }
            Err(e) => {
                self.error.try_set(Some(error_text(&e)));
                if reshape_waiting() {
                    None
                } else {
                    self.saved(id)
                }
            }
        };
        #[cfg(feature = "hydrate")]
        if let Some(sector) = shown {
            self.map(|e| {
                let current = e.sector_outline(id).map(|o| flow::gps::tidy_outline(&o));
                if current != Some(Ok(sector.outline.clone())) {
                    e.reset(&sector);
                }
            });
        }
        #[cfg(not(feature = "hydrate"))]
        let _ = shown;
    }

    fn deleted(self, id: i64, result: Result<(), ServerFnError>) {
        if let Err(e) = result {
            self.error.try_set(Some(error_text(&e)));
            return;
        }
        self.sectors.try_update(|l| l.retain(|s| s.id != id));
        if self.selected.try_get_untracked().flatten() == Some(id) {
            self.selected.try_set(None);
            self.confirming.try_set(false);
        }
        #[cfg(feature = "hydrate")]
        self.map(|e| e.remove(id));
    }

    /// Take the server's stack of sectors, which also shows any change made
    /// in another tab.
    fn restacked(self, result: Result<Vec<Sector>, ServerFnError>) {
        let list = match result {
            Ok(list) => list,
            Err(e) => {
                self.error.try_set(Some(error_text(&e)));
                return;
            }
        };
        // A sector changed in another tab meanwhile: edits waiting for it were
        // made to the old copy, so drop them, as `changed` does.
        let stale: Vec<(i64, String)> = list
            .iter()
            .filter(|s| self.saved(s.id).is_some_and(|mine| mine.revision != s.revision))
            .map(|s| (s.id, s.name.clone()))
            .collect();
        self.waiting
            .try_update_value(|w| w.retain(|w| w.sector().is_none_or(|id| stale.iter().all(|(s, _)| *s != id))));
        // The list goes in first: reselecting on the map reads the name from it.
        #[cfg(feature = "hydrate")]
        let shown = list.clone();
        self.sectors.try_set(list);
        #[cfg(feature = "hydrate")]
        {
            let selected = self.selected.try_get_untracked().flatten();
            self.map(|e| e.restack(&shown, selected));
        }
        // After the map's reselection, which clears the message.
        if let Some((_, name)) = stale.first() {
            self.error
                .try_set(Some(format!("{name} was changed in another tab, so this is how it is now.")));
        }
    }

    /// Put the server's copy of a sector in the list.
    fn keep(self, sector: &Sector) {
        self.sectors.try_update(|list| match list.iter_mut().find(|s| s.id == sector.id) {
            Some(s) => *s = sector.clone(),
            None => list.push(sector.clone()),
        });
    }

    /// Show the sectors' names as they are now.
    fn relabel(self) {
        #[cfg(feature = "hydrate")]
        if let Some(sectors) = self.sectors.try_get_untracked() {
            self.map(|e| e.label(&sectors));
        }
    }

    /// Something happened on the map.
    #[cfg(feature = "hydrate")]
    fn on_event(self, event: ffi::DrawEvent) {
        use ffi::DrawEvent;
        match event {
            DrawEvent::Drawn(feature) => {
                if let Some(old) = self.fresh.get_untracked() {
                    self.map(|e| e.remove_feature(&old));
                }
                self.drawing.set(false);
                self.name.set(String::new());
                self.fresh.set(Some(feature));
                // Leave Terra Draw to finish its own event before changing mode.
                set_timeout(
                    move || {
                        self.map(|e| e.drawing(false));
                    },
                    std::time::Duration::ZERO,
                );
            }
            DrawEvent::Reshaped(id) => {
                if let Some(outline) = self.map(|e| e.sector_outline(id)).flatten() {
                    self.send(Write::Reshape { id, outline });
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
