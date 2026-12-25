//! Geometry for GPS checks and location power-ups, shared by the server and
//! the browser.
//!
//! A fix is a circle, not a point. [`judge`] mirrors the Decision Model's
//! confidence limits: it passes when the fix is inside the radius and precise
//! enough to tell, fails only when even the most favourable reading is outside,
//! and leaves everything between undecided. Power-ups that measure The Box use
//! its **signature**, the position it reports to Hunters, which *Projection*
//! and *Decoy* can move ([`Spoof`]).

use rand::Rng;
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

    /// Parse a `"lat,lon"` coordinate pair (such as from a `location` play input).
    pub fn parse_lat_lon(raw: &str) -> Option<Self> {
        let (lat, lon) = raw.trim().split_once(',')?;
        let pos = Self {
            lat: lat.trim().parse().ok()?,
            lon: lon.trim().parse().ok()?,
            accuracy_m: 0.0,
        };
        pos.is_valid().then_some(pos)
    }

    /// Format as `"lat,lon"` to 6 decimal places (~11 cm).
    pub fn format_lat_lon(self) -> String {
        format!("{:.6},{:.6}", self.lat, self.lon)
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

/// How far to turn from facing `heading` to face `bearing`, in degrees from
/// -180 to 180: right is positive.
pub fn turn_deg(heading: f64, bearing: f64) -> f64 {
    let turn = normalise_deg(bearing - heading);
    if turn > 180.0 {
        turn - 360.0
    } else {
        turn
    }
}

/// Close enough to call facing it, given how much a phone's compass wavers.
pub const FACING_DEG: f64 = 10.0;

/// A [`turn_deg`] in words, to the nearest five degrees.
pub fn turn_text(turn: f64) -> String {
    let deg = (turn.abs() / 5.0).round() * 5.0;
    if turn.abs() <= FACING_DEG {
        "Straight ahead".to_string()
    } else if deg >= 170.0 {
        "Behind you".to_string()
    } else {
        format!("Turn {} {deg:.0}°", if turn > 0.0 { "right" } else { "left" })
    }
}

/// Part of the way (`share`, up to 1) from the heading shown to a new one,
/// the short way round. The result isn't wrapped to 360, so a dial drawn from
/// it never spins the long way past north.
pub fn follow_heading(shown: Option<f64>, next: f64, share: f64) -> f64 {
    match shown {
        Some(shown) => shown + turn_deg(shown, next) * share,
        None => next,
    }
}

/// Where a phone points, in degrees from the north its angles are measured
/// against. `alpha`, `beta` and `gamma` are a `deviceorientation` event's, and
/// `screen` how far the page is turned from the phone's natural way up.
///
/// It's the way the top of the page points while the phone lies flat, and the
/// way its back camera looks while it's upright. In between the two agree, so
/// the heading holds still as the phone is tipped up.
pub fn device_heading_deg(alpha: f64, beta: f64, gamma: f64, screen: f64) -> f64 {
    let (sa, ca) = alpha.to_radians().sin_cos();
    let (sb, cb) = beta.to_radians().sin_cos();
    let (sg, cg) = gamma.to_radians().sin_cos();
    // The phone's right, top and front, as (east, north).
    let right = (ca * cg - sa * sb * sg, sa * cg + ca * sb * sg);
    let top = (-sa * cb, ca * cb);
    let front = (ca * sg + sa * sb * cg, sa * sg - ca * sb * cg);
    let (ss, cs) = screen.to_radians().sin_cos();
    let east = right.0 * ss + top.0 * cs - front.0;
    let north = right.1 * ss + top.1 * cs - front.1;
    normalise_deg(east.atan2(north).to_degrees())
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

/// How warm a *Thermometer* reads, coldest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Heat {
    ReallyCold,
    Cold,
    Lukewarm,
    Warm,
    Hot,
    ReallyHot,
    Burning,
    OnFire,
}

impl Heat {
    pub const ALL: [Self; 8] = [
        Self::ReallyCold,
        Self::Cold,
        Self::Lukewarm,
        Self::Warm,
        Self::Hot,
        Self::ReallyHot,
        Self::Burning,
        Self::OnFire,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::ReallyCold => "Really cold",
            Self::Cold => "Cold",
            Self::Lukewarm => "Lukewarm",
            Self::Warm => "Warm",
            Self::Hot => "Hot",
            Self::ReallyHot => "Really hot",
            Self::Burning => "Burning",
            Self::OnFire => "You're on fire",
        }
    }
}

