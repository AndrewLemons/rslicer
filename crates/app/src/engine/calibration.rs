//! Prints that find out what a filament or printer needs. Each is a plate of its own with ordinary settings, so that
//! nothing about them is hidden, and all of it can be changed.

use glam::{DAffine3, DVec3};
use rslicer_config::enums::{BrimType, GcodeFlavor};
use rslicer_config::{
    CustomGcodeItem, CustomGcodeKind, DynamicConfig, FloatOrPercent, Key, List, Lookup, keys,
};
use rslicer_mesh::shapes;
use rslicer_model::{HeightRange, Object, Part, PartKind};

use super::{Calibration, SliceRequest};

/// A plate for a calibration.
pub struct Calibrated {
    pub objects: Vec<Object>,
    /// Goes on top of the presets, for this plate only.
    pub settings: DynamicConfig,
    pub events: Vec<CustomGcodeItem>,
    /// How to read the result.
    pub about: String,
}

pub(super) fn plate(kind: Calibration, job: &SliceRequest) -> Calibrated {
    let config = &*job.config;
    let slot = 0;
    let nozzle = config.get_or_default(keys::NOZZLE_DIAMETER).at(0).max(0.1);
    let height = config.get_or_default(keys::LAYER_HEIGHT).max(0.04);
    let mut settings = DynamicConfig::new();
    let mut events = Vec::new();
    // Commands take effect with the first layer above the end of the step below.
    let mut at = |z: f64, command: String| {
        events.push(CustomGcodeItem {
            print_z: z + height,
            kind: CustomGcodeKind::Custom,
            extruder: 1,
            color: String::new(),
            extra: command,
        });
    };
    let (objects, about) = match kind {
        Calibration::Temperature => {
            const STEP: f64 = 10.0;
            let of = |key: Key<List<i32>>| config.get_or_default(key).at(slot);
            let usual = of(keys::NOZZLE_TEMPERATURE);
            let (low, high) =
                (of(keys::NOZZLE_TEMPERATURE_RANGE_LOW), of(keys::NOZZLE_TEMPERATURE_RANGE_HIGH));
            let (low, high) = if low > 0 && high > low { (low, high) } else { (usual - 20, usual + 20) };
            let steps = ((high - low) / 5).clamp(1, 11) + 1;
            settings.set(keys::NOZZLE_TEMPERATURE, all(config, keys::NOZZLE_TEMPERATURE, high));
            settings.set(
                keys::NOZZLE_TEMPERATURE_INITIAL_LAYER,
                all(config, keys::NOZZLE_TEMPERATURE_INITIAL_LAYER, high),
            );
            for i in 1..steps {
                at(f64::from(i) * STEP, format!("M104 S{}", high - 5 * i));
            }
            // Two pillars with a bridge on each step: shows strings, bridges and corners.
            let tall = f64::from(steps) * STEP;
            let mut parts = vec![
                part("Left pillar", [10.0, 10.0, tall], [-20.0, 0.0, 0.0]),
                part("Right pillar", [10.0, 10.0, tall], [20.0, 0.0, 0.0]),
            ];
            parts.extend((0..steps).map(|i| {
                let top = f64::from(i + 1) * STEP - 2.0;
                part(&format!("{} °C", high - 5 * i), [30.0, 10.0, 2.0], [0.0, 0.0, top])
            }));
            let about = format!(
                "{high} °C at the bottom, 5 °C less on each step up. Pick the step with clean corners, no strings and a straight bridge."
            );
            (vec![Object::new("Temperature tower", parts)], about)
        }
        Calibration::FlowRate => {
            let ratio = config.get_or_default(keys::PRINT_FLOW_RATIO);
            let tile = |step: i32| {
                let name = format!("Flow {:+}%", step * 5);
                let mut tile = Object::new(&name, [part(&name, [30.0, 30.0, 1.4], [0.0; 3])]);
                tile.settings.set(keys::PRINT_FLOW_RATIO, ratio * (1.0 + f64::from(step) * 0.05));
                tile
            };
            let about = "Each tile has its own flow. Pick the one with the smoothest top, and multiply the flow ratio of the filament by it.";
            ((-4..=4).map(tile).collect(), about.to_owned())
        }
        Calibration::PressureAdvance => {
            const STEP: f64 = 2.0;
            // Filament has further to go through a tube, but printers do not say which kind they are.
            let step = 0.002;
            let steps = 25;
            let off = config.get_or_default(keys::ENABLE_PRESSURE_ADVANCE).iter().map(|_| false).collect();
            settings.set(keys::ENABLE_PRESSURE_ADVANCE, off);
            for i in 0..steps {
                at(f64::from(i) * STEP, pressure_advance(config, f64::from(i) * step));
            }
            let mut block = Object::new(
                "Pressure advance tower",
                [part("Tower", [60.0, 60.0, f64::from(steps) * STEP], [0.0; 3])],
            );
            hollow(&mut block, 2);
            let about = format!(
                "0 at the bottom, {step} more every {STEP} mm. Measure the height with the sharpest corners."
            );
            (vec![block], about)
        }
        Calibration::MaxFlow => {
            const STEP: f64 = 2.0;
            let (height, width) = (nozzle * 0.6, nozzle * 1.75);
            let area = height * (width - height * (1.0 - std::f64::consts::FRAC_PI_4));
            let steps = 20;
            let flow = |step: i32| 5.0 + 1.5 * f64::from(step);
            settings.set(keys::LAYER_HEIGHT, height);
            settings.set(keys::SPIRAL_MODE, true);
            settings.set(keys::OUTER_WALL_LINE_WIDTH, FloatOrPercent::Value(width));
            settings.set(
                keys::FILAMENT_MAX_VOLUMETRIC_SPEED,
                all(config, keys::FILAMENT_MAX_VOLUMETRIC_SPEED, 200.0),
            );
            let keep =
                config.get_or_default(keys::SLOW_DOWN_FOR_LAYER_COOLING).iter().map(|_| false).collect();
            settings.set(keys::SLOW_DOWN_FOR_LAYER_COOLING, keep);
            let mut wall =
                Object::new("Maximum flow", [part("Wall", [120.0, 25.0, f64::from(steps) * STEP], [0.0; 3])]);
            hollow(&mut wall, 1);
            wall.height_ranges = (0..steps)
                .map(|i| {
                    let mut settings = DynamicConfig::new();
                    // Ranges of layers have a height of their own, whether they change it or not.
                    settings.set(keys::LAYER_HEIGHT, height);
                    settings.set(keys::OUTER_WALL_SPEED, all(config, keys::OUTER_WALL_SPEED, flow(i) / area));
                    HeightRange { from: f64::from(i) * STEP, to: f64::from(i + 1) * STEP, settings }
                })
                .collect();
            let about = format!(
                "{:.0} mm³/s at the bottom, {:.1} more every {STEP} mm. Where the wall gets rough or thin, the hotend is too slow.",
                flow(0),
                flow(1) - flow(0)
            );
            (vec![wall], about)
        }
        Calibration::Tolerance => {
            let gaps = [0.05, 0.1, 0.15, 0.2, 0.3, 0.4];
            let x = |i: usize| (i as f64 - 2.5) * 16.0;
            let mut parts = vec![part("Plate", [100.0, 20.0, 8.0], [0.0; 3])];
            parts.extend(gaps.iter().enumerate().map(|(i, gap)| {
                Part::new(format!("Gap {gap} mm"), shapes::cylinder(5.0 + gap, 10.0, 96))
                    .with_kind(PartKind::Negative)
                    .with_transform(DAffine3::from_translation(DVec3::new(x(i), 0.0, -1.0)))
            }));
            let pin = Object::new("Pin", [Part::new("Pin", shapes::cylinder(5.0, 20.0, 96))]);
            let about = "Holes with gaps of 0.05, 0.1, 0.15, 0.2, 0.3 and 0.4 mm around the pin, from left to right. The first that it turns in is the gap for moving parts.";
            (vec![Object::new("Tolerance", parts), pin], about.to_owned())
        }
    };
    Calibrated { objects, settings, events, about }
}

