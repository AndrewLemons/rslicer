//! Answers that take several options into account.

use crate::dynamic::{DynamicConfig, Lookup};
use crate::enums::{DraftShield, GcodeFlavor, PrintSequence};
use crate::keys;

/// How far apart objects have to be, or zero if the config does not say.
///
/// Orca: PrintConfig.cpp::min_object_distance
pub fn min_object_distance(config: &impl Lookup) -> f64 {
    const LAYER_BY_LAYER: f64 = 6.0;
    match (config.get(keys::CLEARANCE_RADIUS), config.get(keys::SEQUENCE_MODE)) {
        (Some(clearance), Some(PrintSequence::ByObject)) => clearance.max(LAYER_BY_LAYER),
        (Some(_), Some(PrintSequence::ByLayer)) => LAYER_BY_LAYER,
        _ => 0.0,
    }
}

/// Orca: PrintConfig.cpp::has_skirt
pub fn has_skirt(config: &impl Lookup) -> bool {
    let is_positive = |key| config.get(key).is_some_and(|v: i32| v > 0);
    is_positive(keys::SKIRT_LAYERS) && is_positive(keys::SKIRT_LOOPS) || has_draft_shield(config)
}

fn has_draft_shield(config: &impl Lookup) -> bool {
    config.get(keys::SKIRT_DRAFT_SHIELD).is_some_and(|s| s != DraftShield::Disabled)
}

/// How far the skirt reaches from the objects, to the outside of its outermost loop.
///
/// Orca: PrintConfig.cpp::get_real_skirt_dist
pub fn skirt_reach(config: &impl Lookup) -> f64 {
    if !has_skirt(config) {
        return 0.0;
    }
    let mut loops = config.get_or_default(keys::SKIRT_LOOPS);
    if has_draft_shield(config) {
        loops = loops.max(1);
    }
    let nozzles = config.get(keys::NOZZLE_DIAMETER).filter(|n| !n.is_empty());
    let nozzle = nozzles.map_or(0.4, |n| n.iter().copied().fold(0.0, f64::max));
    let width = [keys::LINE_WIDTH_FIRST_LAYER, keys::LINE_WIDTH_DEFAULT]
        .iter()
        .filter_map(|key| config.get(*key))
        .map(|width| width.over(nozzle))
        .find(|width| *width > 0.0);
    config.get_or_default(keys::SKIRT_DISTANCE) + loops as f64 * width.unwrap_or(nozzle)
}

/// The type of a filament with a suffix for supports, such as `PLA-S`, and the name to show to users.
///
/// `preset_id` is the `filament_id` from the preset's [`Metadata`](crate::Metadata). Two of Bambu's support materials
/// are known by it, whatever type their presets claim.
///
/// Orca: PrintConfig.cpp::DynamicPrintConfig::get_filament_type
pub fn filament_type(config: &impl Lookup, filament: usize, preset_id: Option<&str>) -> (String, String) {
    let types = config.get(keys::MATERIAL_TYPE).unwrap_or_default();
    let Some(base) = types.get(filament).or(types.first()) else { return Default::default() };
    let is_support =
        config.get(keys::MATERIAL_FOR_SUPPORT).filter(|l| !l.is_empty()).is_some_and(|l| l.at(filament));
    let known = match (preset_id, &**base) {
        _ if !is_support => None,
        (Some("GFS00"), _) => Some("PLA"),
        (Some("GFS01"), _) => Some("PA"),
        (_, "PLA") => Some("PLA"),
        (_, "PA") => Some("PA"),
        _ => None,
    };
    match known {
        Some(base) => (format!("{base}-S"), format!("Sup.{base}")),
        None => (base.to_string(), base.to_string()),
    }
}

/// The flushing volumes of one nozzle from `project.flush_volumes`: rows are the old filament, columns the new one.
///
/// Orca: PrintConfig.hpp::get_flush_volumes_matrix
pub fn flush_volumes(matrix: &[f64], nozzle: usize, nozzles: usize) -> &[f64] {
    if nozzles <= 1 {
        return matrix;
    }
    let len = matrix.len() / nozzles;
    matrix.get(nozzle * len..(nozzle + 1) * len).unwrap_or(&[])
}