/// The distances a *Thermometer*'s levels are spread between. Each level in
/// between ends the same fraction closer than the one before, so the words
/// change more often as you close in.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HeatScale {
    /// On fire at this distance or nearer.
    pub hottest_m: f64,
    /// Really cold beyond this one.
    pub coldest_m: f64,
    /// How much further or nearer both can be on any one card, in percent, so
    /// a level doesn't give away an exact distance. See [`HeatScale::rolled`].
    pub vary_pct: u8,
}

impl Default for HeatScale {
    fn default() -> Self {
        Self { hottest_m: 40.0, coldest_m: 2000.0, vary_pct: 50 }
    }
}

impl HeatScale {
    pub fn is_valid(self) -> bool {
        self.coldest_m.is_finite() && self.hottest_m > 0.0 && self.hottest_m < self.coldest_m && self.vary_pct <= 100
    }

    /// The scale for one card, to keep for all its readings. Both ends move
    /// by the same share, up to `vary_pct`, so the levels stay in step.
    pub fn rolled(self, rng: &mut impl Rng) -> Self {
        let most = 1.0 + f64::from(self.vary_pct) / 100.0;
        let stretch = most.powf(rng.random_range(-1.0..=1.0));
        Self {
            hottest_m: self.hottest_m * stretch,
            coldest_m: self.coldest_m * stretch,
            vary_pct: 0,
        }
    }

    pub fn heat(self, distance_m: f64) -> Heat {
        let edges = Heat::ALL.len() - 1;
        let ratio = self.coldest_m / self.hottest_m;
        // The furthest each level reaches, hottest first.
        let reaches = |i: usize| self.hottest_m * ratio.powf(i as f64 / (edges - 1) as f64);
        let level = (0..edges).find(|&i| distance_m <= reaches(i)).unwrap_or(edges);
        Heat::ALL[edges - level]
    }
}

/// A *Thermometer* reading against the one before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeatChange {
    /// Closer to the signature than last time.
    Warmer,
    Colder,
    /// Too small a change for the fixes to tell apart.
    Same,
}

impl HeatChange {
    /// Compare two distances to the signature. A change smaller than the
    /// fixes' accuracy (and never less than 5 m) is too small to call.
    pub fn between(previous_m: f64, current_m: f64, accuracy_m: f64) -> Self {
        let change = current_m - previous_m;
        let doubt = accuracy_m.max(5.0);
        if change < -doubt {
            Self::Warmer
        } else if change > doubt {
            Self::Colder
        } else {
            Self::Same
        }
    }

    pub fn than_last(self) -> &'static str {
        match self {
            Self::Warmer => "warmer than the last one",
            Self::Colder => "colder than the last one",
            Self::Same => "about the same as the last one",
        }
    }
}

/// A corner of an outline on the map, `[lon, lat]` in GeoJSON's order.
pub type LonLat = [f64; 2];

/// A circle on the ground as an outline.
pub fn circle_outline(centre: Position, radius_m: f64) -> Vec<LonLat> {
    (0..48)
        .map(|i| {
            let p = destination(centre, f64::from(i) * 7.5, radius_m);
            [p.lon, p.lat]
        })
        .collect()
}

/// The most corners a sector's outline may have.
pub const MAX_OUTLINE_CORNERS: usize = 500;

/// The smallest area a sector may cover, in square metres: anything smaller
/// is a slip of the finger.
pub const MIN_SECTOR_AREA_M2: f64 = 100.0;

/// Tidy a drawn outline into an open ring (corners to the centimetre, no
/// repeated closing corner, no repeated neighbours), or say why it can't be a
/// sector: too few or too many corners, a corner off the map, across the
/// 180° meridian, too small, or edges that cross.
pub fn tidy_outline(corners: &[LonLat]) -> Result<Vec<LonLat>, &'static str> {
    // Seven decimal places of a degree is about a centimetre. The map editor
    // refuses corners with more than nine.
    let round = |v: f64| (v * 1e7).round() / 1e7;
    let mut ring: Vec<LonLat> = Vec::with_capacity(corners.len());
    for &p in corners {
        let on_map = p.iter().all(|v| v.is_finite())
            && (-180.0..=180.0).contains(&p[0])
            && (-90.0..=90.0).contains(&p[1]);
        if !on_map {
            return Err("A corner is off the map");
        }
        let p = [round(p[0]), round(p[1])];
        if ring.last() != Some(&p) {
            ring.push(p);
        }
    }
    while ring.len() > 1 && ring.first() == ring.last() {
        ring.pop();
    }
    if ring.len() < 3 {
        return Err("A sector needs at least three corners");
    }
    if ring.len() > MAX_OUTLINE_CORNERS {
        return Err("A sector can have at most 500 corners");
    }
    // Longitude jumps from 180° to -180° there, so an edge across it would
    // go the long way round the world instead.
    if ring.iter().zip(ring.iter().cycle().skip(1)).any(|(a, b)| (a[0] - b[0]).abs() > 180.0) {
        return Err("A sector can't cross the 180° meridian");
    }
    if self_crossing(&ring) {
        return Err("A sector's edges can't cross each other");
    }
    if outline_area_m2(&ring) < MIN_SECTOR_AREA_M2 {
        return Err("That sector is too small");
    }
    Ok(ring)
}

