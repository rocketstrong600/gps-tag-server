//! Judging an `auto_gps` checkpoint: is the team's fix within the card's
//! radius of the spot?
//!
//! A fix is a circle, not a point, so the judgement mirrors the Decision
//! Model's confidence limits: pass when the fix is inside the radius and
//! precise enough to tell, fail only when even the most favourable reading is
//! outside, and leave everything between to the Gamemaster.

use crate::decision::CheckOutcome;

/// Mean Earth radius, in metres.
const EARTH_RADIUS_M: f64 = 6_371_008.8;

/// A position with its uncertainty, in metres.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Position {
    pub lat: f64,
    pub lon: f64,
    pub accuracy_m: f64,
}

/// Great-circle distance between two points, in metres.
pub fn distance_m(a: Position, b: Position) -> f64 {
    let (lat1, lat2) = (a.lat.to_radians(), b.lat.to_radians());
    let dlat = lat2 - lat1;
    let dlon = (b.lon - a.lon).to_radians();
    let h = (dlat / 2.0).sin().powi(2) + lat1.cos() * lat2.cos() * (dlon / 2.0).sin().powi(2);
    2.0 * EARTH_RADIUS_M * h.sqrt().min(1.0).asin()
}

/// How a fix measures against a target, and the distance between them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reading {
    pub outcome: CheckOutcome,
    pub distance_m: f64,
}

/// Judge `fix` against `radius_m` around `target`. Both positions' accuracy
/// counts, so a target that is itself a GPS fix (The Box) widens the doubt.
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
    fn distance_is_great_circle_metres() {
        assert!((distance_m(LAGOON, at(100.0, 0.0)) - 100.0).abs() < 0.5);
        let sydney = Position {
            lat: -33.8688,
            lon: 151.2093,
            accuracy_m: 0.0,
        };
        let km = distance_m(LAGOON, sydney) / 1000.0;
        assert!((1960.0..1975.0).contains(&km), "{km}");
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
