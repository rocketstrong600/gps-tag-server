//! What GPS Tag adds to the hand: the compass on *Dowsing*, a map to pick a
//! place on and to show where proof came from, and drawings of what its cards
//! find out about The Box.
use card_studio::{
    card_drawing::{CompassDial, DrawnOn, PlaceSign, RangeRing, Reading, Tone},
    card_table::{InstanceId, PlayShape},
    hand::{after, Asking, HandScreen, HowHot, PlaceQuestion, Spot},
    model::Report,
};
use leptos::prelude::*;
use map::{
    api::get_sectors,
    model::{GooglePlace, Sector},
    ui::{compass::allow, LocationPicker, SectorMap, Spot as Marked, Tone as MapTone},
};

use crate::{
    api::readings::get_google_place,
    models::{range_label, Finding, IntelReport},
    ui::{
        compass::DowsingCompass,
        events::{use_live_events, MapFeed},
    },
};
use ui_kit::error_text;

/// The page a link to a team's hand opens: the card if given, or else the
/// choice of mandatory challenge the team owes.
pub fn hand_link(card: Option<InstanceId>) -> String {
    match card {
        Some(id) => format!("/?hand={id}"),
        None => "/?hand".into(),
    }
}

/// GPS Tag's part of the hand, in this game.
pub struct GpsTagHand {
    pub game_id: i64,
}

impl HandScreen for GpsTagHand {
    fn before_play(&self, card: &PlayShape) -> Option<Asking> {
        card.compass.then(|| {
            let answer = allow();
            Box::pin(async move {
                answer.await;
            }) as Asking
        })
    }

    fn bearing(&self, card: InstanceId, paused: Signal<bool>) -> AnyView {
        view! { <DowsingCompass id=card paused=paused /> }.into_any()
    }

    fn finding(&self, report: &Report) -> AnyView {
        finding(self.game_id, &report.clone().into())
    }

    fn places(&self, spots: Vec<Spot>) -> AnyView {
        let spots = spots.into_iter().map(|Spot { at, name }| Marked { at, name }).collect();
        view! { <IntelMap game_id=self.game_id drawn=Vec::new() answer=Vec::new() spots=spots /> }.into_any()
    }

    fn pick_place(&self, question: PlaceQuestion) -> AnyView {
        let PlaceQuestion { label, value, on_pick, commit_label, on_commit, busy } = question;
        view! {
            <LocationPicker game_id=self.game_id label=label value=value on_pick=on_pick
                commit_label=commit_label on_commit=on_commit busy=Some(busy) />
        }
        .into_any()
    }
}

/// What `report` says, drawn for the card it came from.
fn finding(game_id: i64, report: &IntelReport) -> AnyView {
    let summary = report.summary.clone();
    match report.finding.clone() {
        Finding::Bearing { bearing_deg } => view! {
            <Reading text=summary art=move || view! { <CompassDial bearing=Signal::stored(Some(bearing_deg)) /> }
                extra=move || view! { <p class="reading-hint">"North is at the top."</p> } />
        }
        .into_any(),
        Finding::Temperature { heats, total } => view! {
            <HowHot heats=Signal::stored(heats) total=Signal::stored(usize::from(total)) said=Signal::stored(summary) />
        }
        .into_any(),
        Finding::WithinRadius { radius_m, outcome } => {
            let headline = outcome.map(range_label).unwrap_or_default();
            view! {
                <Reading headline=headline.to_string() text=after(headline, &summary)
                    art=move || view! { <RangeRing radius_m=radius_m outcome=outcome /> } />
            }
            .into_any()
        }
        Finding::NearestPlace { name } => view! {
            <Reading text=summary art=move || view! { <PlaceSign name=name.clone() /> } />
        }
        .into_any(),
        Finding::GooglePlace { place } => view! { <FromGoogle report=report.id place=place summary=summary /> }.into_any(),
        Finding::Sector { sectors, drawn } => view! {
            <Reading text=summary art=move || view! {
                <IntelMap game_id=game_id drawn=drawn.clone() answer=sectors.clone() spots=Vec::new() />
            } />
        }
        .into_any(),
        // The hand draws another team's proof itself.
        Finding::SharedEvidence(_) | Finding::Words => view! { <Reading text=summary /> }.into_any(),
    }
}

/// A place from Google Maps, with the credit its rules ask for. One read back
/// from the Log comes without its name, which is asked for as the card opens.
#[component]
fn FromGoogle(report: i64, place: Option<GooglePlace>, summary: String) -> impl IntoView {
    let asked = place.is_none().then(|| LocalResource::new(move || get_google_place(report)));
    let known = StoredValue::new(place);
    let answer = Memo::new(move |_| known.get_value().map(Ok).or_else(|| asked?.get()));
    let found = move || answer.get().and_then(Result::ok);
    let failed = Memo::new(move |_| answer.with(|a| matches!(a, Some(Err(_)))));
    let text = move || match answer.get() {
        Some(Err(e)) => error_text(&e),
        _ => summary.clone(),
    };
    let extra = move || match failed.get() {
        true => view! {
            <button type="button" class="reading-button" on:click=move |_| if let Some(asked) = asked { asked.refetch() }>
                "Try again"
            </button>
        }
        .into_any(),
        false => view! {
            <p class="reading-credit">
                <span translate="no">"Google Maps"</span>
                {move || found().map(|p| p.providers.iter().map(|by| format!(", {by}")).collect::<String>())}
            </p>
        }
        .into_any(),
    };
    view! {
        <Reading text=Signal::derive(text) extra=move || extra
            // A blank name keeps the pin still until the real one comes.
            art=move || move || view! { <PlaceSign name=found().map_or("\u{a0}".into(), |p| p.name) /> } />
    }
}

/// The sectors *Echo* looked at (`drawn`) with its answer picked out, or
/// the game's sectors now behind where a team sent its proof from.
#[component]
fn IntelMap(game_id: i64, drawn: Vec<Sector>, answer: Vec<Sector>, spots: Vec<Marked>) -> impl IntoView {
    let fitted = use_context::<DrawnOn>().map(|card| {
        Signal::derive(move || match card.tone.get() {
            Tone::Light => MapTone::Light,
            Tone::Dark => MapTone::Dark,
        })
    });
    if !drawn.is_empty() {
        return view! { <SectorMap sectors=drawn answer=answer spots=spots fitted=fitted /> }.into_any();
    }
    let live = use_live_events();
    let current = LocalResource::new(move || {
        live.version(MapFeed::Sectors(game_id));
        get_sectors()
    });
    let sectors = Signal::derive(move || current.get().and_then(Result::ok).unwrap_or_default());
    view! { <SectorMap sectors=sectors answer=answer spots=spots fitted=fitted /> }.into_any()
}
