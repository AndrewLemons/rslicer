//! What the settings of a project say about its filaments: colours, flush volumes, and the slots that others refer to.

use std::fmt;
use std::sync::Arc;

use rslicer_config::variants::resize_mixed_filaments;
use rslicer_config::{DynamicConfig, Key, List, Lookup, OptionId, PresetKind, keys, mixed};

/// An RGBA colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Color(pub [u8; 4]);

impl Color {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self([r, g, b, 255])
    }

    /// Reads `#RRGGBB` or `#RRGGBBAA`.
    pub fn parse(text: &str) -> Option<Self> {
        let digits = text.trim().strip_prefix('#')?;
        if !matches!(digits.len(), 6 | 8) || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let mut color = [0, 0, 0, 255];
        for (channel, pair) in color.iter_mut().zip(digits.as_bytes().chunks(2)) {
            *channel = pair.iter().fold(0, |v, d| v << 4 | (*d as char).to_digit(16).unwrap_or(0) as u8);
        }
        Some(Self(color))
    }
}

impl fmt::Display for Color {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [r, g, b, a] = self.0;
        write!(f, "#{r:02X}{g:02X}{b:02X}")?;
        if a == 255 { Ok(()) } else { write!(f, "{a:02X}") }
    }
}

/// Flush volume for a pair of filaments that nothing better is known about, in mm³.
const FLUSH: f64 = 280.0;

/// The colour of a filament slot.
pub(crate) fn color(project: &DynamicConfig, slot: usize) -> Option<Color> {
    Color::parse(project.get(keys::PROJECT_FILAMENT_COLORS)?.get(slot)?)
}

/// Gives one of `count` slots a single colour.
pub(crate) fn set_color(project: &mut DynamicConfig, slot: usize, count: usize, color: Color) {
    let text = Arc::<str>::from(color.to_string());
    for key in [keys::PROJECT_FILAMENT_COLORS, keys::PROJECT_FILAMENT_MULTI_COLORS] {
        set_slot(project, key, slot, count, text.clone());
    }
    // Orca: 1 is a plain colour, 0 a gradient of several.
    set_slot(project, keys::PROJECT_FILAMENT_COLOR_TYPES, slot, count, "1".into());
}

/// Number of nozzles that filaments are flushed from.
fn flushed_nozzles(project: &DynamicConfig) -> usize {
    project.get(keys::PROJECT_FLUSH_MULTIPLIER).map_or(1, |m| m.len().max(1))
}

/// See [`Document::flush_volume`](crate::Document::flush_volume).
pub(crate) fn flush_volume(
    project: &DynamicConfig,
    count: usize,
    nozzle: usize,
    from: usize,
    to: usize,
) -> f64 {
    let matrix = project.get(keys::PROJECT_FLUSH_VOLUMES).unwrap_or_default();
    let is_valid = from < count && to < count && matrix.len() == count * count * flushed_nozzles(project);
    let stored = is_valid.then(|| matrix.get((nozzle * count + from) * count + to)).flatten();
    stored.copied().unwrap_or(if from == to { 0.0 } else { FLUSH })
}

/// Rebuilds the flush matrix of `before` filaments for `count`, where `old` gives the former slot of each.
// Orca: PresetBundle.cpp::update_multi_material_filament_presets
fn resize_flush_matrix(
    project: &mut DynamicConfig,
    before: usize,
    count: usize,
    old: impl Fn(usize) -> Option<usize>,
) {
    if project.value(keys::PROJECT_FLUSH_VOLUMES.id).is_none() {
        return;
    }
    let nozzles = flushed_nozzles(project);
    let mut matrix = Vec::with_capacity(count * count * nozzles);
    for nozzle in 0..nozzles {
        for (from, to) in (0..count).flat_map(|from| (0..count).map(move |to| (from, to))) {
            matrix.push(match (old(from), old(to)) {
                _ if from == to => 0.0,
                (Some(from), Some(to)) => flush_volume(project, before, nozzle, from, to),
                _ => FLUSH,
            });
        }
    }
    project.set(keys::PROJECT_FLUSH_VOLUMES, matrix.into());
}

