//! Which filaments a print needs.

use std::collections::BTreeSet;

use rslicer_config::{CustomGcodeKind, DynamicConfig, Key, Lookup, keys};

use crate::{Document, Object, PartKind, PlateId};

/// Settings that give a feature a filament of its own.
const FEATURES: [Key<i32>; 6] = [
    keys::FILAMENT_FOR_OUTER_WALL,
    keys::FILAMENT_FOR_INNER_WALL,
    keys::FILAMENT_FOR_SPARSE_INFILL,
    keys::FILAMENT_FOR_INTERNAL_SOLID_INFILL,
    keys::FILAMENT_FOR_TOP_SURFACE,
    keys::FILAMENT_FOR_BOTTOM_SURFACE,
];

impl Document {
    /// The filament slots that a plate needs, in ascending order, as far as the project tells without slicing it.
    ///
    /// Mixed filaments are in it as such; [`MixedFilaments::expand`](rslicer_config::mixed::MixedFilaments::expand) gives
    /// the ones to load. Numbers beyond the last slot stand for the first filament, as they do when slicing.
    ///
    /// Presets are not resolved here, so a project with a [`setup`](Self::setup) needs
    /// [`filaments_used_with`](Self::filaments_used_with).
    // Orca: PartPlate.cpp::PartPlate::get_extruders
    pub fn filaments_used(&self, plate: PlateId) -> BTreeSet<usize> {
        self.filaments_used_with(&self.project_layers(), plate)
    }

    /// As [`filaments_used`](Self::filaments_used), with the configuration that the presets of the project give.
    pub fn filaments_used_with(&self, config: &dyn Lookup, plate: PlateId) -> BTreeSet<usize> {
        let count = self.filament_count() as i32;
        let on = self.plate(plate).map(|p| &**p);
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
                self.with_config(config, on, Some(object), Some(part), |settings| {
                    used.extend(FEATURES.iter().filter_map(|key| slot(settings.get_or_default(*key))));
                });
                if part.is_solid() {
                    let states = part.paint.color.states().map(|s| usize::from(s) - 1);
                    used.extend(states.filter(|slot| *slot < count as usize));
                }
            }
            for range in &object.height_ranges {
                let keys = FEATURES.iter().chain([&keys::FILAMENT_FOR_OBJECT]);
                used.extend(keys.filter_map(|key| slot(DynamicConfig::get(&range.settings, *key)?)));
            }
            self.with_config(config, on, Some(object), None, |settings| {
                let has_support = settings.get_or_default(keys::SUPPORT_ENABLED)
                    || settings.get_or_default(keys::RAFT_LAYERS) > 0
                    || object.has_kind(PartKind::SupportEnforcer);
                if has_support {
                    let filaments = [keys::FILAMENT_FOR_SUPPORT, keys::FILAMENT_FOR_SUPPORT_INTERFACE];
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
