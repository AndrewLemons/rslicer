//! Limits for the options whose definition has none on one or both sides.
//!
//! The reference takes any number there. A typo or a file of a stranger can then ask for endless work, more memory than
//! there is, or numbers that do not fit into coordinates. The limits here are far beyond what people use and what
//! manufacturers ship, and only say that a number makes no sense. What is risky for a printer is judged elsewhere.

use crate::option::{Kind, OptionDef};
use crate::value::Value;

/// Lengths on a machine, in mm. Coordinates end at 21 m.
const FAR: f64 = 10_000.0;
/// Names, nozzles, counts and other small numbers.
const COUNT: f64 = 1_000.0;
/// Percentages of a length or a speed.
const PART: f64 = 1_000.0;

fn of_unit(unit: &str) -> (f64, f64) {
    match unit {
        "mm/s" | "mm/s or %" => (0.0, 5_000.0),
        "mm/s²" | "mm/s² or %" => (0.0, 1e6),
        "mm³" | "mm³/s" | "mm²" => (0.0, 10_000.0),
        "s" => (-100_000.0, 100_000.0),
        "%" => (-PART, PART),
        // Lengths, temperatures, counts and numbers of filaments.
        _ => (-COUNT, COUNT),
    }
}

/// The lowest and the highest number that an option takes. `limits` in its definition goes before those of the unit, and can
/// be narrower than `min` and `max`.
pub(crate) fn limits(def: &OptionDef) -> (f64, f64) {
    let is_place = matches!(def.kind, Kind::Point | Kind::Points);
    let usual = || if is_place { (-FAR, FAR) } else { of_unit(def.unit) };
    let (low, high) = match def.own_limits {
        Some((low, high)) => {
            (def.min.map_or(low, |min| min.max(low)), def.max.map_or(high, |max| max.min(high)))
        }
        None => {
            let (low, high) = usual();
            (def.min.unwrap_or(low), def.max.unwrap_or(high))
        }
    };
    // Lists of this kind have a lower limit for speeds, but use zero for `automatic`.
    let has_automatic = matches!((def.kind, def.is_list), (Kind::FloatOrPercent, true));
    (if has_automatic { low.min(0.0) } else { low }, high)
}

/// The limits of an option if a number of a value is outside of them and not known to be a misprint.
pub(crate) fn senseless(
    def: &OptionDef,
    value: &Value,
    is_misprint: impl Fn(f64) -> bool,
) -> Option<(f64, f64)> {
    let (low, high) = limits(def);
    // Rounding must not make a limit itself wrong.
    let noise = |limit: f64| if limit == 0.0 { 0.0 } else { 1e-4 };
    let fits = |v: f64| v >= low - noise(low) && v <= high + noise(high);
    let mut is_senseless = false;
    visit(value, |v, is_part| {
        let is_fine = fits(v) && (!is_part || v.abs() <= PART || def.max.is_some());
        is_senseless |= !is_fine && !is_misprint(v);
    });
    is_senseless.then_some((low, high))
}

/// Visits all numbers of a value, with whether they are percentages.
fn visit(value: &Value, mut each: impl FnMut(f64, bool)) {
    match value {
        Value::Int(v) => each((*v).into(), false),
        Value::Float(v) => each(*v, false),
        Value::Percent(v) => each(v.0, true),
        Value::FloatOrPercent(v) => each(v.number(), v.is_percent()),
        Value::Ints(list) => list.iter().flatten().for_each(|v| each((*v).into(), false)),
        Value::Floats(list) => list.iter().flatten().for_each(|v| each(*v, false)),
        Value::Percents(list) => list.iter().flatten().for_each(|v| each(v.0, true)),
        Value::FloatsOrPercents(list) => {
            list.iter().flatten().for_each(|v| each(v.number(), v.is_percent()));
        }
        Value::Point(v) => v.to_array().into_iter().for_each(|v| each(v, false)),
        Value::Points(list) => list.iter().flat_map(|v| v.to_array()).for_each(|v| each(v, false)),
        Value::PointGroups(list) => {
            list.iter()
                .flat_map(|group| group.iter())
                .flat_map(|v| v.to_array())
                .for_each(|v| each(v, false));
        }
        Value::Bool(_)
        | Value::Str(_)
        | Value::Enum(_)
        | Value::Bools(_)
        | Value::Strs(_)
        | Value::Enums(_) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::OptionId;

    #[test]
    fn every_number_has_limits() {
        for id in OptionId::all() {
            let (low, high) = limits(id.def());
            assert!(low.is_finite() && high.is_finite() && low < high, "{id}: {low} to {high}");
            for (number, kept) in [(f64::NAN, false), (f64::INFINITY, false), (3e9, false), (low, true)] {
                let value = match id.default_value() {
                    Value::Float(_) => Value::Float(number),
                    Value::Floats(_) => Value::Floats([Some(number)].into_iter().collect()),
                    _ => continue,
                };
                assert_eq!(senseless(id.def(), &value, |_| false).is_none(), kept, "{id} = {number}");
            }
        }
    }
}
