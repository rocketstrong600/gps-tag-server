use std::{future::Future, ops::Deref, pin::Pin, sync::Arc};

use flow::gps::Position;
use leptos::prelude::*;

use crate::{
    card_drawing::Reading,
    card_table::{InstanceId, PlayShape},
    model::Report,
};

/// What a game adds to the hand, from its map, the phone's sensors and what its
/// cards can find out. Each has a plain answer, so a game writes only what its
/// cards need.
pub trait HandScreen: Send + Sync + 'static {
    /// Something to ask the player in the swipe that plays a card, which is the
    /// only time some phones let a page ask for a sensor. The card goes once
    /// they've answered, whatever they say.
    fn before_play(&self, _card: &PlayShape) -> Option<Asking> {
        None
    }

    /// Which way something is, for as long as a card in play says
    /// ([`InPlay::Bearing`](crate::card_table::InPlay::Bearing)).
    fn bearing(&self, _card: InstanceId, _paused: Signal<bool>) -> AnyView {
        ().into_any()
    }

    /// What a card found out, to draw on it. The plain answer is its words.
    fn finding(&self, report: &Report) -> AnyView {
        view! { <Reading text=report.summary.clone() /> }.into_any()
    }

    /// Where other teams were when they sent the proof a card asked for. The
    /// plain answer is their coordinates.
    fn places(&self, spots: Vec<Spot>) -> AnyView {
        let line = |Spot { at, name }: Spot| {
            let name = if name.is_empty() { String::new() } else { format!("{name}: ") };
            view! { <p class="reading-quote">{format!("{name}{:.5}, {:.5}", at.lat, at.lon)}</p> }
        };
        spots.into_iter().map(line).collect_view().into_any()
    }

    /// A place a card asks for as it's played. The plain answer is a box to
    /// type its coordinates in.
    fn pick_place(&self, question: PlaceQuestion) -> AnyView {
        let PlaceQuestion { label, value, on_pick, .. } = question;
        view! {
            <input type="text" class="play-text" aria-label=label.clone() placeholder=format!("{label}: latitude, longitude")
                prop:value=move || value.get() on:input=move |ev| on_pick.run(event_target_value(&ev)) />
        }
        .into_any()
    }
}

/// A question the player is being asked.
pub type Asking = Pin<Box<dyn Future<Output = ()>>>;

/// Somewhere a team was, with its name if there's more than one.
#[derive(Clone, Debug, PartialEq)]
pub struct Spot {
    pub at: Position,
    pub name: String,
}

/// A place to choose for a card, as `"lat,lon"`.
#[derive(Clone)]
pub struct PlaceQuestion {
    pub label: String,
    pub value: Memo<String>,
    pub on_pick: Callback<String>,
    /// When choosing the place is all that's left, what plays the card, such as
    /// "Play on Blue". `on_commit` then takes the place and plays it at once.
    pub commit_label: Option<Signal<Option<String>>>,
    pub on_commit: Option<Callback<String>>,
    /// The game is paused or a request is out, so nothing can be played.
    pub busy: Signal<bool>,
}

/// The game's [`HandScreen`], for everything inside the hand.
#[derive(Clone)]
pub(super) struct Screen(pub Arc<dyn HandScreen>);

impl Screen {
    pub fn get() -> Self {
        expect_context()
    }
}

impl Deref for Screen {
    type Target = dyn HandScreen;
    fn deref(&self) -> &Self::Target {
        &*self.0
    }
}
