//! Turns round holes into polygons that come out at the right size: plastic pulls the inside of a curve inwards, but not
//! the middle of a straight line.

use std::f64::consts::{PI, TAU};

use rslicer_geometry::glam::DVec2;
use rslicer_geometry::{
    EPSILON, EPSILON_MM, MultiPolygon, Point, Polygon, Ring, mm_to_units_f64, units_to_mm,
};
use rslicer_print::{FlowRole, LayerId, ObjectContext, RegionId, SliceError};

use super::Phases;
use super::compensate::Compensated;

/// Which hole of a layer something is about.
#[derive(Clone, Copy, Debug)]
struct Place {
    region: usize,
    area: usize,
    /// Ring of the area; the contour is ring 0.
    ring: usize,
}

#[derive(Clone, Copy, Debug)]
struct RoundHole {
    place: Place,
    center: Point,
    radius: f64,
    /// Limit for differences between a circle and the hole, in units.
    tolerance: f64,
}

/// Replaces round holes that go through several layers.
// Orca: PrintObject.cpp::PrintObject::_transform_hole_to_polyholes
pub fn convert(
    phases: &Phases,
    context: &ObjectContext,
    layers: Vec<Compensated>,
) -> Result<(Vec<MultiPolygon>, Vec<Vec<MultiPolygon>>), SliceError> {
    if !context.regions.iter().any(|r| r.config.walls.hole_to_polyhole) {
        return Ok(layers.into_iter().unzip());
    }
    let mut found: Vec<Vec<RoundHole>> = layers.iter().map(|(_, regions)| find(context, regions)).collect();
    let mut replaced: Vec<Vec<(Place, Polygon)>> = vec![Vec::new(); layers.len()];
    for first in 0..found.len() {
        for hole in std::mem::take(&mut found[first]) {
            let column = follow(context, &hole, first, &mut found);
            // On the bed, compensation may give a hole another size than above.
            if column.len() < 2 && first > 0 {
                continue;
            }
            let polyholes = polyholes(context, &hole);
            for (layer, place) in column {
                replaced[layer].push((place, polyholes[layer % polyholes.len()].clone()));
            }
        }
    }
    let changed =
        phases.layers(95..100, layers.into_iter().zip(replaced).collect(), |_, (layer, replaced)| {
            Ok(if replaced.is_empty() { layer } else { replace(layer, &replaced) })
        })?;
    Ok(changed.into_iter().unzip())
}

fn find(context: &ObjectContext, regions: &[MultiPolygon]) -> Vec<RoundHole> {
    let mut out = Vec::new();
    for (region, areas) in regions.iter().enumerate() {
        let walls = &context.regions[region].config.walls;
        if !walls.hole_to_polyhole {
            continue;
        }
        for (area, outline) in areas.iter().enumerate() {
            for (hole, ring) in outline.holes().enumerate() {
                let threshold = |radius: f64| walls.hole_to_polyhole_threshold.over(units_to_mm(radius));
                if let Some((center, radius, tolerance)) = as_circle(ring, threshold) {
                    out.push(RoundHole {
                        place: Place { region, area, ring: hole + 1 },
                        center,
                        radius,
                        tolerance,
                    });
                }
            }
        }
    }
    out
}

/// Centre, radius and tolerance of a ring that is round. `threshold` gives the tolerance in mm for a radius in units.
fn as_circle(ring: &Ring, threshold: impl Fn(f64) -> f64) -> Option<(Point, f64, f64)> {
    if ring.len() <= 8 {
        return None;
    }
    let mut outline = ring.to_polygon();
    outline.make_ccw();
    if !outline.is_convex() {
        return None;
    }
    let center = ring.centroid()?;
    let spread = |distances: &mut dyn Iterator<Item = f64>| {
        distances.fold((f64::INFINITY, 0.0), |(min, max): (f64, f64), d| (min.min(d), max.max(d)))
    };
    let (min, max) = spread(&mut ring.iter().map(|p| p.distance(center)));
    // The middles of the sides tell a circle from a rectangle.
    let (side_min, side_max) = spread(&mut ring.segments().map(|s| s.a.midpoint(s.b).distance(center)));
    let mean = ring.iter().map(|p| p.distance(center)).sum::<f64>() / ring.len() as f64;
    let tolerance = mm_to_units_f64(threshold(mean)).max(EPSILON.into());
    (max - min < 2.0 * tolerance && side_max - side_min < 2.0 * tolerance).then_some((center, max, tolerance))
}

