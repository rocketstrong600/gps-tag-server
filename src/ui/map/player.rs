//! A private street map for the player: map sectors plus only the indicators
//! this team is allowed to see (The Box and active spoofs while Hunted, plus
//! the team's own Radar, target spots and intel indicators). Phone GPS stays on
//! the device.
use card_studio::gps::Heat;
use leptos::{html, prelude::*};

use crate::{
    api::map::get_player_map,
    duration::format_duration,
    models::{IndicatorKind, MapIndicator, MapView},
    ui::events::{use_live_events, Feed},
};

/// A Box fix older than this is flagged stale on live maps so a disconnected
/// Box doesn't look current indefinitely.
const BOX_STALE_SECS: i64 = 120;

/// Outside the live score row so a score update can't close the map.
#[component]
pub fn PlayerMap(
    game_id: i64,
    team_id: i64,
    /// When set to an indicator ID, opens the map and frames that indicator.
    focus_indicator: RwSignal<Option<String>>,
) -> impl IntoView {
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
                <MapBody game_id=game_id team_id=team_id focus_indicator=focus_indicator />
            </Show>
        </dialog>
    }
}

/// Active objectives come first so compulsory spots are never pushed off-screen
/// by secondary intel chips.
pub(super) fn indicator_priority(kind: IndicatorKind) -> u8 {
    match kind {
        IndicatorKind::TargetSpot => 0,
        IndicatorKind::Box => 1,
        IndicatorKind::Spoof => 2,
        IndicatorKind::Bearing => 3,
        IndicatorKind::TeamPin => 4,
        IndicatorKind::Echo => 5,
        IndicatorKind::RadiusIn | IndicatorKind::RadiusOut | IndicatorKind::RadiusUnsure => 6,
        IndicatorKind::Heat(_) => 7,
    }
}

pub(super) fn indicator_dot_class(kind: IndicatorKind) -> &'static str {
    match kind {
        IndicatorKind::Box => "ind-dot ind-box",
        IndicatorKind::Spoof => "ind-dot ind-spoof",
        IndicatorKind::TeamPin => "ind-dot ind-pin",
        IndicatorKind::Echo => "ind-dot ind-echo",
        IndicatorKind::RadiusIn => "ind-dot ind-in",
        IndicatorKind::RadiusOut => "ind-dot ind-out",
        IndicatorKind::RadiusUnsure => "ind-dot ind-echo",
        IndicatorKind::Bearing => "ind-dot ind-bearing",
        IndicatorKind::TargetSpot => "ind-dot ind-target",
        IndicatorKind::Heat(heat) => match heat {
            Heat::ReallyCold => "ind-dot ind-heat-really-cold",
            Heat::Cold => "ind-dot ind-heat-cold",
            Heat::Lukewarm => "ind-dot ind-heat-lukewarm",
            Heat::Warm => "ind-dot ind-heat-warm",
            Heat::Hot => "ind-dot ind-heat-hot",
            Heat::ReallyHot => "ind-dot ind-heat-really-hot",
            Heat::Burning => "ind-dot ind-heat-burning",
            Heat::OnFire => "ind-dot ind-heat-on-fire",
        },
    }
}

fn format_age(secs: i64) -> String {
    let secs = secs.max(0);
    if secs < 5 {
        "just now".to_string()
    } else if secs < 60 {
        format!("{secs}s ago")
    } else if secs < 3600 {
        format!("{}m ago", secs / 60)
    } else {
        format!("{}h ago", secs / 3600)
    }
}

pub(super) fn indicator_stale(ind: &MapIndicator, server_now: i64) -> bool {
    ind.kind == IndicatorKind::Box
        && ind.at_unix.is_some_and(|at| server_now - at >= BOX_STALE_SECS)
}

/// Concise primary metadata shown on the chip for quick outdoor scanning.
pub(super) fn indicator_meta(ind: &MapIndicator, server_now: i64) -> Option<String> {
    let age = ind.at_unix.map(|at| (server_now - at).max(0));
    match ind.kind {
        IndicatorKind::Box => age.map(|secs| {
            if secs >= BOX_STALE_SECS {
                format!("stale · {}", format_age(secs))
            } else {
                format_age(secs)
            }
        }),
        IndicatorKind::TeamPin => age.map(format_age).or_else(|| {
            ind.expires_at
                .map(|exp| format_duration((exp - server_now).max(0)))
        }),
        IndicatorKind::TargetSpot => ind
            .expires_at
            .map(|exp| format_duration((exp - server_now).max(0)))
            .or_else(|| (!ind.detail.is_empty()).then(|| ind.detail.clone())),
        IndicatorKind::Spoof => ind
            .expires_at
            .map(|exp| format_duration((exp - server_now).max(0))),
        _ => ind
            .expires_at
            .map(|exp| format_duration((exp - server_now).max(0)))
            .or_else(|| age.map(format_age)),
    }
}