/// Whether `at` lies inside the ring. A point exactly on an edge may count
/// either way. The ring is treated as flat, which is exact enough across a town.
pub fn outline_contains(ring: &[LonLat], at: Position) -> bool {
    let (x, y) = (at.lon, at.lat);
    let mut inside = false;
    let mut j = ring.len().wrapping_sub(1);
    for (i, a) in ring.iter().enumerate() {
        let b = ring[j];
        if (a[1] > y) != (b[1] > y) && x < (b[0] - a[0]) * (y - a[1]) / (b[1] - a[1]) + a[0] {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// The south-west and north-east corners of a box around every outline.
pub fn outline_bounds<'a>(rings: impl IntoIterator<Item = &'a [LonLat]>) -> Option<[LonLat; 2]> {
    rings.into_iter().flatten().fold(None, |bounds, p| {
        let [lo, hi] = bounds.unwrap_or([*p, *p]);
        Some([[lo[0].min(p[0]), lo[1].min(p[1])], [hi[0].max(p[0]), hi[1].max(p[1])]])
    })
}

/// The ring's area in square metres, measured flat around its middle latitude.
fn outline_area_m2(ring: &[LonLat]) -> f64 {
    let mid = ring.iter().map(|p| p[1]).sum::<f64>() / ring.len() as f64;
    let (kx, ky) = (EARTH_RADIUS_M.to_radians() * mid.to_radians().cos(), EARTH_RADIUS_M.to_radians());
    let twice: f64 = ring
        .iter()
        .zip(ring.iter().cycle().skip(1))
        .map(|(a, b)| a[0] * kx * b[1] * ky - b[0] * kx * a[1] * ky)
        .sum();
    twice.abs() / 2.0
}

/// Whether any two edges of the ring cross, touch or fold back on each other.
fn self_crossing(ring: &[LonLat]) -> bool {
    let n = ring.len();
    let edge = |i: usize| (ring[i], ring[(i + 1) % n]);
    (0..n).any(|i| {
        let (a, b) = edge(i);
        // The next edge shares a corner: it only crosses by doubling back.
        let (_, c) = edge((i + 1) % n);
        let doubles_back = turn(a, b, c) == 0.0 && (b[0] - a[0]) * (c[0] - b[0]) + (b[1] - a[1]) * (c[1] - b[1]) < 0.0;
        doubles_back
            || (i + 2..n)
                .filter(|&j| !(i == 0 && j == n - 1))
                .any(|j| {
                    let (c, d) = edge(j);
                    segments_meet(a, b, c, d)
                })
    })
}

/// Which side of `a`→`b` the point `c` is on: positive for left, zero on the line.
fn turn(a: LonLat, b: LonLat, c: LonLat) -> f64 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

/// Whether segments `a`–`b` and `c`–`d` share any point.
fn segments_meet(a: LonLat, b: LonLat, c: LonLat, d: LonLat) -> bool {
    let within = |p: LonLat, q: LonLat, r: LonLat| {
        r[0] >= p[0].min(q[0]) && r[0] <= p[0].max(q[0]) && r[1] >= p[1].min(q[1]) && r[1] <= p[1].max(q[1])
    };
    let (d1, d2, d3, d4) = (turn(c, d, a), turn(c, d, b), turn(a, b, c), turn(a, b, d));
    if ((d1 > 0.0 && d2 < 0.0) || (d1 < 0.0 && d2 > 0.0)) && ((d3 > 0.0 && d4 < 0.0) || (d3 < 0.0 && d4 > 0.0)) {
        return true;
    }
    (d1 == 0.0 && within(c, d, a))
        || (d2 == 0.0 && within(c, d, b))
        || (d3 == 0.0 && within(a, b, c))
        || (d4 == 0.0 && within(a, b, d))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::{rngs::StdRng, SeedableRng};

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
        use HeatChange::*;
        assert_eq!(HeatChange::between(400.0, 300.0, 10.0), Warmer);
        assert_eq!(HeatChange::between(300.0, 400.0, 10.0), Colder);
        assert_eq!(HeatChange::between(300.0, 292.0, 10.0), Same);
        // Never finer than 5 m, however precise the fixes claim to be.
        assert_eq!(HeatChange::between(300.0, 296.0, 0.0), Same);
        assert_eq!(HeatChange::between(300.0, 294.0, 0.0), Warmer);
    }

    #[test]
    fn it_gets_hotter_all_the_way_in() {
        let scale = HeatScale::default();
        let levels = [5000.0, 1500.0, 800.0, 400.0, 200.0, 100.0, 60.0, 10.0].map(|m| scale.heat(m));
        assert_eq!(levels, Heat::ALL);
        assert!(Heat::ALL.is_sorted());
        // The ends are the card's own distances.
        assert_eq!((scale.heat(40.0), scale.heat(41.0)), (Heat::OnFire, Heat::Burning));
        assert_eq!((scale.heat(1999.0), scale.heat(2001.0)), (Heat::Cold, Heat::ReallyCold));
        let small = HeatScale { hottest_m: 10.0, coldest_m: 200.0, vary_pct: 0 };
        assert_eq!((small.heat(9.0), small.heat(40.0), small.heat(300.0)), (Heat::OnFire, Heat::Hot, Heat::ReallyCold));
    }

    #[test]
    fn each_card_rolls_a_scale_of_its_own() {
        let mut rng = StdRng::seed_from_u64(7);
        let card = HeatScale::default();
        let rolled: Vec<HeatScale> = (0..500).map(|_| card.rolled(&mut rng)).collect();
        for scale in &rolled {
            assert!((40.0 / 1.5..=40.0 * 1.5).contains(&scale.hottest_m), "{scale:?}");
            assert!((scale.coldest_m / scale.hottest_m - 50.0).abs() < 1e-6 && scale.is_valid());
        }
        // It goes both ways, and the same spot reads differently between cards.
        assert!(rolled.iter().any(|s| s.hottest_m < 30.0) && rolled.iter().any(|s| s.hottest_m > 55.0));
        let at_200: std::collections::HashSet<_> = rolled.iter().map(|s| s.heat(200.0).label()).collect();
        assert!(at_200.len() > 1, "{at_200:?}");
        let fixed = HeatScale { vary_pct: 0, ..card };
        assert_eq!(fixed.rolled(&mut rng), fixed);
    }

    #[test]
    fn positions_off_the_globe_are_invalid() {
        assert!(LAGOON.is_valid());
        assert!(!Position { lat: 91.0, ..LAGOON }.is_valid());
        assert!(!Position { lon: f64::NAN, ..LAGOON }.is_valid());
        assert!(!Position { accuracy_m: -1.0, ..LAGOON }.is_valid());
    }

    /// A square about `side_m` across, its south-west corner at the lagoon.
    fn square(side_m: f64) -> Vec<LonLat> {
        let d = side_m / 111_195.0;
        let (x, y) = (LAGOON.lon, LAGOON.lat);
        vec![[x, y], [x + d, y], [x + d, y + d], [x, y + d]]
    }

    #[test]
    fn outlines_are_tidied_into_open_rings() {
        let mut drawn = square(200.0);
        drawn.insert(1, drawn[0]);
        drawn.push(drawn[0]);
        assert_eq!(tidy_outline(&drawn), tidy_outline(&square(200.0)));
        let tidied = tidy_outline(&drawn).unwrap();
        assert_eq!(tidied.len(), 4);
        // To the centimetre, so a float's noise never reaches the map.
        let noisy: Vec<LonLat> = square(200.0).iter().map(|p| [p[0] + 1e-12, p[1] - 3e-13]).collect();
        assert_eq!(tidy_outline(&noisy), Ok(tidied.clone()));
        assert!(tidied.iter().flatten().all(|v| (v * 1e7 - (v * 1e7).round()).abs() < 1e-6));
    }

    #[test]
    fn outlines_that_cannot_be_sectors_are_refused() {
        let s = square(200.0);
        assert_eq!(tidy_outline(&s[..2]), Err("A sector needs at least three corners"));
        assert_eq!(tidy_outline(&square(5.0)), Err("That sector is too small"));
        let bowtie = vec![s[0], s[2], s[1], s[3]];
        assert_eq!(tidy_outline(&bowtie), Err("A sector's edges can't cross each other"));
        let spike = vec![s[0], s[1], [s[1][0] + 0.001, s[1][1]], s[1], s[2], s[3]];
        assert_eq!(tidy_outline(&spike), Err("A sector's edges can't cross each other"));
        let mut off = s.clone();
        off[2] = [181.0, 0.0];
        assert_eq!(tidy_outline(&off), Err("A corner is off the map"));
        off[2] = [f64::NAN, 0.0];
        assert_eq!(tidy_outline(&off), Err("A corner is off the map"));
        let dateline = vec![[179.99, 0.0], [-179.99, 0.0], [-179.99, 0.01], [179.99, 0.01]];
        assert_eq!(tidy_outline(&dateline), Err("A sector can't cross the 180° meridian"));
    }

    #[test]
    fn outlines_hold_the_points_inside_them() {
        let s = tidy_outline(&square(200.0)).unwrap();
        let east = |m: f64| Position {
            lon: LAGOON.lon + m / 111_195.0 / LAGOON.lat.to_radians().cos(),
            ..LAGOON
        };
        assert!(outline_contains(&s, at(100.0, 0.0)));
        assert!(!outline_contains(&s, at(300.0, 0.0)));
        assert!(!outline_contains(&s, at(-10.0, 0.0)));
        // An L-shape: the notch is outside.
        let d = 100.0 / 111_195.0;
        let (x, y) = (LAGOON.lon, LAGOON.lat);
        let ell = [[x, y], [x + 2.0 * d, y], [x + 2.0 * d, y + d], [x + d, y + d], [x + d, y + 2.0 * d], [x, y + 2.0 * d]];
        assert!(outline_contains(&ell, Position { lat: y + 0.5 * d, lon: x + 1.5 * d, ..LAGOON }));
        assert!(!outline_contains(&ell, Position { lat: y + 1.5 * d, lon: x + 1.5 * d, ..LAGOON }));
        assert!(!outline_contains(&s, east(-1.0)));
    }

    #[test]
    fn bounds_cover_every_outline() {
        let a = square(100.0);
        let b: Vec<LonLat> = square(100.0).iter().map(|p| [p[0] - 0.01, p[1] + 0.02]).collect();
        let [lo, hi] = outline_bounds([a.as_slice(), b.as_slice()]).unwrap();
        assert_eq!(lo, [LAGOON.lon - 0.01, LAGOON.lat]);
        assert!((hi[0] - a[1][0]).abs() < 1e-12 && (hi[1] - b[2][1]).abs() < 1e-12);
        assert_eq!(outline_bounds(std::iter::empty()), None);
    }

    #[test]
    fn a_turn_takes_the_short_way_round() {
        assert_eq!(turn_deg(350.0, 10.0), 20.0);
        assert_eq!(turn_deg(10.0, 350.0), -20.0);
        assert_eq!(turn_deg(0.0, 180.0), 180.0);
        // An unwrapped heading works too.
        assert_eq!(turn_deg(730.0, 0.0), -10.0);
        assert_eq!(turn_text(-42.0), "Turn left 40°");
        assert_eq!(turn_text(88.0), "Turn right 90°");
        assert_eq!(turn_text(9.0), "Straight ahead");
        assert_eq!(turn_text(-175.0), "Behind you");
        // Following 350° to 10° goes on past 360 instead of back round.
        assert_eq!(follow_heading(None, 350.0, 0.5), 350.0);
        assert_eq!(follow_heading(Some(350.0), 10.0, 0.5), 360.0);
    }

    #[test]
    fn a_phone_s_heading_holds_as_it_is_tipped_up() {
        let near = |a: f64, b: f64| turn_deg(a, b).abs() < 0.01;
        // Alpha counts anticlockwise, so facing east is 270.
        for beta in [0.0, 30.0, 60.0, 90.0, 120.0] {
            assert!(near(device_heading_deg(270.0, beta, 0.0, 0.0), 90.0), "{beta}");
            assert!(near(device_heading_deg(0.0, beta, 0.0, 0.0), 0.0), "{beta}");
        }
        // Flat, its top still north: the page turned on its side points along
        // the phone's right edge.
        assert!(near(device_heading_deg(0.0, 0.0, 0.0, 90.0), 90.0));
        assert!(near(device_heading_deg(0.0, 0.0, 0.0, 270.0), 270.0));
        // Upright on its side, looking north: the phone's right edge is up.
        assert!(near(device_heading_deg(90.0, 0.0, -90.0, 90.0), 0.0));
    }
}
