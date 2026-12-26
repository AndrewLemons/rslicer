use std::sync::Arc;

use rslicer_config::{CustomGcode, CustomGcodeKind, DynamicConfig, Lookup, keys};
use rslicer_geometry::glam::{DVec2, DVec3};

use crate::shared::Node;
use crate::{PlateId, Shared, Trial};

/// A build plate, printed as one job.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plate {
    pub id: PlateId,
    /// Empty for "Plate 3".
    pub name: String,
    /// Arranging and orienting leave a locked plate alone.
    pub locked: bool,
    /// Settings of this plate only: bed type, print sequence, order and mapping of filaments, spiral mode and the like.
    pub settings: DynamicConfig,
    /// Pauses, tool changes and the like, by height.
    pub custom_gcode: CustomGcode,
    /// Front left corner of the wipe tower on the plate.
    pub tower: Option<DVec2>,
    pub thumbnails: Option<Shared<Thumbnails>>,
    /// How to read the print, if it is one for calibration.
    pub trial: Option<Trial>,
}

/// Pictures of a plate as PNG files.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Thumbnails {
    pub plate: Option<Arc<[u8]>>,
    pub no_light: Option<Arc<[u8]>>,
    pub top: Option<Arc<[u8]>>,
    /// Each object in a colour of its own, by which printers tell them apart.
    pub pick: Option<Arc<[u8]>>,
}

impl Node for Plate {
    type Id = PlateId;

    fn id(&self) -> PlateId {
        self.id
    }
}

impl Plate {
    /// Updates everything that refers to filaments after one is removed. `map` gives the new slot of each old one.
    // Orca: PartPlate.cpp::PartPlate::on_filament_deleted, Plater.cpp::Plater::on_filaments_delete
    pub(crate) fn remap_filaments(&mut self, removed: usize, replacement: Option<usize>) {
        let number = removed as i32 + 1;
        let shifted = |n: i32| if n > number { n - 1 } else { n };
        crate::setup::drop_filament_slot(&mut self.settings, removed);

        if let Some(trial) = &mut self.trial {
            match trial.filament {
                slot if slot > removed => trial.filament -= 1,
                // What it was for is gone.
                slot if slot == removed => self.trial = None,
                _ => {}
            }
        }

        let first = self.settings.get(keys::PROJECT_FIRST_LAYER_FILAMENT_ORDER).unwrap_or_default();
        if first.iter().any(|n| *n > 0) {
            let order = first.iter().filter(|n| **n != number).map(|n| shifted(*n)).collect();
            self.settings.set(keys::PROJECT_FIRST_LAYER_FILAMENT_ORDER, order);
        }
        let other = self.settings.get(keys::PROJECT_OTHER_LAYERS_FILAMENT_ORDER).unwrap_or_default();
        let groups =
            self.settings.get(keys::PROJECT_OTHER_LAYERS_FILAMENT_ORDER_COUNT).unwrap_or(0).max(0) as usize;
        // Each group is a first and a last layer, followed by the order of the filaments.
        if groups > 0 && other.len().is_multiple_of(groups) && other.len() / groups > 2 {
            let size = other.len() / groups;
            let order = other.chunks(size).flat_map(|group| {
                let filaments = group[2..].iter().filter(|n| **n != number).map(|n| shifted(*n));
                group[..2].iter().copied().chain(filaments)
            });
            self.settings.set(keys::PROJECT_OTHER_LAYERS_FILAMENT_ORDER, order.collect());
        }

        let is_change = |kind| kind == CustomGcodeKind::ToolChange;
        let items = &mut self.custom_gcode.items;
        items.retain(|i| !is_change(i.kind) || i.extruder != number || replacement.is_some());
        for item in items.iter_mut().filter(|i| i.extruder >= number) {
            item.extruder = match replacement {
                Some(slot) if item.extruder == number => slot as i32 + 1,
                _ if item.extruder == number => 1,
                _ => item.extruder - 1,
            };
        }
    }
}

