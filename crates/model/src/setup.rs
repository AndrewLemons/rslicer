//! Which printer, filaments and settings a project is made for.

use std::fmt;
use std::sync::Arc;

use rslicer_config::variants::resize_mixed_filaments;
use rslicer_config::{DynamicConfig, Key, List, Lookup, OptionId, Value, keys, mixed};

use crate::Shared;

/// A chosen preset and what the user changed since.
///
/// It holds the values of the preset, not just its name, so that a project means the same without the library it was made
/// with.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Profile {
    pub name: Arc<str>,
    /// The values of the preset.
    pub base: Shared<DynamicConfig>,
    /// Values that differ from the preset.
    pub changes: DynamicConfig,
}

impl Lookup for Profile {
    fn value(&self, id: OptionId) -> Option<&Value> {
        self.changes.value(id).or_else(|| self.base.value(id))
    }
}

impl Profile {
    pub fn new(name: impl Into<Arc<str>>, base: impl Into<Shared<DynamicConfig>>) -> Self {
        Self { name: name.into(), base: base.into(), changes: DynamicConfig::new() }
    }

    /// Changes a value. One that equals the preset's is not a change.
    pub fn set(&mut self, id: OptionId, value: Value) -> Result<(), rslicer_config::SetError> {
        if self.base.value(id) == Some(&value) {
            self.changes.remove(id);
            return Ok(());
        }
        self.changes.set_value(id, value)
    }

    /// All values, with the changes applied.
    pub fn resolved(&self) -> DynamicConfig {
        let mut all = (*self.base).clone();
        all.apply(&self.changes);
        all
    }

    /// Bases the same values on other ones, for example after the preset was found in the library. What the new preset does
    /// not mention counts as changed.
    pub fn rebase(&mut self, name: impl Into<Arc<str>>, base: impl Into<Shared<DynamicConfig>>) {
        let (all, base) = (self.resolved(), base.into());
        self.changes =
            all.iter().filter(|(id, v)| base.value(*id) != Some(v)).map(|(id, v)| (id, v.clone())).collect();
        (self.name, self.base) = (name.into(), base);
    }
}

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

/// Printer, process and filaments of a project.
#[derive(Clone, Debug, PartialEq)]
pub struct Setup {
    pub printer: Profile,
    pub process: Profile,
    /// By slot. Mixed filaments are slots as well and come after the real ones; see [`mixed::MixedFilaments`].
    pub filaments: Vec<Profile>,
    /// Options of the project itself, such as colours, flush volumes, bed type and mixtures. Those about filaments have an
    /// element for each slot.
    pub project: DynamicConfig,
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            printer: Profile::default(),
            process: Profile::default(),
            filaments: vec![Profile::default()],
            project: DynamicConfig::new(),
        }
    }
}

/// Flush volume for a pair of filaments that nothing better is known about, in mm³.
const FLUSH: f64 = 280.0;

impl Setup {
    /// The colour of a filament slot.
    pub fn color(&self, slot: usize) -> Option<Color> {
        Color::parse(self.project.get(keys::FILAMENT_COLOUR)?.get(slot)?)
    }

    /// Gives a slot a single colour.
    pub fn set_color(&mut self, slot: usize, color: Color) {
        let (count, text) = (self.filaments.len(), Arc::<str>::from(color.to_string()));
        for key in [keys::FILAMENT_COLOUR, keys::FILAMENT_MULTI_COLOUR] {
            set_slot(&mut self.project, key, slot, count, text.clone());
        }
        // Orca: 1 is a plain colour, 0 a gradient of several.
        set_slot(&mut self.project, keys::FILAMENT_COLOUR_TYPE, slot, count, "1".into());
    }

    pub fn bed_type(&self) -> rslicer_config::enums::BedType {
        self.project.get_or_default(keys::CURR_BED_TYPE)
    }

    /// Number of nozzles that filaments are flushed from.
    fn flushed_nozzles(&self) -> usize {
        self.project.get(keys::FLUSH_MULTIPLIER).map_or(1, |m| m.len().max(1))
    }

    /// How much to flush when a nozzle changes from one filament to another, before the multiplier, in mm³.
    pub fn flush_volume(&self, nozzle: usize, from: usize, to: usize) -> f64 {
        let count = self.filaments.len();
        let matrix = self.project.get(keys::FLUSH_VOLUMES_MATRIX).unwrap_or_default();
        let is_valid = from < count && to < count && matrix.len() == count * count * self.flushed_nozzles();
        let stored = is_valid.then(|| matrix.get((nozzle * count + from) * count + to)).flatten();
        stored.copied().unwrap_or(if from == to { 0.0 } else { FLUSH })
    }

    /// Rebuilds the flush matrix for `count` filaments, where `old` gives the former slot of each.
    // Orca: PresetBundle.cpp::update_multi_material_filament_presets
    fn resize_flush_matrix(&mut self, count: usize, old: impl Fn(usize) -> Option<usize>) {
        if self.project.value(keys::FLUSH_VOLUMES_MATRIX.id).is_none() {
            return;
        }
        let mut matrix = Vec::with_capacity(count * count * self.flushed_nozzles());
        for nozzle in 0..self.flushed_nozzles() {
            for (from, to) in (0..count).flat_map(|from| (0..count).map(move |to| (from, to))) {
                matrix.push(match (old(from), old(to)) {
                    _ if from == to => 0.0,
                    (Some(from), Some(to)) => self.flush_volume(nozzle, from, to),
                    _ => FLUSH,
                });
            }
        }
        self.project.set(keys::FLUSH_VOLUMES_MATRIX, matrix.into());
    }