/// Full secondary metadata (accuracy and remaining time) exposed on hover/focus
/// and for assistive tech without crowding every chip.
pub(super) fn indicator_detail_title(ind: &MapIndicator, server_now: i64) -> Option<String> {
    let age = ind.at_unix.map(|at| (server_now - at).max(0));
    let mut parts = Vec::new();
    if let Some(secs) = age {
        if indicator_stale(ind, server_now) {
            parts.push(format!("stale ({})", format_age(secs)));
        } else {
            parts.push(format_age(secs));
        }
    }
    if let Some(exp) = ind.expires_at {
        parts.push(format!("{} left", format_duration((exp - server_now).max(0))));
    }
    if !ind.detail.is_empty() {
        parts.push(ind.detail.clone());
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

fn strip_privileged(view: &mut MapView) {
    view.indicators
        .retain(|ind| !matches!(ind.kind, IndicatorKind::Box | IndicatorKind::Spoof));
    view.live_tracking = false;
}

/// Lives only while the dialog is open. The opening task and any map it
/// created are dropped together, even if the style hasn't finished loading.
#[component]
fn MapBody(game_id: i64, team_id: i64, focus_indicator: RwSignal<Option<String>>) -> impl IntoView {
    let host = NodeRef::<html::Div>::new();
    let ready = RwSignal::new(false);
    let problem = RwSignal::new(None::<String>);
    let poll = RwSignal::new(0u64);
    let sectors_open = RwSignal::new(false);
    let live = use_live_events();
    let role_gen = Memo::new(move |_| (live.version(Feed::Holder(game_id)), live.version(Feed::Session)));
    let feeds = Memo::new(move |_| {
        (
            role_gen.get(),
            live.version(Feed::Sectors(game_id)),
            live.version(Feed::Play(game_id)),
            live.version(Feed::Packs(game_id)),
            live.version(Feed::Intel { game_id, team_id }),
        )
    });
    let shown = RwSignal::new(None::<Result<MapView, ()>>);

    let data = LocalResource::new(move || {
        let snap = feeds.get();
        poll.get();
        async move { (snap, get_player_map().await) }
    });

    // On a player session change (reassignment/kick), clear all team-scoped
    // indicators while keeping sector outlines; on a holder change alone, drop
    // Hunted-only Box/Spoof indicators immediately while refetching.
    Effect::new(move |prev_gen: Option<(u64, u64)>| {
        let (holder, session) = role_gen.get();
        if let Some((prev_holder, prev_session)) = prev_gen {
            if session != prev_session {
                shown.update(|slot| {
                    if let Some(Ok(view)) = slot {
                        view.indicators.clear();
                        view.live_tracking = false;
                    }
                });
            } else if holder != prev_holder {
                shown.update(|slot| {
                    if let Some(Ok(view)) = slot {
                        strip_privileged(view);
                    }
                });
            }
        }
        (holder, session)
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
                                    view.show_live(&view_data.sectors, &view_data.indicators, view_data.server_now, false);
                                    view.frame_indicator(ind);
                                    did_frame = true;
                                    return;
                                }
                            }
                            if view.show_live(&view_data.sectors, &view_data.indicators, view_data.server_now, !framed) {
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
                Some(Ok(v)) => {
                    v.live_tracking
                        || v.indicators
                            .iter()
                            .any(|i| i.expires_at.is_some() || i.at_unix.is_some())
                }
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
            let now = view_data.server_now;
            let mut sorted: Vec<&MapIndicator> = view_data.indicators.iter().collect();
            sorted.sort_by_key(|ind| indicator_priority(ind.kind));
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
                    {sorted.into_iter().map(|ind| {
                        let id = ind.id.clone();
                        let dot = indicator_dot_class(ind.kind);
                        let meta = indicator_meta(ind, now);
                        let title = indicator_detail_title(ind, now);
                        let stale = indicator_stale(ind, now);
                        view! {
                            <button type="button" class="sector-chip indicator-chip" class:ind-stale=stale
                                title=title
                                disabled=move || !ready.get()
                                on:click=move |_| frame_indicator(id.clone())>
                                <span class=dot aria-hidden="true"></span>
                                <span>{ind.label.clone()}</span>
                                {meta.map(|m| view! { <span class="ind-meta">{m}</span> })}
                            </button>
                        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::IndicatorShape;
    use card_studio::gps::Position;

    fn sample(kind: IndicatorKind, detail: &str, expires_at: Option<i64>, at_unix: Option<i64>) -> MapIndicator {
        MapIndicator {
            id: "x".into(),
            kind,
            label: "X".into(),
            detail: detail.into(),
            expires_at,
            at_unix,
            shape: IndicatorShape::Point {
                at: Position { lat: -16.92, lon: 145.77, accuracy_m: 8.0 },
                accuracy_m: 8.0,
            },
        }
    }

    #[test]
    fn indicator_meta_reports_fix_age_and_stale_box() {
        let fresh_box = sample(IndicatorKind::Box, "±8 m", None, Some(1000));
        assert!(!indicator_stale(&fresh_box, 1015));
        assert_eq!(indicator_meta(&fresh_box, 1015).as_deref(), Some("15s ago"));
        assert_eq!(indicator_detail_title(&fresh_box, 1015).as_deref(), Some("15s ago · ±8 m"));

        let stale_box = sample(IndicatorKind::Box, "±8 m", None, Some(1000));
        assert!(indicator_stale(&stale_box, 1250));
        assert_eq!(indicator_meta(&stale_box, 1250).as_deref(), Some("stale · 4m ago"));

        let radar = sample(IndicatorKind::TeamPin, "±10 m", Some(1300), Some(1000));
        assert_eq!(indicator_meta(&radar, 1070).as_deref(), Some("1m ago"));
        assert_eq!(indicator_detail_title(&radar, 1070).as_deref(), Some("1m ago · 03:50 left · ±10 m"));

        let target = sample(IndicatorKind::TargetSpot, "30 m", None, None);
        assert_eq!(indicator_meta(&target, 1070).as_deref(), Some("30 m"));
        assert!(indicator_priority(IndicatorKind::TargetSpot) < indicator_priority(IndicatorKind::Echo));
        assert_eq!(indicator_dot_class(IndicatorKind::Heat(Heat::ReallyCold)), "ind-dot ind-heat-really-cold");
        assert_eq!(indicator_dot_class(IndicatorKind::Heat(Heat::OnFire)), "ind-dot ind-heat-on-fire");
    }
}
