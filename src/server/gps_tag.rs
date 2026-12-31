//! GPS Tag, as the parts it's made of see it: what it does as a game goes
//! along, what holding The Box means for a card, and the code for the effects
//! that are this game's own. `card-game.toml` has its sides and card types.
pub(crate) mod box_curses;
mod cards;
mod effects;
mod log;
pub(crate) mod marks;
mod messages;
mod readings;
mod rules;
mod scores;
mod signature;

use flow::gps::Position;
use leptos::prelude::ServerFnError;

pub(crate) use box_curses::BoxReport;
#[cfg(test)]
pub(crate) use box_curses::{box_ops, BoxOp};
pub(crate) use cards::Field;
pub use rules::GpsTag;
#[cfg(test)]
pub(crate) use rules::{resume_tx, stop_tx};
pub(crate) use readings::{dowse, google_place_id, BearingState, Place, BEARING};
pub(crate) use signature::{BoxFix, Spoof, SPOOFS};
#[cfg(test)]
pub(crate) use signature::signature;
use super::mqtt::BoxManager;

type Result<T> = std::result::Result<T, ServerFnError>;

/// Where The Box is, as the server last heard, and when it took that fix.
pub(crate) fn box_fix(boxes: &BoxManager) -> Option<BoxFix> {
    latest_box_fix(boxes).map(|(position, fixed_at)| BoxFix { position, fixed_at })
}

/// The freshest fix any box has reported, with its time.
pub(crate) fn latest_box_fix(boxes: &BoxManager) -> Option<(Position, i64)> {
    boxes
        .list_boxes()
        .into_iter()
        .filter_map(|b| {
            let telemetry = b.telemetry?;
            let fix = telemetry.fix?;
            // A fix without its accuracy can't be judged, and one without the
            // receiver's time may be old (a packet can repeat it), so either
            // sends the attempt to review.
            let position = Position {
                lat: fix.latitude,
                lon: fix.longitude,
                accuracy_m: f64::from(fix.accuracy_m?),
            };
            let at = (fix.utc_ms? / 1000) as i64;
            Some((position, at))
        })
        .max_by_key(|(_, at)| *at)
}