/// Where the plates are in the view and in project files, which know only one coordinate system: rows of plates that
/// continue towards the front, with gaps of a fifth of the bed.
// Orca: PartPlate.cpp::PartPlateList::compute_origin
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlateGrid {
    /// Width and depth of the bed.
    pub bed: DVec2,
    pub columns: usize,
}

impl PlateGrid {
    const GAP: f64 = 0.2;

    /// The layout of project files, about as many columns as rows.
    // Orca: PartPlate.hpp::compute_colum_count
    pub fn for_count(bed: DVec2, plates: usize) -> Self {
        Self { bed, columns: (plates as f64).sqrt().ceil().max(1.0) as usize }
    }

    /// Distance between the origins of neighbouring plates.
    pub fn stride(&self) -> DVec2 {
        self.bed * (1.0 + Self::GAP)
    }

    /// The front left corner of a plate.
    pub fn origin(&self, index: usize) -> DVec3 {
        let (row, column) = (index / self.columns, index % self.columns);
        (self.stride() * DVec2::new(column as f64, -(row as f64))).extend(0.0)
    }

    /// The plate under a point, out of `count`.
    pub fn plate_at(&self, point: DVec2, count: usize) -> Option<usize> {
        let cell = point / self.stride();
        let (column, row) = (cell.x.floor(), -cell.y.floor());
        let in_cell = point - self.stride() * cell.floor();
        let is_on_bed = in_cell.cmple(self.bed).all();
        if !is_on_bed || column < 0.0 || row < 0.0 || column >= self.columns as f64 || row > count as f64 {
            return None;
        }
        Some(row as usize * self.columns + column as usize).filter(|index| *index < count)
    }
}

#[cfg(test)]
mod tests {
    use rslicer_config::CustomGcodeItem;

    use super::*;

    #[test]
    fn grid_finds_its_plates() {
        for count in 1..=36 {
            let grid = PlateGrid::for_count(DVec2::new(256.0, 200.0), count);
            for index in 0..count {
                let origin = grid.origin(index).truncate();
                assert_eq!(grid.plate_at(origin + DVec2::new(100.0, 199.0), count), Some(index));
                assert_eq!(grid.plate_at(origin + DVec2::new(260.0, 10.0), count), None);
            }
            assert_eq!(grid.plate_at(DVec2::splat(-5.0), count), None);
        }
        let columns: Vec<_> =
            [1, 2, 3, 4, 5, 6, 7, 9, 10].map(|n| PlateGrid::for_count(DVec2::ONE, n).columns).into();
        assert_eq!(columns, [1, 2, 2, 2, 3, 3, 3, 3, 4]);
    }

    #[test]
    fn removing_a_filament_updates_orders() {
        let mut plate = Plate::default();
        plate.settings.set(keys::PROJECT_FIRST_LAYER_FILAMENT_ORDER, [3, 1, 2].into());
        plate
            .settings
            .set(keys::PROJECT_OTHER_LAYERS_FILAMENT_ORDER, [2, 5, 3, 1, 2, 6, 100, 2, 1, 3].into());
        plate.settings.set(keys::PROJECT_OTHER_LAYERS_FILAMENT_ORDER_COUNT, 2);
        let item = |kind, extruder| CustomGcodeItem { kind, extruder, ..Default::default() };
        use CustomGcodeKind::{Pause, ToolChange};
        plate.custom_gcode.items = vec![item(ToolChange, 2), item(ToolChange, 3), item(Pause, 1)];
        let mut other = plate.clone();
        plate.remap_filaments(1, None);
        assert_eq!(*plate.settings.get(keys::PROJECT_FIRST_LAYER_FILAMENT_ORDER).unwrap(), [2, 1]);
        assert_eq!(
            *plate.settings.get(keys::PROJECT_OTHER_LAYERS_FILAMENT_ORDER).unwrap(),
            [2, 5, 2, 1, 6, 100, 1, 2]
        );
        assert_eq!(plate.custom_gcode.items, [item(ToolChange, 2), item(Pause, 1)]);
        other.remap_filaments(1, Some(0));
        assert_eq!(other.custom_gcode.items, [item(ToolChange, 1), item(ToolChange, 2), item(Pause, 1)]);
    }
}
