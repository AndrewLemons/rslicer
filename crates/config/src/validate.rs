//! Finds settings that cannot be printed, one by one or in combination.

use std::sync::Arc;

use crate::dynamic::{DynamicConfig, Lookup};
use crate::enums::{BedExcludeVolumeMode, GcodeFlavor};
use crate::exclusions::{Exclusions, are_valid_volumes};
use crate::keys;
use crate::limits;
use crate::mixed::{MixProblem, MixedFilaments};
use crate::option::{OptionId, Scope};
use crate::text;
use crate::value::{Percent, Value};

/// A setting that needs to be changed.
#[derive(Clone, Debug, PartialEq)]
pub struct Invalid {
    pub id: OptionId,
    pub reason: Reason,
}

impl Invalid {
    pub(crate) fn new(id: impl Into<OptionId>, reason: Reason) -> Self {
        Self { id: id.into(), reason }
    }
}

/// What is wrong, in English.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum Reason {
    #[error("invalid value {0}")]
    Value(String),
    #[error("{value} not in range [{}, {}]", limit(*.min), limit(*.max))]
    OutOfRange { value: String, min: Option<f64>, max: Option<f64> },
    #[error("too large line width {0}")]
    LineTooWide(f64),
    #[error("Bridge line width must not exceed nozzle diameter: {0}")]
    BridgeWiderThanNozzle(f64),
    #[error("Invalid value when spiral vase mode is enabled: {0}")]
    NotWithSpiral(String),
    #[error("Firmware retraction is not supported by this G-code flavor")]
    FlavorWithoutRetraction,
    #[error("Invalid collision volume definition.")]
    ExcludedVolumes,
    #[error(
        "A nozzle offset is required for every extruder when toolhead-relative collision volumes are enabled."
    )]
    MissingOffsets,
    #[error("must be set when mixed filament parameters are specified")]
    NoMixedFilament,
    #[error("array size {found} does not match filament slot count {expected}")]
    SlotCount { found: usize, expected: usize },
    #[error("slot {slot}: {problem}")]
    MixedSlot { slot: usize, problem: MixProblem },
}

fn limit(v: Option<f64>) -> String {
    v.map_or_else(|| "-".to_owned(), text::number)
}

/// Checks a complete config; options that are not set count as valid. At most one problem is reported for each option,
/// apart from those of mixed filaments.
///
/// `check_spiral` reports settings that contradict a spiral vase. The interface offers to correct those instead.
///
/// Orca: PrintConfig.cpp::validate
pub fn validate(config: &impl Lookup, check_spiral: bool) -> Vec<Invalid> {
    let mut errors: Vec<Invalid> = Vec::new();
    let mut fail = |id: OptionId, reason: Reason| {
        if !errors.iter().any(|e| e.id == id) {
            errors.push(Invalid { id, reason });
        }
    };
    let bad = |id: OptionId| Reason::Value(config.value(id).map(text::format_value).unwrap_or_default());

    for id in [
        keys::LAYER_HEIGHT.id,
        keys::INITIAL_LAYER_PRINT_HEIGHT.id,
        keys::BRIDGE_FLOW.id,
        keys::INTERNAL_BRIDGE_FLOW.id,
        keys::EXTRUDER_CLEARANCE_RADIUS.id,
        keys::EXTRUDER_CLEARANCE_HEIGHT_TO_ROD.id,
        keys::EXTRUDER_CLEARANCE_HEIGHT_TO_LID.id,
        keys::NOZZLE_HEIGHT.id,
        keys::FILAMENT_FLOW_RATIO.id,
    ] {
        if numbers(config.value(id)).iter().any(|v| *v <= 0.0) {
            fail(id, bad(id));
        }
    }
    for (id, min) in
        [(keys::FILAMENT_DIAMETER.id, 1.0), (keys::NOZZLE_DIAMETER.id, 0.005), (keys::SKIRT_HEIGHT.id, 0.0)]
    {
        if numbers(config.value(id)).iter().any(|v| *v < min) {
            fail(id, bad(id));
        }
    }

    // Some patterns only work for sparse infill, and some G-code flavors are only known from old files.
    for id in [
        keys::SPARSE_INFILL_PATTERN.id,
        keys::TOP_SURFACE_PATTERN.id,
        keys::BOTTOM_SURFACE_PATTERN.id,
        keys::INTERNAL_SOLID_INFILL_PATTERN.id,
        keys::GCODE_FLAVOR.id,
    ] {
        if let Some(Value::Enum(v)) = config.value(id)
            && !id.def().choices.iter().any(|c| c.value == v.name())
        {
            fail(id, bad(id));
        }
    }

    check_exclusions(config, &mut fail);

    if config.get(keys::USE_FIRMWARE_RETRACTION) == Some(true) {
        use GcodeFlavor::*;
        let known =
            [Klipper, Smoothie, RepRapSprinter, RepRapFirmware, MarlinLegacy, Marlin2, Machinekit, Repetier];
        if config.get(keys::GCODE_FLAVOR).is_some_and(|f| !known.contains(&f)) {
            fail(keys::USE_FIRMWARE_RETRACTION.id, Reason::FlavorWithoutRetraction);
        }
    }

    if check_spiral && config.get(keys::SPIRAL_MODE) == Some(true) {
        for (id, allowed) in [
            (keys::WALL_LOOPS.id, 1.0),
            (keys::SPARSE_INFILL_DENSITY.id, 0.0),
            (keys::TOP_SHELL_LAYERS.id, 0.0),
            (keys::ENFORCE_SUPPORT_LAYERS.id, 0.0),
        ] {
            if numbers(config.value(id)).iter().any(|v| *v != allowed) {
                fail(id, Reason::NotWithSpiral(config.value(id).map(text::format_value).unwrap_or_default()));
            }
        }
        if config.get(keys::ENABLE_SUPPORT) == Some(true) {
            fail(keys::ENABLE_SUPPORT.id, Reason::NotWithSpiral("1".into()));
        }
    }

    check_line_widths(config, &mut fail);

    for id in OptionId::all().filter(|id| id.def().scope != Scope::None) {
        if let Some(reason) = config.value(id).and_then(|value| out_of_range(id, value)) {
            fail(id, reason);
        }
    }

    errors.extend(MixedFilaments::of(config).validate());
    errors
}

