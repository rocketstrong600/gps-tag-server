//! The gap between magnetic north, which a phone's compass points at, and the
//! true north that bearings on a map are measured from. It's 7° in Cairns,
//! enough to send a team down the wrong street.
use card_studio::gps::Position;
use world_magnetic_model::{
    time::{Date, OffsetDateTime},
    uom::si::{
        angle::degree,
        f32::{Angle, Length},
        length::meter,
    },
    Error, GeomagneticField,
};

/// How far east of true north a compass points at `at`, in degrees; west is
/// negative. The World Magnetic Model covers a few years at a time and the
/// field drifts by a fraction of a degree in each, so once it runs out its
/// last day still does.
pub fn declination_deg(at: Position, now: i64) -> f64 {
    let field = |date: Date| {
        let (lat, lon) = (Angle::new::<degree>(at.lat as f32), Angle::new::<degree>(at.lon as f32));
        GeomagneticField::new(Length::new::<meter>(0.0), lat, lon, date)
    };
    let today = OffsetDateTime::from_unix_timestamp(now).map_or(Date::MAX, OffsetDateTime::date);
    let found = match field(today) {
        Err(Error::DateOutsideOfValidityRange { min_date, max_date }) => field(today.clamp(min_date, max_date)),
        found => found,
    };
    found.map_or(0.0, |f| f64::from(f.declination().get::<degree>()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(lat: f64, lon: f64, now: i64) -> f64 {
        declination_deg(Position { lat, lon, accuracy_m: 5.0 }, now)
    }

    #[test]
    fn a_compass_points_east_of_north_in_cairns_and_west_of_it_in_perth() {
        let now = 1_798_000_000; // December 2026
        assert!((6.0..8.0).contains(&at(-16.92, 145.78, now)), "{}", at(-16.92, 145.78, now));
        assert!((-3.0..-0.5).contains(&at(-31.95, 115.86, now)), "{}", at(-31.95, 115.86, now));
        // Long after the model runs out, its last day still answers.
        assert!((6.0..8.0).contains(&at(-16.92, 145.78, 4_000_000_000)));
        assert_eq!(at(f64::NAN, 0.0, now), 0.0);
    }
}
