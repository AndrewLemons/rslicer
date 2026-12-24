//! Which filaments a print needs.

use std::collections::BTreeSet;

use rslicer_config::{CustomGcodeKind, DynamicConfig, Key, Lookup, keys};

use crate::{Document, Object, PartKind, PlateId};

/// Settings that give a feature a filament of its own.
const FEATURES: [Key<i32>; 6] = [
    keys::OUTER_WALL_FILAMENT_ID,
    keys::INNER_WALL_FILAMENT_ID,
    keys::SPARSE_INFILL_FILAMENT_ID,
    keys::INTERNAL_SOLID_FILAMENT_ID,
    keys::TOP_SURFACE_FILAMENT_ID,
    keys::BOTTOM_SURFACE_FILAMENT_ID,
];

impl Document {
    /// The filament slots that a plate needs, in ascending order, as far as the project tells without slicing it.
    ///
    /// Mixed filaments are in it as such; [`MixedFilaments::expand`](rslicer_config::mixed::MixedFilaments::expand) gives
    /// the ones to load. Numbers beyond the last slot stand for the first filament, as they do when slicing.
    // Orca: PartPlate.cpp::PartPlate::get_extruders
    pub fn filaments_used(&self, plate: PlateId) -> BTreeSet<usize> {
        let count = self.setup.filaments.len() as i32;
        let slot = |number: i32| (number > 0).then(|| if number > count { 0 } else { number as usize - 1 });
        let mut used = BTreeSet::new();
        let mut last: Option<&Object> = None;
        for (object, _) in self.on_plate(plate).filter(|(_, i)| i.printable) {
            if last.is_some_and(|l| l.id == object.id) {
                continue;
            }
            last = Some(object);
            let is_region = |kind| matches!(kind, PartKind::Solid | PartKind::Modifier);
            for part in object.parts.iter().filter(|p| is_region(p.kind)) {
                // Orca checks whether the number exists before it falls back to that of the object.
                used.insert(slot(object.filament_of(part) as i32 + 1).unwrap_or(0));
                self.with_settings(self.plate(plate).map(|p| &**p), Some(object), Some(part), |settings| {
                    used.extend(FEATURES.iter().filter_map(|key| slot(settings.get_or_default(*key))));
                });
                if part.is_solid() {
                    let states = part.paint.color.states().map(|s| usize::from(s) - 1);
                    used.extend(states.filter(|slot| *slot < count as usize));
                }
            }
            for range in &object.height_ranges {
                let keys = FEATURES.iter().chain([&keys::EXTRUDER]);
                used.extend(keys.filter_map(|key| slot(DynamicConfig::get(&range.settings, *key)?)));
            }
            self.with_settings(self.plate(plate).map(|p| &**p), Some(object), None, |settings| {
                let has_support = settings.get_or_default(keys::ENABLE_SUPPORT)
                    || settings.get_or_default(keys::RAFT_LAYERS) > 0
                    || object.has_kind(PartKind::SupportEnforcer);
                if has_support {
                    let filaments = [keys::SUPPORT_FILAMENT, keys::SUPPORT_INTERFACE_FILAMENT];
                    used.extend(filaments.iter().filter_map(|key| slot(settings.get_or_default(*key))));
                }
            });
        }
        if !used.is_empty()
            && let Some(plate) = self.plate(plate)
        {
            let changes = plate.custom_gcode.items.iter().filter(|i| i.kind == CustomGcodeKind::ToolChange);
            used.extend(changes.filter_map(|item| slot(item.extruder)));
        }
        used
    }
}
