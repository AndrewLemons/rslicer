use rslicer_geometry::{AreaIndex, AreaOps, Join, MultiPolygon, Point, Polygon, Rect, fill_narrow_corners};
use rslicer_print::LayerPlan;

/// Corners of support areas are cut, not mitered: they face the object, where a long spike would touch it.
// Orca: SUPPORT_SURFACES_OFFSET_PARAMETERS
pub const SQUARE: Join = Join::Square;

/// Joins what [`Join`] lets grow apart: fills cracks and sharp inward corners up to `width` units wide.
// Orca: MutablePolygon.hpp::smooth_outward(ExPolygons)
pub fn smooth_outward(area: &MultiPolygon, width: f64) -> MultiPolygon {
    let rings: Vec<Polygon> = area
        .rings()
        .filter_map(|ring| {
            let mut ring = ring.to_polygon();
            fill_narrow_corners(&mut ring, width);
            ring.is_valid().then_some(ring)
        })
        .collect();
    rings.merged()
}

/// Adds `areas` to `to`. Cheap if either is empty.
pub fn add(to: &mut MultiPolygon, areas: MultiPolygon) {
    if to.is_empty() {
        *to = areas;
    } else if !areas.is_empty() {
        *to = to.union(&areas);
    }
}

/// Takes `areas` away from `from`.
pub fn cut(from: &mut MultiPolygon, areas: &MultiPolygon) {
    if !from.is_empty() && !areas.is_empty() {
        *from = from.difference(areas);
    }
}

/// How far the bed's tilt moves gravity sideways, per mm of height.
// Orca: SupportCommon.cpp::build_plate_tilt_slope
pub fn tilt(print: &rslicer_config::PrintConfig) -> Option<[f64; 2]> {
    let slope = |degrees: f64| degrees.clamp(-89.0, 89.0).to_radians().tan();
    let tilt = [slope(print.belt.build_plate_tilt_y), slope(print.belt.build_plate_tilt_x)];
    tilt.iter().any(|s| s.abs() > rslicer_geometry::EPSILON_MM).then_some(tilt)
}

/// The object layer whose top is nearest to `gap` mm below the bottom of `layer`, or above its top.
///
/// Used where support has to have the object's layer heights, so that the gap is a whole number of layers.
// Orca: SupportMaterial.cpp::sync_gap_with_object_layer
pub fn layer_across_gap(plan: &LayerPlan, layer: usize, gap: f64, below: bool) -> usize {
    let layers = plan.layers();
    let last = layers.len() - 1;
    let step = |i: usize| if below { i.checked_sub(1) } else { (i < last).then_some(i + 1) };
    let back = |i: usize| if below { i + 1 } else { i - 1 };
    let Some(mut skipped) = step(layer) else { return layer };
    if gap <= 0.0 {
        return if below { step(skipped).unwrap_or(skipped) } else { skipped };
    }
    let mut total = layers[skipped].height;
    while total < gap {
        let Some(next) = step(skipped) else { break };
        skipped = next;
        total += layers[skipped].height;
    }
    // The gap may be too large now. One layer less can be closer.
    if (total - layers[skipped].height - gap).abs() < (total - gap).abs() {
        skipped = back(skipped);
    }
    step(skipped).unwrap_or(skipped)
}

/// `area` without `obstacle`. Much faster than a plain difference if the area is small and the obstacle large.
// Orca: ClipperUtils.cpp::diff_clipped
pub fn cut_locally(area: &MultiPolygon, obstacle: &MultiPolygon) -> MultiPolygon {
    let near = clipped(obstacle, area.bounds().inflated(100.0));
    if near.is_empty() { area.clone() } else { area.difference(&near) }
}

/// The same for obstacles from which many areas are cut.
pub fn cut_near(area: &MultiPolygon, obstacle: &AreaIndex) -> MultiPolygon {
    cut_locally(area, &obstacle.within(area.bounds().inflated(100.0)))
}

/// The outlines inside a rectangle, closed along its sides.
// Orca: ClipperUtils.cpp::clip_clipper_polygons_with_subject_bbox
pub fn clipped(area: &MultiPolygon, rect: Rect) -> Vec<Polygon> {
    let sides: [(bool, i32, bool); 4] = [
        (true, rect.min.x, false),
        (true, rect.max.x, true),
        (false, rect.min.y, false),
        (false, rect.max.y, true),
    ];
    let mut out = Vec::new();
    let (mut from, mut to): (Vec<Point>, Vec<Point>) = (Vec::new(), Vec::new());
    for ring in area.rings() {
        let bounds = ring.bounds();
        if !bounds.intersects(rect) {
            continue;
        }
        from.clear();
        from.extend_from_slice(ring);
        if !rect.contains_rect(bounds) {
            for (by_x, limit, upper) in sides {
                let value = |p: Point| if by_x { p.x } else { p.y };
                let inside = |p: Point| if upper { value(p) <= limit } else { value(p) >= limit };
                to.clear();
                let Some(&last) = from.last() else { break };
                let mut before = last;
                for &p in &from {
                    if inside(p) != inside(before) {
                        let t = f64::from(limit - value(before)) / f64::from(value(p) - value(before));
                        let mut cut = before.lerp(p, t);
                        *(if by_x { &mut cut.x } else { &mut cut.y }) = limit;
                        to.push(cut);
                    }
                    if inside(p) {
                        to.push(p);
                    }
                    before = p;
                }
                std::mem::swap(&mut from, &mut to);
            }
        }
        if from.len() >= 3 {
            out.push(Polygon::from(from.clone()));
        }
    }
    out
}

/// `p`, or the nearest point on the outline of `area` if it is outside.
// Orca: TreeSupport3D.cpp::move_inside_if_outside
pub fn into_area(area: &MultiPolygon, p: Point) -> Point {
    if area.contains(p) {
        return p;
    }
    let nearest = area.rings().filter_map(|r| r.closest_point(p)).min_by_key(|n| n.1.distance_sq(p));
    nearest.map_or(p, |n| n.1)
}
