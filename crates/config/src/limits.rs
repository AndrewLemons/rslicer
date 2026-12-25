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

/// Limits by key, separated by spaces. They go before those of the unit, and can be narrower than those of the definition.
const BY_KEY: &[(&str, f64, f64)] = &[
    // Presets write "no limit" like this.
    ("bed_mesh_min bed_mesh_max", -100_000.0, 100_000.0),
    // Heights above which something begins or ends, which may be as high as the highest printer.
    ("retract_lift_above retract_lift_below filament_retract_lift_above filament_retract_lift_below", 0.0, 214_700.0),
    ("max_travel_detour_distance max_bridge_length min_skirt_length wipe_tower_x wipe_tower_y", -FAR, FAR),
    // What grows or shrinks an outline takes room on the bed, and time that goes with the square of it.
    (
        "raft_expansion raft_first_layer_expansion support_expansion tree_support_brim_width prime_tower_brim_width
         elefant_foot_compensation xy_hole_compensation xy_contour_compensation top_surface_expansion
         slice_closing_radius",
        -100.0,
        100.0,
    ),
    // Heights of layers, and gaps between them.
    (
        "layer_height initial_layer_print_height min_layer_height max_layer_height raft_contact_distance
         support_top_z_distance support_bottom_z_distance z_offset",
        -100.0,
        100.0,
    ),
    ("resolution", 0.0, 10.0),
    // Beams narrower than a line cannot be printed, but there would be any number of them.
    ("interlocking_beam_width", 0.1, 50.0),
    ("interlocking_depth interlocking_boundary_avoidance", 0.0, 100.0),
    ("flush_volumes_matrix flush_volumes_vector", 0.0, 100_000.0),
    ("flush_multiplier flush_multiplier_fast", 0.0, COUNT),
    ("nozzle_volume filament_multitool_ramming_volume", 0.0, 100_000.0),
    ("machine_bed_mass_Y machine_max_printed_mass machine_max_force_Y", 0.0, 1e7),
    ("filament_cost time_cost filament_density pellet_flow_coefficient", 0.0, 1e6),
    // Layers may be counted as "all of them".
    (
        "bottom_shell_layers top_shell_layers bottom_color_penetration_layers top_color_penetration_layers
         slow_down_layers support_interface_top_layers support_interface_bottom_layers wrapping_detection_layers",
        -1.0,
        100_000.0,
    ),
    ("filament_self_index filament_map filament_map_2", -1.0, crate::MAX_FILAMENTS as f64),
    ("filament_adhesiveness_category", 0.0, 100_000.0),
    // Bits for the nozzles.
    ("filament_printable filament_extruder_compatibility", 0.0, 2_147_483_647.0),
    ("machine_max_speed_x machine_max_speed_y machine_max_speed_z machine_max_speed_e", 0.0, 100_000.0),
    ("machine_max_jerk_x machine_max_jerk_y machine_max_jerk_z machine_max_jerk_e", 0.0, 100_000.0),
    ("max_volumetric_extrusion_rate_slope", 0.0, 1e6),
    // `Fast` is as good as it gets, but numbers beyond that are not a speed any more.
    ("travel_speed travel_speed_z", 0.0, 5_000.0),
    ("retraction_speed deretraction_speed filament_retraction_speed filament_deretraction_speed", 0.0, COUNT),
    ("nozzle_diameter filament_diameter", 0.0, 100.0),
    ("wipe_tower_rotation_angle", -360_000.0, 360_000.0),
    ("fuzzy_skin_ripples_per_layer fuzzy_skin_layers_between_ripple_offset", 0.0, 100_000.0),
];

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

/// The lowest and the highest number that an option takes.
pub(crate) fn limits(def: &OptionDef) -> (f64, f64) {
    let own = BY_KEY.iter().find(|(keys, ..)| keys.split_ascii_whitespace().any(|key| key == def.key));
    let is_place = matches!(def.kind, Kind::Point | Kind::Points);
    let usual = || if is_place { (-FAR, FAR) } else { of_unit(def.unit) };
    let (low, high) = match own {
        Some((_, low, high)) => {
            (def.min.map_or(*low, |min| min.max(*low)), def.max.map_or(*high, |max| max.min(*high)))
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

    #[test]
    fn keys_exist_and_are_there_once() {
        let mut keys: Vec<_> = BY_KEY.iter().flat_map(|(keys, ..)| keys.split_ascii_whitespace()).collect();
        for key in &keys {
            assert!(OptionId::from_key(key).is_some(), "{key}");
        }
        keys.sort_unstable();
        assert!(keys.windows(2).all(|pair| pair[0] != pair[1]));
    }
}
