//! Lengths of time as people read and type them. The game stores seconds.

/// `m:ss`, or `h:mm:ss` from an hour.
pub fn format_duration(total_secs: i64) -> String {
    let s = total_secs.max(0);
    let (hours, mins, secs) = (s / 3600, (s % 3600) / 60, s % 60);
    if hours > 0 {
        format!("{hours}:{mins:02}:{secs:02}")
    } else {
        format!("{mins:02}:{secs:02}")
    }
}

/// Reads "5" as five minutes, "1.5" as a minute and a half, and "1:30" as
/// minutes and seconds. Never negative: phone keypads have no minus sign, so
/// the buttons beside a field say which way the time goes.
pub fn parse_minutes(text: &str) -> Option<i64> {
    let text = text.trim();
    let secs = match text.split_once(':') {
        Some((m, s)) => {
            let s: i64 = s.parse().ok().filter(|s| (0..60).contains(s))?;
            m.parse::<i64>().ok()?.checked_mul(60)?.checked_add(s)?
        }
        None => {
            let minutes: f64 = text.parse().ok().filter(|m: &f64| m.is_finite())?;
            (minutes * 60.0).round() as i64
        }
    };
    (secs >= 0).then_some(secs)
}

/// What a minutes field starts with: "5", or "1:30" when it isn't whole.
/// `parse_minutes` reads it back.
pub fn minutes_field(secs: i64) -> String {
    match (secs / 60, secs % 60) {
        (m, 0) => m.to_string(),
        (m, s) => format!("{m}:{s:02}"),
    }
}

/// "5 min", "45 s", "1 min 30 s": a set length, rather than a running clock.
pub fn short(secs: i64) -> String {
    match (secs.max(0) / 60, secs.max(0) % 60) {
        (0, s) => format!("{s} s"),
        (m, 0) => format!("{m} min"),
        (m, s) => format!("{m} min {s} s"),
    }
}

/// How long ago something happened.
pub fn ago(secs: i64) -> String {
    match secs {
        ..10 => "just now".to_string(),
        10..60 => format!("{secs} s ago"),
        60..3600 => format!("{} min ago", secs / 60),
        _ => format!("{} h {} min ago", secs / 3600, secs % 3600 / 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minutes_read_as_whole_decimal_or_clock() {
        assert_eq!(parse_minutes("5"), Some(300));
        assert_eq!(parse_minutes(" 1.5 "), Some(90));
        assert_eq!(parse_minutes("1:30"), Some(90));
        assert_eq!(parse_minutes("0:45"), Some(45));
        assert_eq!(parse_minutes("0"), Some(0));
        for bad in ["", "-2", "1:75", "abc", "1:", "inf"] {
            assert_eq!(parse_minutes(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn a_minutes_field_reads_back_as_it_was() {
        for secs in [0, 45, 60, 90, 605, 3600] {
            assert_eq!(parse_minutes(&minutes_field(secs)), Some(secs));
        }
        assert_eq!(minutes_field(600), "10");
        assert_eq!(minutes_field(90), "1:30");
    }

    #[test]
    fn a_clock_shows_hours_only_from_an_hour() {
        assert_eq!(format_duration(65), "01:05");
        assert_eq!(format_duration(3725), "1:02:05");
    }

    #[test]
    fn set_lengths_read_short() {
        assert_eq!(short(45), "45 s");
        assert_eq!(short(300), "5 min");
        assert_eq!(short(90), "1 min 30 s");
    }
}