    /// Adds a filament slot at the end.
    // Orca: PresetBundle.cpp::PresetBundle::set_num_filaments
    pub(crate) fn add_filament(&mut self, profile: Profile, color: Color) -> usize {
        let slot = self.filaments.len();
        self.resize_flush_matrix(slot + 1, |s| (s < slot).then_some(s));
        self.filaments.push(profile);
        self.set_color(slot, color);
        for (key, new) in
            [(keys::FILAMENT_MAP, 1), (keys::FILAMENT_NOZZLE_MAP, 0), (keys::FILAMENT_VOLUME_MAP, 0)]
        {
            if self.project.value(key.id).is_some() {
                set_slot(&mut self.project, key, slot, slot + 1, new);
            }
        }
        if self.project.value(keys::FILAMENT_IS_MIXED.id).is_some() {
            resize_mixed_filaments(&mut self.project, slot, slot + 1);
        }
        slot
    }

    /// Removes a slot. The caller has checked that it exists and is not the last.
    // Orca: PresetBundle.cpp::PresetBundle::update_num_filaments
    pub(crate) fn remove_filament(&mut self, slot: usize) {
        self.resize_flush_matrix(self.filaments.len() - 1, |s| Some(if s >= slot { s + 1 } else { s }));
        self.filaments.remove(slot);
        if !mixed::MixedFilaments::of(&self.project).is_mixed(slot) {
            mixed::forget_filament(&mut self.project, slot);
        }
        drop_filament_slot(&mut self.project, slot);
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
    keys::FILAMENT_COLOUR.id,
    keys::FILAMENT_MULTI_COLOUR.id,
    keys::FILAMENT_COLOUR_TYPE.id,
    keys::FILAMENT_MAP.id,
    keys::FILAMENT_MAP_2.id,
    keys::FILAMENT_NOZZLE_MAP.id,
    keys::FILAMENT_VOLUME_MAP.id,
    keys::FILAMENT_IS_MIXED.id,
    keys::FILAMENT_MIXED_COMPONENTS.id,
    keys::FILAMENT_MIXED_SUBLAYER_RATIOS.id,
    keys::FILAMENT_MIXED_GRADIENT.id,
    keys::FILAMENT_MIXED_GRADIENT_RANGE.id,
    keys::FILAMENT_MIXED_GRADIENT_CURVE.id,
    keys::FILAMENT_MIXED_GRADIENT_PER_PART.id,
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
    keys::EXTRUDER,
    keys::SUPPORT_FILAMENT,
    keys::SUPPORT_INTERFACE_FILAMENT,
    keys::WIPE_TOWER_FILAMENT,
    keys::OUTER_WALL_FILAMENT_ID,
    keys::INNER_WALL_FILAMENT_ID,
    keys::SPARSE_INFILL_FILAMENT_ID,
    keys::INTERNAL_SOLID_FILAMENT_ID,
    keys::TOP_SURFACE_FILAMENT_ID,
    keys::BOTTOM_SURFACE_FILAMENT_ID,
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
    fn changes_are_relative_to_the_preset() {
        let mut base = DynamicConfig::new();
        base.set(keys::WALL_LOOPS, 2);
        base.set(keys::LAYER_HEIGHT, 0.2);
        let mut profile = Profile::new("Fine", base.clone());
        profile.set(keys::WALL_LOOPS.id, Value::Int(4)).unwrap();
        assert_eq!((profile.get(keys::WALL_LOOPS), profile.get(keys::LAYER_HEIGHT)), (Some(4), Some(0.2)));
        base.set(keys::WALL_LOOPS, 4);
        base.set(keys::LAYER_HEIGHT, 0.1);
        profile.rebase("Other", base);
        assert_eq!(profile.changes.ids().collect::<Vec<_>>(), [keys::LAYER_HEIGHT.id]);
        profile.set(keys::LAYER_HEIGHT.id, Value::Float(0.1)).unwrap();
        assert!(profile.changes.is_empty());
    }

    #[test]
    fn slots_keep_their_data() {
        let mut setup = Setup::default();
        setup.set_color(0, Color::rgb(1, 1, 1));
        setup.project.set(keys::FLUSH_MULTIPLIER, [1.0, 1.0].into());
        setup.project.set(keys::FLUSH_VOLUMES_MATRIX, [0.0, 0.0].into());
        for i in 1..4 {
            setup.add_filament(Profile::new(i.to_string(), DynamicConfig::new()), Color::rgb(i, i, i));
        }
        let mut matrix = setup.project.get(keys::FLUSH_VOLUMES_MATRIX).unwrap().to_vec();
        assert_eq!(matrix.len(), 32);
        for (i, volume) in matrix.iter_mut().enumerate().filter(|(_, v)| **v > 0.0) {
            *volume = i as f64;
        }
        setup.project.set(keys::FLUSH_VOLUMES_MATRIX, matrix.into());
        setup.project.set(keys::FILAMENT_IS_MIXED, [false, false, false, true].into());
        setup.project.set(keys::FILAMENT_MIXED_COMPONENTS, ["", "", "", "1,3"].map(Arc::from).into());
        let volume = setup.flush_volume(1, 3, 2);
        setup.remove_filament(1);
        assert_eq!(setup.flush_volume(1, 2, 1), volume);
        assert_eq!(setup.color(1), Some(Color::rgb(2, 2, 2)));
        assert_eq!(&*setup.filaments[2].name, "3");
        assert_eq!(mixed::MixedFilaments::of(&setup.project).components(2), [0, 1]);
    }
}
