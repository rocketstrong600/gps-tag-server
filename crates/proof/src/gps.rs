//! Whether someone is where they should be.
//!
//! A fix is a circle, not a point. [`judge`] mirrors the Decision Model's
//! confidence limits: it passes when the fix is inside the radius and precise
//! enough to tell, fails only when even the most favourable reading is outside,
//! and leaves everything between undecided.
use flow::gps::{distance_m, Position};

use crate::decision::CheckOutcome;

/// How a fix measures against a target, and the distance between them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reading {
    pub outcome: CheckOutcome,
    pub distance_m: f64,
}

/// Judge `fix` against `radius_m` around `target`. Both positions' accuracy
/// counts, so a target that is itself a GPS fix widens the doubt.
pub fn judge(fix: Position, target: Position, radius_m: f64) -> Reading {
    let distance = distance_m(fix, target);
    let doubt = fix.accuracy_m + target.accuracy_m;
    let outcome = if distance - doubt > radius_m {
        CheckOutcome::Fail
    } else if distance <= radius_m && doubt <= radius_m {
        CheckOutcome::Pass
    } else {
        CheckOutcome::Unsure
    };
    Reading {
        outcome,
        distance_m: distance,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAGOON: Position = Position {
        lat: -16.9190,
        lon: 145.7781,
        accuracy_m: 0.0,
    };

    fn at(north_m: f64, accuracy_m: f64) -> Position {
        Position {
            lat: LAGOON.lat + north_m / 111_195.0,
            accuracy_m,
            ..LAGOON
        }
    }

    #[test]
    fn a_fix_passes_inside_fails_outside_and_doubts_between() {
        use CheckOutcome::*;
        let judge = |north, accuracy| judge(at(north, accuracy), LAGOON, 50.0).outcome;
        assert_eq!(judge(30.0, 10.0), Pass);
        // Inside, but too vague to tell at this radius.
        assert_eq!(judge(30.0, 80.0), Unsure);
        // Outside, but the fix could still be inside.
        assert_eq!(judge(60.0, 15.0), Unsure);
        assert_eq!(judge(120.0, 15.0), Fail);
        // The target's own accuracy counts too.
        let boxed = Position {
            accuracy_m: 30.0,
            ..LAGOON
        };
        assert_eq!(super::judge(at(30.0, 10.0), boxed, 50.0).outcome, Pass);
        assert_eq!(super::judge(at(30.0, 25.0), boxed, 50.0).outcome, Unsure);
    }
}
