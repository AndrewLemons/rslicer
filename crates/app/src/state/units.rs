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

/// "0.20 mm" and "0.125 mm": of layers, whose thickness says how fine they are.
pub fn layer_height(height: f64) -> String {
    format!("{} mm", shown_length(height, 3))
}

/// "12.80 mm": of places and sizes, so that they line up.
pub fn millimeters(length: f64) -> String {
    format!("{length:.2} mm").replace('-', "−")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layers_have_two_digits_or_all_they_need() {
        assert_eq!([0.2, 0.125, 0.16, 1.0].map(layer_height), ["0.20 mm", "0.125 mm", "0.16 mm", "1 mm"]);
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
