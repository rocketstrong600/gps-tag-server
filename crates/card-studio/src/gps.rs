//! Geometry for GPS checks and location power-ups, shared by the server and
//! the browser.
//!
//! A fix is a circle, not a point. [`judge`] mirrors the Decision Model's
//! confidence limits: it passes when the fix is inside the radius and precise
//! enough to tell, fails only when even the most favourable reading is outside,
//! and leaves everything between undecided. Power-ups that measure The Box use
//! its **signature**, the position it reports to Hunters, which *Projection*
//! and *Decoy* can move ([`Spoof`]).

use serde::{Deserialize, Serialize};

use crate::decision::CheckOutcome;

/// Mean Earth radius, in metres.
const EARTH_RADIUS_M: f64 = 6_371_008.8;

/// A position with its uncertainty, in metres.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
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

impl Position {
    /// Whether this is a real place on Earth with a usable accuracy.
    pub fn is_valid(self) -> bool {
        (-90.0..=90.0).contains(&self.lat)
            && (-180.0..=180.0).contains(&self.lon)
            && self.accuracy_m.is_finite()
            && self.accuracy_m >= 0.0
    }
}

/// The initial bearing from `from` to `to`, in degrees clockwise from true
/// north, in `[0, 360)`.
pub fn bearing_deg(from: Position, to: Position) -> f64 {
    let (lat1, lat2) = (from.lat.to_radians(), to.lat.to_radians());
    let dlon = (to.lon - from.lon).to_radians();
    let y = dlon.sin() * lat2.cos();
    let x = lat1.cos() * lat2.sin() - lat1.sin() * lat2.cos() * dlon.cos();
    normalise_deg(y.atan2(x).to_degrees())
}

/// The point `distance_m` from `from` along `bearing_deg`, as uncertain as `from`.
pub fn destination(from: Position, bearing_deg: f64, distance_m: f64) -> Position {
    let angle = distance_m / EARTH_RADIUS_M;
    let bearing = bearing_deg.to_radians();
    let lat1 = from.lat.to_radians();
    let lon1 = from.lon.to_radians();
    let lat2 = (lat1.sin() * angle.cos() + lat1.cos() * angle.sin() * bearing.cos())
        .clamp(-1.0, 1.0)
        .asin();
    let lon2 = lon1
        + (bearing.sin() * angle.sin() * lat1.cos()).atan2(angle.cos() - lat1.sin() * lat2.sin());
    Position {
        lat: lat2.to_degrees(),
        lon: (lon2.to_degrees() + 540.0).rem_euclid(360.0) - 180.0,
        accuracy_m: from.accuracy_m,
    }
}

/// The nearest of the eight compass points: `N`, `NE`, `E` and so on.
pub fn compass_point(bearing_deg: f64) -> &'static str {
    const POINTS: [&str; 8] = ["N", "NE", "E", "SE", "S", "SW", "W", "NW"];
    POINTS[((normalise_deg(bearing_deg) + 22.5) / 45.0) as usize % 8]
}

fn normalise_deg(deg: f64) -> f64 {
    let deg = deg.rem_euclid(360.0);
    if deg >= 360.0 {
        0.0
    } else {
        deg
    }
}

/// Walking pace, the speed a *Decoy* travels at unless its card says otherwise.
pub const WALKING_MPS: f64 = 1.4;

/// A Hunted power-up that moves The Box's signature away from The Box.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Spoof {
    /// *Projection*: the signature stays `distance_m` from The Box along
    /// `bearing_deg`, wherever The Box goes.
    Projection { bearing_deg: f64, distance_m: f64 },
    /// *Decoy*: the signature leaves `origin` along `bearing_deg` at
    /// `speed_mps` and stops after `distance_m`.
    Decoy {
        origin: Position,
        bearing_deg: f64,
        distance_m: f64,
        speed_mps: f64,
    },
}

impl Spoof {
    /// The signature The Box reports from `real` after `running_secs` of the
    /// effect's own (pause-aware) running time.
    pub fn signature(&self, real: Position, running_secs: i64) -> Position {
        match *self {
            Self::Projection {
                bearing_deg,
                distance_m,
            } => destination(real, bearing_deg, distance_m.max(0.0)),
            Self::Decoy {
                origin,
                bearing_deg,
                distance_m,
                speed_mps,
            } => {
                let travelled = running_secs.max(0) as f64 * speed_mps.max(0.0);
                destination(origin, bearing_deg, travelled.min(distance_m.max(0.0)))
            }
        }
    }
}

