//! What spectators see of The Box.
use flow::gps::Position;
use leptos::prelude::*;
use ui_kit::{error_note, plural};

use crate::{
    api::spectator::get_spectator_boxes,
    models::SpectatorBoxInfo,
    ui::{
        admin::boxes::describe_event,
        events::{use_live_events, Feed},
        map::{SectorMap, Spot},
    },
};

/// Where The Box is and what it's up to.
#[component]
pub fn SpectatorBoxesCard(game_id: i64, code: String) -> impl IntoView {
    let live = use_live_events();
    let boxes = Resource::new(
        move || (game_id, code.clone(), live.version(Feed::Boxes)),
        |(gid, c, _)| get_spectator_boxes(gid, Some(c)),
    );
    // One map for as long as there's a place to show, following The Box as
    // each reading comes in.
    let places = Memo::new(move |_| {
        boxes.with(|b| {
            b.iter()
                .flatten()
                .flatten()
                .filter_map(|b| b.fix.as_ref())
                .map(|f| {
                    Spot::from(Position {
                        lat: f.latitude,
                        lon: f.longitude,
                        accuracy_m: f.accuracy_m.unwrap_or(0.0).into(),
                    })
                })
                .collect::<Vec<_>>()
        })
    });

    view! {
        <section class="card space-y-4">
            <h2 class="section-title">"The Box"</h2>

            <Transition fallback=|| view! { <p class="loading-text">"Looking for The Box…"</p> }>
                <Show when=move || places.with(|p| !p.is_empty())>
                    <SectorMap sectors=Vec::new() spots=places />
                </Show>
                {move || {
                    boxes.get().map(|res| match res {
                        Ok(list) if list.is_empty() => view! {
                            <p class="empty-state">"The Box isn't connected yet."</p>
                        }
                        .into_any(),
                        Ok(list) => {
                            let several = list.len() > 1;
                            list.into_iter()
                                .map(|b| view! { <SpectatorBox state=b named=several /> })
                                .collect_view()
                                .into_any()
                        }
                        Err(e) => error_note(&e),
                    })
                }}
            </Transition>
        </section>
    }
}

/// What a Box is up to, under the map.
#[component]
fn SpectatorBox(
    state: SpectatorBoxInfo,
    /// Say which Box it is: only worth it when there's more than one.
    named: bool,
) -> impl IntoView {
    let curses = state.active_curse_ids.len();
    let speed = state.fix.as_ref().and_then(|f| f.speed_mps).map(|s| format!("{:.0} km/h", s * 3.6));
    let place = match (&state.fix, speed) {
        (Some(_), Some(speed)) => format!("Moving at {speed}"),
        (Some(_), None) => String::new(),
        (None, _) => "Waiting for its location…".to_string(),
    };
    view! {
        <div class="space-y-3">
            <div class="flex flex-wrap items-center gap-2">
                {named.then(|| view! { <span class="font-mono text-sm font-semibold text-slate-100">{state.box_id}</span> })}
                {if state.online {
                    view! { <span class="badge-emerald"><span class="status-dot-emerald animate-pulse"></span>"Online"</span> }.into_any()
                } else {
                    view! { <span class="badge-rose"><span class="status-dot-rose"></span>"Offline"</span> }.into_any()
                }}
                {state.ribbon_pulled.then(|| view! { <span class="badge-amber">"Pin 3 pulled: it mustn't move"</span> })}
                {(curses > 0).then(|| view! { <span class="badge-amber">{plural(curses, "active curse", "active curses")}</span> })}
                <span class="meta-text">{place}</span>
            </div>
            {(!state.recent_events.is_empty()).then(|| view! {
                <div class="divider pt-2 space-y-1">
                    <p class="field-label">"Recent events"</p>
                    {state.recent_events
                        .into_iter()
                        .take(5)
                        .map(|ev| view! { <p class="text-xs text-slate-300">{describe_event(&ev.event)}</p> })
                        .collect_view()}
                </div>
            })}
        </div>
    }
}