/// Overwrites the part of `project.flush_volumes` that belongs to one nozzle.
///
/// Orca: PrintConfig.hpp::set_flush_volumes_matrix
pub fn set_flush_volumes(matrix: &mut Vec<f64>, volumes: &[f64], nozzle: usize, nozzles: usize) {
    if nozzles <= 1 {
        volumes.clone_into(matrix);
        return;
    }
    let len = matrix.len() / nozzles;
    if let Some(part) = matrix.get_mut(nozzle * len..(nozzle + 1) * len) {
        part.iter_mut().zip(volumes).for_each(|(old, new)| *old = *new);
    }
}

/// Whether some change between two of `filaments` flushes nothing, so that their colours would mix. `multipliers` has
/// one value for each nozzle.
///
/// Orca: PrintConfig.hpp::has_zero_flush_volume_for_used_filaments
pub fn has_change_without_flush(matrix: &[f64], multipliers: &[f64], filaments: &[usize]) -> bool {
    if multipliers.is_empty() || !matrix.len().is_multiple_of(multipliers.len()) {
        return false;
    }
    let len = matrix.len() / multipliers.len();
    let size = len.isqrt();
    if size < 2 || size * size != len {
        return false;
    }
    let mut used: Vec<_> = filaments.iter().copied().filter(|f| *f < size).collect();
    used.sort_unstable();
    used.dedup();
    if used.len() < 2 {
        return false;
    }
    let is_unflushed = |volumes: &[f64]| {
        used.iter().any(|from| used.iter().any(|to| from != to && volumes[from * size + to] == 0.0))
    };
    multipliers.contains(&0.0) || matrix.chunks(len).any(is_unflushed)
}

/// The order of filaments that the user chose for a range of layers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LayerSequence {
    /// The layers, counted from one; the last one is included.
    pub first_layer: i32,
    pub last_layer: i32,
    /// Counted from one.
    pub filaments: Vec<i32>,
}

/// The ranges in `project.other_layers_filament_order`. None if the list does not consist of the number of groups it
/// should: the two options can be edited separately in files.
///
/// Orca: ParameterUtils.cpp::get_other_layers_print_sequence
pub fn layer_sequences(config: &impl Lookup) -> Vec<LayerSequence> {
    let groups = config.get_or_default(keys::PROJECT_OTHER_LAYERS_FILAMENT_ORDER_COUNT).max(0) as usize;
    let list = config.get_or_default(keys::PROJECT_OTHER_LAYERS_FILAMENT_ORDER);
    if groups == 0 || list.is_empty() {
        return Vec::new();
    }
    let len = list.len() / groups;
    if !list.len().is_multiple_of(groups) || len < 3 {
        tracing::warn!(groups, values = list.len(), "ignoring a malformed custom order of filaments");
        return Vec::new();
    }
    let sequence =
        |g: &[i32]| LayerSequence { first_layer: g[0], last_layer: g[1], filaments: g[2..].to_vec() };
    list.chunks(len).map(sequence).collect()
}

/// Reverses [`layer_sequences`].
pub fn set_layer_sequences(config: &mut DynamicConfig, sequences: &[LayerSequence]) {
    let flat = sequences
        .iter()
        .flat_map(|s| [s.first_layer, s.last_layer].into_iter().chain(s.filaments.iter().copied()));
    config.set(keys::PROJECT_OTHER_LAYERS_FILAMENT_ORDER_COUNT, sequences.len() as i32);
    config.set(keys::PROJECT_OTHER_LAYERS_FILAMENT_ORDER, flat.collect());
}

/// The input shapers that firmware knows, by the names its G-code uses.
///
/// Orca: PrintConfig.cpp::get_shaper_type_values_for_flavor
pub fn input_shapers(flavor: GcodeFlavor) -> &'static [&'static str] {
    match flavor {
        GcodeFlavor::Klipper => &["Default", "MZV", "ZV", "ZVD", "EI", "2HUMP_EI", "3HUMP_EI"],
        GcodeFlavor::RepRapFirmware => &["Default", "MZV", "ZV", "ZVD", "ZVDD", "ZVDDD", "EI2", "EI3", "DAA"],
        GcodeFlavor::Marlin2 => &["ZV"],
        GcodeFlavor::MarlinLegacy => &[],
        _ => &["Default"],
    }
}

/// Whether the notes mark the printer as a Prusa XL, whose tool changes work differently.
///
/// Orca: PrintConfig.cpp::is_XL_printer
pub fn is_prusa_xl(printer_notes: &str) -> bool {
    printer_notes.contains("PRINTER_VENDOR_PRUSA3D") && printer_notes.contains("PRINTER_MODEL_XL")
}