/// A *Thermometer* reading against the previous one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Temperature {
    /// Closer to the signature than last time.
    Hotter,
    Colder,
    /// Too small a change for the fixes to tell apart.
    Same,
}

/// Compare two distances to the signature. A change smaller than the fixes'
/// accuracy (and never less than 5 m) is too small to call.
pub fn temperature(previous_m: f64, current_m: f64, accuracy_m: f64) -> Temperature {
    let change = current_m - previous_m;
    let doubt = accuracy_m.max(5.0);
    if change < -doubt {
        Temperature::Hotter
    } else if change > doubt {
        Temperature::Colder
    } else {
        Temperature::Same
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

    #[test]
    fn bearings_and_destinations_agree() {
        for bearing in [0.0, 45.0, 90.0, 135.0, 180.0, 225.0, 270.0, 315.0] {
            let there = destination(LAGOON, bearing, 500.0);
            assert!((distance_m(LAGOON, there) - 500.0).abs() < 0.5);
            let back = bearing_deg(LAGOON, there);
            let off = (back - bearing + 540.0).rem_euclid(360.0) - 180.0;
            assert!(off.abs() < 0.5, "{bearing} came back as {back}");
        }
        // Longitude wraps at the antimeridian.
        let edge = Position {
            lat: 0.0,
            lon: 179.999,
            accuracy_m: 0.0,
        };
        assert!(destination(edge, 90.0, 500.0).lon < -179.9);
        assert!((bearing_deg(LAGOON, at(-100.0, 0.0)) - 180.0).abs() < 0.01);
    }

    #[test]
    fn compass_points_split_at_the_halfway_marks() {
        let points = [
            (0.0, "N"),
            (22.4, "N"),
            (22.5, "NE"),
            (90.0, "E"),
            (180.0, "S"),
            (270.0, "W"),
            (337.6, "N"),
            (359.9, "N"),
            (-90.0, "W"),
        ];
        for (deg, point) in points {
            assert_eq!(compass_point(deg), point, "{deg}");
        }
    }

    #[test]
    fn projection_follows_the_box_and_a_decoy_walks_then_stops() {
        let projection = Spoof::Projection {
            bearing_deg: 90.0,
            distance_m: 300.0,
        };
        let moved = at(200.0, 8.0);
        let shown = projection.signature(moved, 0);
        assert!((distance_m(moved, shown) - 300.0).abs() < 0.5);
        assert_eq!(shown.accuracy_m, 8.0);

        let decoy = Spoof::Decoy {
            origin: LAGOON,
            bearing_deg: 180.0,
            distance_m: 100.0,
            speed_mps: 2.0,
        };
        // The Box's own position no longer matters.
        assert!(distance_m(LAGOON, decoy.signature(moved, 0)) < 0.1);
        assert!((distance_m(LAGOON, decoy.signature(moved, 30)) - 60.0).abs() < 0.5);
        assert!((distance_m(LAGOON, decoy.signature(moved, 600)) - 100.0).abs() < 0.5);
    }

    #[test]
    fn small_changes_read_the_same() {
        use Temperature::*;
        assert_eq!(temperature(400.0, 300.0, 10.0), Hotter);
        assert_eq!(temperature(300.0, 400.0, 10.0), Colder);
        assert_eq!(temperature(300.0, 292.0, 10.0), Same);
        // Never finer than 5 m, however precise the fixes claim to be.
        assert_eq!(temperature(300.0, 296.0, 0.0), Same);
        assert_eq!(temperature(300.0, 294.0, 0.0), Hotter);
    }

    #[test]
    fn positions_off_the_globe_are_invalid() {
        assert!(LAGOON.is_valid());
        assert!(!Position { lat: 91.0, ..LAGOON }.is_valid());
        assert!(!Position { lon: f64::NAN, ..LAGOON }.is_valid());
        assert!(!Position { accuracy_m: -1.0, ..LAGOON }.is_valid());
    }
}
