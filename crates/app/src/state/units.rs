//! How quantities are written. There is one way for each, wherever it stands.

use rslicer_ui::expr::shown_length;

/// "9.4 g" and "86 g": weights are guesses, and tenths of many grams say nothing.
pub fn grams(grams: f32) -> String {
    if grams < 9.95 { format!("{grams:.1} g") } else { format!("{grams:.0} g") }
}

/// "1 h 24 min", "3 min", "45 s".
pub fn duration(seconds: f32) -> String {
    let total = seconds.max(0.0).round() as u64;
    let (days, hours, minutes) = (total / 86400, total / 3600 % 24, total / 60 % 60);
    match (days, hours, minutes) {
        (0, 0, 0) => format!("{total} s"),
        (0, 0, m) => format!("{m} min"),
        (0, h, m) => format!("{h} h {m:02} min"),
        (d, h, _) => format!("{d} d {h} h"),
    }
}

/// How the user reads the time of day.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Clock {
    #[default]
    Hours24,
    Hours12,
}

impl Clock {
    /// "18:40" or "6:40 PM".
    pub fn time<Z: chrono::TimeZone>(self, at: &chrono::DateTime<Z>) -> String
    where
        Z::Offset: std::fmt::Display,
    {
        let format = match self {
            Self::Hours24 => "%H:%M",
            Self::Hours12 => "%-I:%M %p",
        };
        at.format(format).to_string()
    }
}

/// "0.20 mm" and "0.125 mm": of layers, whose thickness says how fine they are.
pub fn layer_height(height: f64) -> String {
    format!("{} mm", shown_length(height, 3))
}

/// "12.80 mm": of places and sizes, so that they line up.
pub fn millimeters(length: f64) -> String {
    format!("{length:.2} mm").replace('-', "−")
}

/// "6.70 to 13.40 mm": what a range of heights is called, wherever it is named.
pub fn height_range(from: f64, to: f64) -> String {
    format!("{from:.2} to {to:.2} mm")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layers_have_two_digits_or_all_they_need() {
        assert_eq!([0.2, 0.125, 0.16, 1.0].map(layer_height), ["0.20 mm", "0.125 mm", "0.16 mm", "1 mm"]);
    }

    #[test]
    fn times_are_told_as_the_system_does() {
        let at = |hour| {
            chrono::NaiveDate::from_ymd_opt(2026, 3, 2).unwrap().and_hms_opt(hour, 5, 0).unwrap().and_utc()
        };
        assert_eq!([0, 9, 18].map(|hour| Clock::Hours24.time(&at(hour))), ["00:05", "09:05", "18:05"]);
        assert_eq!([0, 9, 18].map(|hour| Clock::Hours12.time(&at(hour))), ["12:05 AM", "9:05 AM", "6:05 PM"]);
    }

    #[test]
    fn a_minus_is_not_a_hyphen() {
        assert_eq!([12.8, -7.0].map(millimeters), ["12.80 mm", "−7.00 mm"]);
    }

    #[test]
    fn weights_have_as_many_digits_as_mean_something() {
        assert_eq!([0.44, 9.96, 86.3].map(grams), ["0.4 g", "10 g", "86 g"]);
    }

    #[test]
    fn durations_read_naturally() {
        for (seconds, text) in [
            (12.4, "12 s"),
            (200.0, "3 min"),
            (5400.0, "1 h 30 min"),
            (3660.0, "1 h 01 min"),
            (180_000.0, "2 d 2 h"),
        ] {
            assert_eq!(duration(seconds), text);
        }
    }
}