/// Makes room for one more filament behind `slot` others.
// Orca: PresetBundle.cpp::PresetBundle::set_num_filaments
pub(crate) fn add_slot(project: &mut DynamicConfig, slot: usize, color: Color) {
    resize_flush_matrix(project, slot, slot + 1, |s| (s < slot).then_some(s));
    set_color(project, slot, slot + 1, color);
    for (key, new) in [
        (keys::PROJECT_FILAMENT_TO_EXTRUDER, 1),
        (keys::PROJECT_FILAMENT_TO_NOZZLE, 0),
        (keys::PROJECT_FILAMENT_TO_NOZZLE_FLOW, 0),
    ] {
        if project.value(key.id).is_some() {
            set_slot(project, key, slot, slot + 1, new);
        }
    }
    if project.value(keys::MIXED_FILAMENT_ENABLED.id).is_some() {
        resize_mixed_filaments(project, slot, slot + 1);
    }
}

/// Removes one of `count` slots. The caller has checked that it exists and is not the last.
// Orca: PresetBundle.cpp::PresetBundle::update_num_filaments
pub(crate) fn remove_slot(project: &mut DynamicConfig, slot: usize, count: usize) {
    resize_flush_matrix(project, count, count - 1, |s| Some(if s >= slot { s + 1 } else { s }));
    if !mixed::MixedFilaments::of(project).is_mixed(slot) {
        mixed::forget_filament(project, slot);
    }
    drop_filament_slot(project, slot);
}

/// Drops what a project sets for one of `count` filaments itself, instead of a filament preset. A single element is for all
/// of them and stays.
pub(crate) fn drop_filament_changes(project: &mut DynamicConfig, slot: usize, count: usize) {
    let is_own = |id: &OptionId| id.is_in(PresetKind::Filament) && !PER_SLOT.contains(id);
    for id in project.ids().filter(is_own).collect::<Vec<_>>() {
        let Some(value) = project.value(id) else { continue };
        let len = value.list_len().unwrap_or(0);
        // Several nozzles have a group of elements for each filament.
        if len > 1 && len.is_multiple_of(count) {
            let size = len / count;
            let shorter = value.select((0..len).filter(|i| i / size != slot));
            // The type is that of the value it was made from.
            let _ = project.set_value(id, shorter);
        }
    }
}

fn set_slot<T: Clone + Default>(
    config: &mut DynamicConfig,
    key: Key<List<T>>,
    slot: usize,
    count: usize,
    value: T,
) where
    List<T>: rslicer_config::Setting,
{
    let old = config.get(key).unwrap_or_default();
    let mut list: Vec<T> =
        (0..count.max(slot + 1)).map(|i| old.get(i).cloned().unwrap_or_default()).collect();
    list[slot] = value;
    config.set(key, list.into());
}

/// Options with an element for each filament slot, in projects and plates.
const PER_SLOT: [OptionId; 14] = [
    keys::PROJECT_FILAMENT_COLORS.id,
    keys::PROJECT_FILAMENT_MULTI_COLORS.id,
    keys::PROJECT_FILAMENT_COLOR_TYPES.id,
    keys::PROJECT_FILAMENT_TO_EXTRUDER.id,
    keys::PROJECT_FILAMENT_TO_EXTRUDER_2.id,
    keys::PROJECT_FILAMENT_TO_NOZZLE.id,
    keys::PROJECT_FILAMENT_TO_NOZZLE_FLOW.id,
    keys::MIXED_FILAMENT_ENABLED.id,
    keys::MIXED_FILAMENT_COMPONENTS.id,
    keys::MIXED_FILAMENT_SUBLAYER_RATIOS.id,
    keys::MIXED_FILAMENT_GRADIENT_ENABLED.id,
    keys::MIXED_FILAMENT_GRADIENT_RANGE.id,
    keys::MIXED_FILAMENT_GRADIENT_CURVE.id,
    keys::MIXED_FILAMENT_GRADIENT_PER_PART.id,
];

