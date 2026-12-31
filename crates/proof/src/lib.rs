//! Proof that a team did what it was asked: a photo, a clip, a voice
//! recording, a typed answer or a location, judged by the Decision Model, by
//! GPS or by the Gamemaster. `docs/PROOF.md` says how a game uses it.

// Release builds monomorphise the large Leptos view types deeply enough to pass the default limit of 128.
#![recursion_limit = "256"]

pub mod api;
pub mod camera;
pub mod capture;
pub mod decision;
pub mod events;
pub mod gps;
pub mod model;
pub mod review;
#[cfg(feature = "ssr")]
pub mod server;
pub mod sheet;
pub mod spec;

pub use spec::Spec;