/// The numbers of a config that are outside of what their options take. Every option with numbers has limits, so that
/// whatever computes with a config that passes ends in finite time and memory: check this first.
pub fn numbers_out_of_range(config: &DynamicConfig) -> Vec<Invalid> {
    let reason = |id: OptionId| out_of_range(id, config.value(id)?);
    config.ids().filter_map(|id| Some(Invalid::new(id, reason(id)?))).collect()
}

fn out_of_range(id: OptionId, value: &Value) -> Option<Reason> {
    let def = id.def();
    limits::senseless(def, value, |number| misprint(id, number).is_some()).map(|limit| Reason::OutOfRange {
        value: text::format_value(value),
        min: Some(limit.0),
        max: Some(limit.1),
    })
}

/// What is meant by a number that a preset of a manufacturer has by mistake. Projects made with these presets have it too.
/// Only exactly these numbers are known, so that nothing else gets past the limits.
pub fn misprint(id: OptionId, number: f64) -> Option<f64> {
    let known = [
        // Cubicon: as if the most were 255, like in `M106`.
        (keys::DURING_PRINT_EXHAUST_FAN_SPEED.id, 255.0, 100.0),
        (keys::COMPLETE_PRINT_EXHAUST_FAN_SPEED.id, 255.0, 100.0),
        // Generic TPU for E3NG and VIRTU.
        (keys::FAN_MAX_SPEED.id, 1000.0, 100.0),
        // Generic ABS for the Prusa CORE One INDX: how much it shrinks instead of what is left, as `filament_shrink` has it.
        (keys::FILAMENT_SHRINKAGE_COMPENSATION_Z.id, 0.22, 99.78),
    ];
    known.iter().find(|(known, wrong, _)| *known == id && *wrong == number).map(|(.., right)| *right)
}

/// Replaces [misprints](misprint). Returns the settings that had some, with what they were and what they are now.
pub fn correct_misprints(config: &mut DynamicConfig) -> Vec<(OptionId, String, String)> {
    let mut corrected = Vec::new();
    for id in config.ids().collect::<Vec<_>>() {
        let Some(value) = config.value(id) else { continue };
        if !numbers(Some(value)).iter().any(|v| misprint(id, *v).is_some()) {
            continue;
        }
        let right = |v: f64| misprint(id, v).unwrap_or(v);
        let new = match value {
            Value::Ints(list) => {
                Value::Ints(list.iter().map(|v| v.map(|v| right(v.into()) as i32)).collect())
            }
            Value::Floats(list) => Value::Floats(list.iter().map(|v| v.map(right)).collect()),
            Value::Percents(list) => {
                Value::Percents(list.iter().map(|v| v.map(|v| Percent(right(v.0)))).collect())
            }
            _ => continue,
        };
        corrected.push((id, text::format_value(value), text::format_value(&new)));
        config.set_value(id, new).expect("the type stays the same");
    }
    corrected
}

