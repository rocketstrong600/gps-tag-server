//! What the Gamemaster sends messages with, and sees of those sent. They're
//! shown on a page whose [`LiveEvents`](flow::live::LiveEvents) know this
//! crate's messages.
mod queue;
mod team;

pub use queue::QueuePanel;
pub use team::TeamForm;