/// Finds the same hole in the layers above without a gap, and takes it out of `found`.
fn follow(
    context: &ObjectContext,
    hole: &RoundHole,
    first: usize,
    found: &mut [Vec<RoundHole>],
) -> Vec<(usize, Place)> {
    let filament =
        |h: &RoundHole| context.filament(RegionId::from_index(h.place.region), FlowRole::OuterWall);
    let mut column = vec![(first, hole.place)];
    let mut top = context.plan[LayerId::from_index(first)].print_z;
    for (layer, candidates) in found.iter_mut().enumerate().skip(first + 1) {
        let span = context.plan[LayerId::from_index(layer)];
        if span.bottom_z() > top + EPSILON_MM {
            break;
        }
        let same = |other: &RoundHole| {
            filament(hole) == filament(other)
                && hole.center.distance(other.center) < hole.tolerance
                && (hole.radius - other.radius).abs() < hole.tolerance
        };
        if let Some(i) = candidates.iter().position(same) {
            column.push((layer, candidates.remove(i).place));
            top = span.print_z;
        }
    }
    column
}

/// The outlines to use in turn, as holes. Twisted ones start each layer elsewhere, so that no seam or corner runs along
/// the hole.
// Orca: PrintObject.cpp::create_polyholes
fn polyholes(context: &ObjectContext, hole: &RoundHole) -> Vec<Polygon> {
    const TWISTS: usize = 5;
    let region = RegionId::from_index(hole.place.region);
    let walls = &context.region(region).walls;
    let nozzle = context.tools.nozzle(context.filament(region, FlowRole::OuterWall)).diameter;
    let wanted = (4.0 * units_to_mm(hole.radius) * 0.4 / nozzle).round().max(3.0) as i32;
    let sides = wanted.min(walls.hole_to_polyhole_max_edges).max(3);
    let radius = hole.radius / (PI / f64::from(sides)).cos();
    let twists = if walls.hole_to_polyhole_twisted { TWISTS } else { 1 };
    // Every other twist, then the ones left out, so that corners never lie next to those of the layer below.
    let order = (0..twists).step_by(2).chain((1..twists).step_by(2));
    order
        .map(|twist| {
            let start = TAU / f64::from(sides) * twist as f64 / twists as f64;
            let corner = |i: i32| DVec2::from_angle(start + TAU * f64::from(i) / f64::from(sides)) * radius;
            let mut polygon: Polygon =
                (0..sides).map(|i| Point::from_f64(hole.center.as_f64() + corner(i))).collect();
            polygon.make_cw();
            polygon
        })
        .collect()
}

fn replace((islands, mut regions): Compensated, replaced: &[(Place, Polygon)]) -> Compensated {
    let old: Vec<Polygon> = replaced
        .iter()
        .filter_map(|(p, _)| Some(regions[p.region].get(p.area)?.ring(p.ring).to_polygon()))
        .collect();
    let swap = |areas: &MultiPolygon| {
        let mut out = MultiPolygon::new();
        for area in areas.iter() {
            out.push_rings(area.rings().map(|ring| {
                let new = old.iter().position(|o| **o == *ring);
                new.map_or(ring, |i| &*replaced[i].1)
            }));
        }
        out
    };
    let islands = swap(&islands);
    for (i, region) in regions.iter_mut().enumerate() {
        if replaced.iter().any(|(p, _)| p.region == i) {
            *region = swap(region);
        }
    }
    (islands, regions)
}

#[cfg(test)]
mod tests {
    use rslicer_geometry::{Rect, UNITS_PER_MM};

    use super::*;

    #[test]
    fn tells_circles_from_other_shapes() {
        let threshold = |_: f64| 0.01;
        let mut circle = Polygon::regular(3.0 * UNITS_PER_MM, 40);
        circle.make_cw();
        let (center, radius, _) = as_circle(&circle, threshold).unwrap();
        assert!(center.distance(Point::ZERO) < 2.0 && (radius - 3.0 * UNITS_PER_MM).abs() < 2.0);

        let mut square: Polygon = Rect::new((0, 0).into(), (400_000, 400_000).into()).into();
        square.densify(100_000.0);
        assert!(square.len() > 8 && as_circle(&square, threshold).is_none());
        let ellipse: Polygon = circle.iter().map(|p| Point::new(p.x, p.y / 2)).collect();
        assert!(as_circle(&ellipse, threshold).is_none());
        assert!(
            as_circle(&Polygon::regular(300_000.0, 8), threshold).is_none(),
            "coarse holes are meant that way"
        );
    }
}
