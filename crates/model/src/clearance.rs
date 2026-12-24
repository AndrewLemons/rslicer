//! Collisions between the objects on a plate.

use rslicer_config::{Lookup, keys};
use rslicer_geometry::{AreaOps, Join, MultiPolygon, Polygon, Rect};

use crate::bed::{Footprint, hull_from_above};
use crate::{Document, InstanceId, PlateId};

/// A problem between copies on a plate.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Clash<Id = InstanceId> {
    /// The second is so close to the first that the toolhead hits one while it prints the other.
    TooClose(Id, Id),
    /// Taller than the toolhead can pass when it prints the next ones; the limit is in mm.
    TooTall(Id, f64),
}

/// Pairs of copies on a plate that overlap as seen from above. Holes and overhangs are taken into account, but not whether
/// one fits under the other.
pub fn overlaps(document: &Document, plate: PlateId) -> Vec<(InstanceId, InstanceId)> {
    let copies: Vec<_> = document.on_plate(plate).filter(|(_, i)| i.printable).collect();
    let footprints: Vec<_> = copies.iter().map(|(o, i)| Footprint::new(o, &i.transform)).collect();
    let mut silhouettes: Vec<Option<MultiPolygon>> = vec![None; copies.len()];
    let mut out = Vec::new();
    for b in 0..copies.len() {
        for a in 0..b {
            if !footprints[a].bounds.intersects(&footprints[b].bounds) {
                continue;
            }
            for i in [a, b] {
                silhouettes[i].get_or_insert_with(|| footprints[i].silhouette());
            }
            if let (Some(first), Some(second)) = (&silhouettes[a], &silhouettes[b])
                && first.overlaps(second)
            {
                out.push((copies[a].1.id, copies[b].1.id));
            }
        }
    }
    out
}

/// The room that a toolhead needs when objects are printed one after the other, in mm.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SequentialClearance {
    /// Radius of the toolhead around the nozzle.
    pub radius: f64,
    /// From the nozzle up to the rod or gantry, which spans the bed along X.
    pub rod: f64,
    /// From the nozzle up to the lid.
    pub lid: f64,
    pub printable_height: f64,
    /// From the nozzle up to the wide part of the toolhead. Lower objects only have to stay clear of the nozzle.
    pub nozzle: f64,
    /// How far skirts around each object reach.
    pub skirt: f64,
}

/// The widest nozzle tip, in mm.
// Orca: libslic3r.h::MAX_OUTER_NOZZLE_DIAMETER
const NOZZLE_DIAMETER: f64 = 4.0;
/// Leaves room for rounding, so that objects arranged at exactly the clearance are fine.
const TOLERANCE: f64 = 0.1;

impl SequentialClearance {
    pub fn of(printer: &impl Lookup, skirt: f64) -> Self {
        Self {
            // Orca names the diameter a radius.
            radius: 0.5 * printer.get_or_default(keys::EXTRUDER_CLEARANCE_RADIUS),
            rod: printer.get_or_default(keys::EXTRUDER_CLEARANCE_HEIGHT_TO_ROD),
            lid: printer.get_or_default(keys::EXTRUDER_CLEARANCE_HEIGHT_TO_LID),
            printable_height: printer.get_or_default(keys::PRINTABLE_HEIGHT),
            nozzle: printer.get_or_default(keys::NOZZLE_HEIGHT),
            skirt,
        }
    }
}

/// Checks whether the copies on a plate can be printed one after the other, in the order of the document.
// Orca: Print.cpp::Print::sequential_print_clearance_valid
pub fn sequence_clashes(document: &Document, plate: PlateId, clearance: &SequentialClearance) -> Vec<Clash> {
    let copies = document.on_plate(plate).filter(|(_, i)| i.printable).map(|(object, instance)| {
        let (hull, bounds) = hull_from_above(object, &instance.transform);
        CopyOutline { id: instance.id, hull, height: bounds.max.z }
    });
    clashes(&copies.filter(|c| !c.hull.is_empty()).collect::<Vec<_>>(), clearance)
}

/// What a copy takes up on the plate, for [`clashes`].
#[derive(Clone, Debug)]
pub struct CopyOutline<Id = InstanceId> {
    pub id: Id,
    /// Convex, from above.
    pub hull: Polygon,
    pub height: f64,
}

