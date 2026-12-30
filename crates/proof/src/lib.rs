//! Proof that a team did what it was asked: a photo, a clip, a voice
//! recording, a typed answer or a location, judged by the Decision Model, by
//! GPS or by the Gamemaster. `docs/PROOF.md` says how a game uses it.
pub mod capture;
pub mod decision;
pub mod gps;
pub mod spec;

pub use spec::Spec;