fn check_exclusions(config: &impl Lookup, fail: &mut impl FnMut(OptionId, Reason)) {
    let exclusions = Exclusions::of(config);
    let height = config.get_or_default(keys::PRINTABLE_HEIGHT);
    let is_bad = |text: &Arc<str>| !are_valid_volumes(text, height);
    let mode = config.get_or_default(keys::BED_EXCLUDE_VOLUME_MODE);
    if mode == BedExcludeVolumeMode::PerExtruder {
        let volumes = config.get(keys::EXTRUDER_BED_EXCLUDE_VOLUMES).unwrap_or_default();
        if exclusions.has_volumes() && volumes.iter().any(is_bad) {
            fail(keys::EXTRUDER_BED_EXCLUDE_VOLUMES.id, Reason::ExcludedVolumes);
        }
        return;
    }
    if config.get(keys::BED_EXCLUDE_VOLUMES).as_ref().is_some_and(is_bad) {
        fail(keys::BED_EXCLUDE_VOLUMES.id, Reason::ExcludedVolumes);
    }
    let offsets = config.get(keys::EXTRUDER_OFFSET).map_or(0, |l| l.len());
    let nozzles = config.get(keys::NOZZLE_DIAMETER).map_or(0, |l| l.len());
    if exclusions.has_volumes() && mode == BedExcludeVolumeMode::ToolheadOffset && offsets < nozzles {
        fail(keys::EXTRUDER_OFFSET.id, Reason::MissingOffsets);
    }
}

fn check_line_widths(config: &impl Lookup, fail: &mut impl FnMut(OptionId, Reason)) {
    /// Orca: libslic3r.h::MAX_LINE_WIDTH_MULTIPLIER
    const MAX_WIDTH_TO_NOZZLE: f64 = 5.0;
    let nozzles = config.get(keys::NOZZLE_DIAMETER).unwrap_or_default();
    if nozzles.is_empty() {
        return;
    }
    let largest = nozzles.iter().copied().fold(0.0, f64::max);
    let smallest = nozzles.iter().copied().fold(f64::INFINITY, f64::min);
    let width = |id: OptionId| match config.value(id) {
        Some(Value::FloatOrPercent(v)) => v.over(largest),
        _ => 0.0,
    };
    for id in [
        keys::OUTER_WALL_LINE_WIDTH.id,
        keys::INNER_WALL_LINE_WIDTH.id,
        keys::SPARSE_INFILL_LINE_WIDTH.id,
        keys::INTERNAL_SOLID_INFILL_LINE_WIDTH.id,
        keys::TOP_SURFACE_LINE_WIDTH.id,
        keys::SUPPORT_LINE_WIDTH.id,
        keys::INITIAL_LAYER_LINE_WIDTH.id,
        keys::SKIN_INFILL_LINE_WIDTH.id,
        keys::SKELETON_INFILL_LINE_WIDTH.id,
    ] {
        if width(id) > MAX_WIDTH_TO_NOZZLE * largest {
            fail(id, Reason::LineTooWide(width(id)));
        }
    }
    // Percentages are of the nozzle that prints the bridge.
    let bridge = match config.value(keys::BRIDGE_LINE_WIDTH.id) {
        Some(Value::FloatOrPercent(v)) => v.over(smallest),
        _ => 0.0,
    };
    if bridge > smallest {
        fail(keys::BRIDGE_LINE_WIDTH.id, Reason::BridgeWiderThanNozzle(bridge));
    }
}

/// The numbers in a value; percentages count as their number of percent.
fn numbers(value: Option<&Value>) -> Vec<f64> {
    fn list<T: Copy>(list: &[Option<T>], number: impl Fn(T) -> f64) -> Vec<f64> {
        list.iter().flatten().map(|v| number(*v)).collect()
    }
    match value {
        Some(Value::Int(v)) => vec![*v as f64],
        Some(Value::Float(v)) => vec![*v],
        Some(Value::Percent(v)) => vec![v.0],
        Some(Value::FloatOrPercent(v)) => vec![v.number()],
        Some(Value::Ints(v)) => list(v, f64::from),
        Some(Value::Floats(v)) => list(v, |v| v),
        Some(Value::Percents(v)) => list(v, |v| v.0),
        Some(Value::FloatsOrPercents(v)) => list(v, |v| v.number()),
        _ => Vec::new(),
    }
}