pub(crate) fn drop_filament_slot(config: &mut DynamicConfig, slot: usize) {
    for id in PER_SLOT {
        let Some(value) = config.value(id) else { continue };
        let len = value.list_len().unwrap_or(0);
        if slot < len {
            let shorter = value.select((0..len).filter(|i| *i != slot));
            // The type is that of the value it was made from.
            let _ = config.set_value(id, shorter);
        }
    }
}

/// Process settings that name a filament, counted from one.
const FILAMENT_NUMBERS: [Key<i32>; 10] = [
    keys::FILAMENT_FOR_OBJECT,
    keys::FILAMENT_FOR_SUPPORT,
    keys::FILAMENT_FOR_SUPPORT_INTERFACE,
    keys::FILAMENT_FOR_PRIME_TOWER,
    keys::FILAMENT_FOR_OUTER_WALL,
    keys::FILAMENT_FOR_INNER_WALL,
    keys::FILAMENT_FOR_SPARSE_INFILL,
    keys::FILAMENT_FOR_INTERNAL_SOLID_INFILL,
    keys::FILAMENT_FOR_TOP_SURFACE,
    keys::FILAMENT_FOR_BOTTOM_SURFACE,
];

/// Whether [`remap_filament_numbers`] would change anything.
pub(crate) fn names_filament_from(config: &DynamicConfig, slot: usize) -> bool {
    FILAMENT_NUMBERS.iter().any(|key| config.get(*key).is_some_and(|n| n > slot as i32))
}

/// Renumbers filaments in settings after a slot is gone. Settings that named it name the replacement, or are dropped.
pub(crate) fn remap_filament_numbers(config: &mut DynamicConfig, removed: usize, replacement: Option<usize>) {
    let number = removed as i32 + 1;
    for key in FILAMENT_NUMBERS {
        match (config.get(key), replacement) {
            (Some(n), _) if n > number => config.set(key, n - 1),
            (Some(n), Some(slot)) if n == number => config.set(key, slot as i32 + 1),
            (Some(n), None) if n == number => {
                config.remove(key);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_read_and_write() {
        for text in ["#FF8000", "#12345678"] {
            assert_eq!(Color::parse(text).unwrap().to_string(), text);
        }
        assert_eq!(Color::parse("#ff8000"), Some(Color::rgb(255, 128, 0)));
        for bad in ["", "#", "FF8000", "#FF80", "#GG8000", "#ÄÖ00"] {
            assert_eq!(Color::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn slots_keep_their_data() {
        let mut project = DynamicConfig::new();
        set_color(&mut project, 0, 1, Color::rgb(1, 1, 1));
        project.set(keys::PROJECT_FLUSH_MULTIPLIER, [1.0, 1.0].into());
        project.set(keys::PROJECT_FLUSH_VOLUMES, [0.0, 0.0].into());
        for i in 1..4 {
            add_slot(&mut project, i, Color::rgb(i as u8, i as u8, i as u8));
        }
        let mut matrix = project.get(keys::PROJECT_FLUSH_VOLUMES).unwrap().to_vec();
        assert_eq!(matrix.len(), 32);
        for (i, volume) in matrix.iter_mut().enumerate().filter(|(_, v)| **v > 0.0) {
            *volume = i as f64;
        }
        project.set(keys::PROJECT_FLUSH_VOLUMES, matrix.into());
        project.set(keys::MIXED_FILAMENT_ENABLED, [false, false, false, true].into());
        project.set(keys::MIXED_FILAMENT_COMPONENTS, ["", "", "", "1,3"].map(Arc::from).into());
        let volume = flush_volume(&project, 4, 1, 3, 2);
        remove_slot(&mut project, 1, 4);
        assert_eq!(flush_volume(&project, 3, 1, 2, 1), volume);
        assert_eq!(color(&project, 1), Some(Color::rgb(2, 2, 2)));
        assert_eq!(mixed::MixedFilaments::of(&project).components(2), [0, 1]);
    }
}