/// [`sequence_clashes`] for outlines from elsewhere, in the order in which they are printed.
pub fn clashes<Id: Copy>(copies: &[CopyOutline<Id>], clearance: &SequentialClearance) -> Vec<Clash<Id>> {
    let units = |mm: f64| mm * rslicer_geometry::UNITS_PER_MM;
    let is_short = copies.iter().all(|c| c.height < clearance.nozzle);
    let reach = if is_short {
        (0.5 * NOZZLE_DIAMETER).max(clearance.skirt)
    } else {
        clearance.radius + clearance.skirt
    };
    let grown = |c: &CopyOutline<Id>| {
        c.hull.offset_with(units(reach - TOLERANCE), Join::Round { tolerance: units(0.1) })
    };
    let zones: Vec<MultiPolygon> = copies.iter().map(grown).collect();
    let bounds: Vec<Rect> = zones.iter().map(MultiPolygon::bounds).collect();
    let mut out = Vec::new();
    for b in 0..copies.len() {
        for a in 0..b {
            if bounds[a].intersects(bounds[b]) && zones[a].overlaps(&zones[b]) {
                out.push(Clash::TooClose(copies[a].id, copies[b].id));
            }
        }
    }
    for (index, copy) in copies.iter().enumerate() {
        let own = copy.hull.bounds();
        let later = &bounds[index + 1..];
        // The rod passes over this copy while something further along X is printed.
        let is_under_rod = later.iter().any(|other| own.min.y.max(other.min.y) < own.max.y.min(other.max.y));
        let limit = if is_under_rod {
            clearance.rod
        } else if later.is_empty() {
            clearance.printable_height
        } else {
            clearance.lid
        };
        if copy.height > limit {
            out.push(Clash::TooTall(copy.id, limit));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use rslicer_geometry::Point;
    use rslicer_geometry::glam::DVec2;

    use super::*;

    // Orca: test_sequential_clearance.cpp

    /// 5 mm along X and 10 mm along Y.
    fn copy(id: u32, x: f64, y: f64, height: f64) -> CopyOutline {
        let corner = |dx, dy| Point::from_mm(DVec2::new(x + dx, y + dy));
        let hull = [corner(0.0, 0.0), corner(5.0, 0.0), corner(5.0, 10.0), corner(0.0, 10.0)];
        CopyOutline { id: InstanceId(id), hull: hull.into_iter().collect(), height }
    }

    fn too_tall(copies: &[CopyOutline]) -> Vec<(u32, f64)> {
        let clearance = SequentialClearance {
            radius: 0.1,
            rod: 10.0,
            lid: 30.0,
            printable_height: 200.0,
            nozzle: 0.0,
            skirt: 0.0,
        };
        let tall = |c: Clash| match c {
            Clash::TooTall(id, limit) => Some((id.0, limit)),
            Clash::TooClose(..) => None,
        };
        clashes(copies, &clearance).into_iter().filter_map(tall).collect()
    }

    #[test]
    fn printing_order_decides_who_is_too_tall() {
        for y in [-20.0, 20.0] {
            assert_eq!(too_tall(&[copy(1, 20.0, 0.0, 50.0), copy(2, 0.0, y, 50.0)]), [(1, 30.0)]);
        }
    }

    #[test]
    fn chains_of_rows() {
        let copies = [copy(1, 20.0, 0.0, 50.0), copy(2, 10.0, 8.0, 50.0), copy(3, 0.0, 16.0, 50.0)];
        assert_eq!(too_tall(&copies), [(1, 10.0), (2, 10.0)]);
    }

    #[test]
    fn the_rod_matters_within_a_row() {
        for (y, limit) in [(9.0, 10.0), (10.0, 30.0), (11.0, 30.0)] {
            assert_eq!(too_tall(&[copy(1, 0.0, 0.0, 50.0), copy(2, 20.0, y, 50.0)]), [(1, limit)], "{y}");
        }
    }

    #[test]
    fn the_last_may_be_as_tall_as_the_printer() {
        assert_eq!(too_tall(&[]), []);
        assert_eq!(too_tall(&[copy(1, 0.0, 0.0, 200.0)]), []);
        assert_eq!(too_tall(&[copy(1, 0.0, 0.0, 201.0)]), [(1, 200.0)]);
    }

    #[test]
    fn distance_depends_on_the_height() {
        let clearance = SequentialClearance {
            radius: 20.0,
            rod: 40.0,
            lid: 90.0,
            printable_height: 200.0,
            nozzle: 3.0,
            skirt: 0.0,
        };
        let gap = |gap: f64, height| {
            clashes(&[copy(1, 0.0, 0.0, height), copy(2, 5.0 + gap, 0.0, height)], &clearance)
        };
        let close = [Clash::TooClose(InstanceId(1), InstanceId(2))];
        assert_eq!(gap(40.0, 20.0), []);
        assert_eq!(gap(39.0, 20.0), close);
        assert_eq!(gap(4.0, 2.0), [], "the toolhead passes over low objects");
        assert_eq!(gap(3.0, 2.0), close);
    }
}
