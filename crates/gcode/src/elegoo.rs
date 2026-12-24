//! Duration of the filament change that Elegoo's firmware runs on its own.

use crate::words::Words;

/// Whether the printer changes filament with `M6211`, which includes loading and unloading.
pub(crate) fn changes_filament_itself(model: &str) -> bool {
    Generation::of(model).is_some()
}

enum Generation {
    One,
    Two,
}

impl Generation {
    fn of(model: &str) -> Option<Self> {
        let is = |names: [&str; 2]| names.iter().any(|n| model.eq_ignore_ascii_case(n));
        if is(["Elegoo Centauri Carbon", "Elegoo Centauri"]) {
            Some(Self::One)
        } else if is(["Elegoo Centauri Carbon 2", "Elegoo Centauri 2"]) {
            Some(Self::Two)
        } else {
            None
        }
    }
}

/// Seconds for `length` mm at `feedrate` mm/min.
fn extrusion(length: f64, feedrate: f64) -> f64 {
    if length > 0.0 && feedrate > 0.0 { length / feedrate * 60.0 } else { 0.0 }
}

/// Seconds that `M6211` takes when flushing `length` mm, with the nozzle at `at` in mm.
///
/// Orca: ElegooGCodeProcessorHelper.cpp::estimate_M6211_time
pub(crate) fn filament_change_time(model: &str, words: &Words, length: f64, at: [f64; 2]) -> f64 {
    let param = |letter, default: f64, min, max| f64::clamp(words.get(letter).unwrap_or(default), min, max);
    let length = length.clamp(10.0, 1000.0);
    match Generation::of(model) {
        None => 0.0,
        Some(Generation::One) => {
            const SEGMENT: f64 = 73.0;
            let pause = param(b'P', 5000.0, 0.0, 20_000.0) * 0.001 + 2.8;
            let travel = ((at[0] - 256.0).abs() + at[1].abs()) / 5000.0 * 60.0;
            let full = (length / SEGMENT).floor();
            let rest = length - full * SEGMENT;
            let full_time = extrusion(65.0, 500.0) + extrusion(12.0, 400.0) + pause;
            let rest_time =
                if rest > 0.0 { extrusion(rest, 500.0) + extrusion(2.0, 400.0) + pause } else { 0.0 };
            18.2 + travel + full * full_time + rest_time
        }
        Some(Generation::Two) => {
            // The old filament is flushed out first.
            const OLD: f64 = 15.0;
            const TAIL: f64 = 10.0;
            const COOLING_RATE: f64 = 1.36;
            let single = param(b'K', 75.0, 10.0, 300.0);
            let old_feedrate = param(b'M', 300.0, 10.0, 600.0);
            let feedrate = param(b'N', 300.0, 10.0, 600.0);
            let pause = param(b'P', 3000.0, 0.0, 20_000.0) * 0.001 + 5.0;
            let flush = |feedrate| {
                extrusion(single - TAIL.min(single), feedrate) + extrusion(TAIL.min(single), 400.0)
            };
            let retract = |length| extrusion(length, 1800.0);
            let times = ((length - OLD).max(0.0) / single).ceil().max(1.0);
            let new_temperature = words.get(b'S').unwrap_or(0.0);
            let flush_temperature = param(b'R', new_temperature + 20.0, 185.0, 350.0);
            let cooling = (flush_temperature - param(b'S', 250.0, 185.0, 350.0)).max(0.0) / COOLING_RATE;
            31.0 + extrusion(OLD.min(length), old_feedrate)
                + (times - 1.0) * (flush(feedrate) + retract(6.0) + pause)
                + flush(feedrate * 0.8)
                + retract(4.0)
                + pause
                + cooling
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_follow_the_firmware() {
        let time = |model, args: &str| filament_change_time(model, &Words::parse(args), 100.0, [256.0, 0.0]);
        // 18.2 s, one full segment of 9.6 + 7.8 s, and 27 mm at 500 mm/min
        let one = 18.2 + 65.0 / 500.0 * 60.0 + 12.0 / 400.0 * 60.0 + 7.8 + 27.0 / 500.0 * 60.0 + 0.3 + 7.8;
        assert!((time("Elegoo Centauri Carbon", "") - one).abs() < 1e-9);
        // 85 mm in two flushes of 75 mm
        let two = 31.0 + 3.0 + (13.0 + 1.5 + 0.2 + 8.0) + (65.0 / 240.0 * 60.0 + 1.5 + 4.0 / 30.0 + 8.0);
        assert!((time("elegoo centauri 2", "S250 R200") - two).abs() < 1e-9);
        assert_eq!(time("Prusa MK4", ""), 0.0);
    }
}
