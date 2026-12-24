//! Which overhangs lines can span without support.

use rslicer_geometry::{Area, AreaOps, BridgeDetector, MultiPolygon, mm_to_units_f64};
use rslicer_print::{FlowRole, LayerId, ObjectContext};

use crate::SupportInput;
use crate::util::add;

/// The parts of `area` that hang between two ends resting on `lower`, for lines `spacing` mm apart.
///
/// Areas that extend further than `longest` mm along X or Y do not count.
// Orca: SupportMaterial.cpp::remove_bridges_from_contacts, PrintObject.cpp::PrintObject::remove_bridges_from_contacts.
// There, walls and bridging infill are looked up in their toolpaths.
pub fn bridged(area: &impl Area, lower: &MultiPolygon, spacing: f64, longest: f64) -> MultiPolygon {
    let spacing = mm_to_units_f64(spacing);
    let longest = mm_to_units_f64(longest);
    let mut out = MultiPolygon::new();
    // Narrow rims are slopes, or a rough outline.
    for part in area.difference(lower).opened(0.25 * spacing).iter() {
        let size = part.bounds().size().as_f64();
        if size.x >= longest || size.y >= longest {
            continue;
        }
        let detector = BridgeDetector::new(&part, lower, spacing);
        if let Some(angle) = detector.best_angle() {
            add(&mut out, detector.coverage(angle));
        }
    }
    out
}

/// The part of a layer that is printed as a bridge: what reaches further than half a wall over the layer below.
// Orca: SupportMaterial.cpp::SupportMaterialInternal::has_bridging_extrusions, which looks at walls and infill.
pub fn overhanging(object: &ObjectContext, input: &SupportInput, layer: usize) -> MultiPolygon {
    let Some(below) = layer.checked_sub(1) else { return MultiPolygon::new() };
    let width = object.region_ids().next().and_then(|r| {
        object.flow(r, FlowRole::OuterWall, LayerId::from_index(layer)).ok().map(|f| f.width())
    });
    let width = mm_to_units_f64(width.unwrap_or(object.slicing.layer_height));
    let over = input.island(layer).difference(input.island(below));
    let bridge = over.offset(-0.5 * width);
    if bridge.is_empty() { bridge } else { bridge.offset(0.5 * width).intersection(&over) }
}

#[cfg(test)]
mod tests {
    use rslicer_geometry::{Point, Polygon, Rect};

    use super::*;

    fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> MultiPolygon {
        let corner = |x: f64, y: f64| Point::new((x * 1e5) as i32, (y * 1e5) as i32);
        Polygon::from(Rect::new(corner(x0, y0), corner(x1, y1))).merged()
    }

    #[test]
    fn needs_two_ends() {
        let deck = rect(0.0, 0.0, 20.0, 5.0);
        let piers = rect(0.0, 0.0, 5.0, 5.0).union(&rect(13.0, 0.0, 20.0, 5.0));
        let gap = rect(5.0, 0.0, 13.0, 5.0);
        assert!(gap.difference(&bridged(&deck, &piers, 0.4, f64::INFINITY).offset(100.0)).is_empty());
        assert!(!bridged(&deck, &piers, 0.4, 10.0).is_empty());
        assert!(bridged(&deck, &piers, 0.4, 7.0).is_empty());
        assert!(bridged(&deck, &rect(0.0, 0.0, 5.0, 5.0), 0.4, f64::INFINITY).is_empty());
    }
}
