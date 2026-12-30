//! The map on a page: the live map for a player ([`PlayerMap`]) and for the
//! Gamemaster ([`GmLiveMap`]), the sectors on their own ([`SectorMap`]) or to
//! draw ([`SectorEditor`]), choosing a spot ([`LocationPicker`]), and the
//! phone's [`compass`]. MapLibre GL draws the map and Terra Draw the outlines,
//! both loaded from `public/vendor` only when a map opens. The page's
//! [`LiveEvents`](flow::live::LiveEvents) have to know this crate's messages.
use flow::gps::Position;

pub mod compass;
#[cfg(feature = "hydrate")]
mod ffi;
mod gm;
mod picker;
mod player;
mod sectors;
pub use gm::GmLiveMap;
pub use picker::LocationPicker;
pub use player::PlayerMap;
pub use sectors::{SectorEditor, SectorMap, SectorWords};

/// What an indicator last seen a while ago is drawn in, whatever its colour.
const STALE_COLOUR: &str = "#f59e0b";

/// Whether a map is light or dark, to suit what it's drawn on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Tone {
    Light,
    #[default]
    Dark,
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
