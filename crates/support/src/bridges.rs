//! Which overhangs lines can span without support.

use rslicer_geometry::{
    Area, AreaOps, BridgeDetector, EPSILON, ExPolygonRef, Keep, MITER, MultiPolygon, Path, Point, Polygon,
    SegmentTree, mm_to_units_f64,
};
use rslicer_print::{FlowRole, LayerId, ObjectContext};

use crate::SupportInput;
use crate::util::SQUARE;

/// What a bridge is made of. Lengths are in mm.
#[derive(Clone, Copy, Debug)]
pub struct Lines {
    /// Width of a line where it bridges.
    pub width: f64,
    /// Longest bridge that counts. Infill has to be shorter than this along X and Y.
    pub longest: f64,
    /// Number of walls.
    pub walls: usize,
    /// Distance from the outline to the middle of the outermost wall.
    pub first_wall: f64,
    /// Distance between walls.
    pub spacing: f64,
}

/// The parts of `area` that are made of lines between two ends resting on `lower`: walls that go straight across, and all
/// infill.
// Orca: SupportMaterial.cpp::remove_bridges_from_contacts, PrintObject.cpp::PrintObject::remove_bridges_from_contacts.
// There, walls and bridging infill are looked up in their toolpaths.
pub fn bridged(area: &impl Area, lower: &MultiPolygon, lines: Lines) -> MultiPolygon {
    let [width, longest, first_wall, spacing] =
        [lines.width, lines.longest, lines.first_wall, lines.spacing].map(mm_to_units_f64);
    // Narrow rims are slopes, or a rough outline.
    let parts = area.difference(lower).opened(0.25 * width);
    if parts.is_empty() {
        return MultiPolygon::new();
    }
    let area: MultiPolygon = area.merged().iter().filter(|a| a.overlaps(&parts)).collect();
    let mut out = Vec::new();
    let held = lower.offset_with(0.5 * width, SQUARE);
    let ends = SegmentTree::from(lower);
    for wall in 0..lines.walls {
        let middle = area.offset(-first_wall - wall as f64 * spacing);
        for ring in middle.rings() {
            let Some(start) = ring.iter().position(|&p| held.contains(p)) else { continue };
            let mut path: Vec<Point> = ring[start..].iter().chain(&ring[..=start]).copied().collect();
            path.dedup();
            let pieces = held.clip_paths([Path::new(&path)], Keep::Outside);
            out.extend(pieces.iter().filter_map(|p| thread(p, width, longest, &ends)));
        }
    }
    let wall_width = if lines.walls > 0 { first_wall + (lines.walls as f64 - 0.5) * spacing } else { 0.0 };
    // What is narrower than a line is left to the walls.
    let infill = area.offset_twice(-wall_width - 0.5 * spacing, 0.5 * spacing, MITER);
    for part in parts.iter() {
        let own = part.intersection(&infill);
        // Infill goes over the walls that the bridge lands on.
        let lands = part.offset(wall_width).intersection(&infill);
        let fits = |a: ExPolygonRef| {
            let size = a.bounds().size().as_f64();
            size.x < longest && size.y < longest
        };
        if own.is_empty() || !lands.iter().all(fits) {
            continue;
        }
        let detector = BridgeDetector::new(&part, lower, width);
        let bridge = detector.best_angle().map_or_else(MultiPolygon::new, |angle| detector.coverage(angle));
        // Infill that is held at one end only is no bridge.
        if own.difference(&bridge).area() < 0.5 * own.area() {
            // Together with the lines it leaves no cracks.
            out.push(own.offset(0.5 * spacing));
        }
    }
    out.merged()
}

/// The area under a wall if it is straight and has something below both ends.
fn thread(path: &Path, width: f64, longest: f64, ends: &SegmentTree) -> Option<MultiPolygon> {
    let (&a, &b) = (path.first()?, path.last()?);
    let along = (b - a).as_f64();
    let length = along.length();
    if length < 1.0 || length + 2.0 * width > longest {
        return None;
    }
    let along = along / length;
    let is_straight = path.iter().all(|&p| along.perp_dot((p - a).as_f64()).abs() < f64::from(EPSILON));
    let (from, to) = (a.as_f64() - along * width, b.as_f64() + along * width);
    if !is_straight || !ends.contains(Point::from_f64(from)) || !ends.contains(Point::from_f64(to)) {
        return None;
    }
    let side = along.perp() * (width / 2.0 + 1.0);
    let corners = [from - side, to - side, to + side, from + side].map(Point::from_f64);
    Some(Polygon::new(corners.to_vec()).merged())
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
        let lines = |longest: f64| Lines { width: 0.45, longest, walls: 2, first_wall: 0.2, spacing: 0.4 };
        let bridged = |longest: f64| super::bridged(&deck, &piers, lines(longest));
        let gap = rect(5.0, 0.0, 13.0, 5.0);
        assert!(gap.difference(&bridged(f64::INFINITY).offset(100.0)).is_empty());
        assert!(!bridged(10.0).is_empty());
        assert!(bridged(7.0).is_empty());
        // The infill is too long now, but the walls are not.
        let walls = bridged(9.5);
        assert!(!walls.is_empty() && walls.intersection(&rect(0.0, 1.0, 20.0, 4.0)).is_empty());
        assert!(super::bridged(&deck, &rect(0.0, 0.0, 5.0, 5.0), lines(f64::INFINITY)).is_empty());
    }
}
