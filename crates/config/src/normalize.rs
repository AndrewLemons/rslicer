//! Settings that follow from others, applied before slicing.

use crate::dynamic::{DynamicConfig, Lookup};
use crate::enums::{PrintSequence, TimelapseMode};
use crate::keys;
use crate::mixed::MixedFilaments;
use crate::option::OptionId;
use crate::value::{Percent, Value};

/// Settles the settings of a print, an object or a modifier:
///
/// * `extruder`, the filament of an object, becomes the filament of every feature that has none of its own. Supports
///   keep theirs: by default they use whatever filament is loaded, and soluble supports need their own.
/// * A spiral vase gets one wall, no top, no infill, and no retraction between layers.
/// * The resolution is at least a micrometre.
///
/// Orca: PrintConfig.cpp::DynamicPrintConfig::normalize_fdm_1
pub fn normalize(config: &mut DynamicConfig) {
    let filament = config.get(keys::EXTRUDER).unwrap_or(0);
    config.remove(keys::EXTRUDER);
    if filament != 0 {
        for key in [
            keys::SPARSE_INFILL_FILAMENT_ID,
            keys::OUTER_WALL_FILAMENT_ID,
            keys::INNER_WALL_FILAMENT_ID,
            keys::INTERNAL_SOLID_FILAMENT_ID,
            keys::TOP_SURFACE_FILAMENT_ID,
            keys::BOTTOM_SURFACE_FILAMENT_ID,
        ] {
            if config.get(key).unwrap_or(0) == 0 {
                config.set(key, filament);
            }
        }
    }

    if config.get(keys::SPIRAL_MODE) == Some(true) {
        for id in [keys::RETRACT_WHEN_CHANGING_LAYER.id, keys::FILAMENT_RETRACT_WHEN_CHANGING_LAYER.id] {
            let len = config.value(id).unwrap_or(id.default_value()).list_len().unwrap_or(0);
            config.insert(id, Value::Bools(vec![Some(false); len].into()));
        }
        config.set(keys::WALL_LOOPS, 1);
        config.set(keys::ALTERNATE_EXTRA_WALL, false);
        config.set(keys::TOP_SHELL_LAYERS, 0);
        config.set(keys::SPARSE_INFILL_DENSITY, Percent(0.0));
    }

    if let Some(resolution) = config.get(keys::RESOLUTION) {
        config.set(keys::RESOLUTION, resolution.max(0.001));
    }
}

/// Turns the prime tower off where it has no use or no room, and with a tower, makes supports follow the layers of the
/// objects. `filaments` is the number of filaments the plate uses. Returns the options that changed.
///
/// Orca: PrintConfig.cpp::DynamicPrintConfig::normalize_fdm_2
pub fn settle_prime_tower(config: &mut DynamicConfig, objects: usize, filaments: usize) -> Vec<OptionId> {
    if filaments == 0 || !config.contains(keys::ENABLE_PRIME_TOWER) {
        return Vec::new();
    }
    // Smooth timelapses and clump detection use the tower even with one filament.
    let is_needed = config.get(keys::TIMELAPSE_TYPE) == Some(TimelapseMode::Smooth)
        || config.get(keys::ENABLE_WRAPPING_DETECTION) == Some(true);
    let has_one_filament = filaments == 1 && !MixedFilaments::of(config).any();
    let in_the_way = config.get(keys::PRINT_SEQUENCE) == Some(PrintSequence::ByObject) && objects > 1;

    let mut changed = Vec::new();
    let mut turn_off = |config: &mut DynamicConfig, key| {
        if config.get_or_default(key) {
            config.set(key, false);
            changed.push(key.id);
        }
    };
    if !is_needed && (has_one_filament || in_the_way) {
        turn_off(config, keys::ENABLE_PRIME_TOWER);
    }
    if config.get(keys::ENABLE_PRIME_TOWER) == Some(true) {
        turn_off(config, keys::INDEPENDENT_SUPPORT_LAYER_HEIGHT);
    }
    changed
}