/// The same value for each filament or nozzle.
fn all<T: Clone + Default>(config: &DynamicConfig, key: Key<List<T>>, value: T) -> List<T>
where
    List<T>: rslicer_config::Setting,
{
    let count = config.get(key).map_or(1, |list| list.len()).max(1);
    std::iter::repeat_n(value, count).collect()
}

/// A block that stands on the plate.
fn part(name: &str, [x, y, z]: [f64; 3], at: [f64; 3]) -> Part {
    Part::new(name, shapes::cuboid(x, y, z)).with_transform(DAffine3::from_translation(DVec3::from(at)))
}

fn hollow(object: &mut Object, walls: i32) {
    object.settings.set(keys::WALL_LOOPS, walls);
    object.settings.set(keys::SPARSE_INFILL_DENSITY, rslicer_config::Percent(0.0));
    object.settings.set(keys::TOP_SHELL_LAYERS, 0);
    object.settings.set(keys::BRIM_TYPE, BrimType::Outer);
}

// Orca: GCodeWriter.cpp::GCodeWriter::set_pressure_advance
fn pressure_advance(config: &DynamicConfig, value: f64) -> String {
    let value = format!("{value:.4}");
    match config.get_or_default(keys::GCODE_FLAVOR) {
        _ if config.get_or_default(keys::PRINTER_MODEL).starts_with("Bambu Lab") => {
            format!("M900 K{value} L1000 M10")
        }
        GcodeFlavor::Klipper => format!("SET_PRESSURE_ADVANCE ADVANCE={value}"),
        GcodeFlavor::RepRapFirmware => format!("M572 D0 S{value}"),
        GcodeFlavor::Repetier => format!("M233 X{value} Y{value}"),
        _ => format!("M900 K{value}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::tests::job;
    use crate::state::project::tests::project;

    #[test]
    fn every_calibration_changes_something_as_it_goes() {
        for kind in Calibration::ALL {
            let made = plate(kind, &job(project()));
            assert!(!made.objects.is_empty() && !made.about.is_empty());
            let differs = !made.events.is_empty()
                || made.objects.iter().any(|o| !o.height_ranges.is_empty() || o.parts.len() > 1)
                || made.objects.iter().any(|o| o.settings != made.objects[0].settings);
            assert!(differs, "{kind:?}");
        }
    }
}
