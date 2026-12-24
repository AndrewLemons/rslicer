use rslicer_geometry::{AreaOps, Join, MultiPolygon, Polygon, fill_narrow_corners};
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
