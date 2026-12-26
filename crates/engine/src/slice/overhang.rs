//! Turns steep overhangs into cones that print without support.

use rslicer_geometry::{AreaOps, EPSILON, ExPolygon, MultiPolygon, UNITS_PER_MM, mm_to_units_f64};
use rslicer_print::{Job, ObjectContext, SliceError};

use super::{Regions, merged};

/// Extends each layer so that the one above it nowhere reaches further than the angle allows.
// Orca: PrintObjectSlice.cpp::PrintObject::apply_conical_overhang
pub fn make_printable(job: &Job, context: &ObjectContext, layers: &mut [Regions]) -> Result<(), SliceError> {
    let overhang = &context.config.overhang;
    let angle = overhang.make_printable.max_angle;
    let enabled: Vec<bool> =
        context.regions.iter().map(|r| r.config.overhang.make_printable.enabled).collect();
    if angle == 90.0 || !enabled.contains(&true) {
        return Ok(());
    }
    let reach = mm_to_units_f64(angle.to_radians().tan() * context.config.layer.height);
    let max_hole = overhang.make_printable.max_hole_area * UNITS_PER_MM * UNITS_PER_MM;
    let gap = f64::from(EPSILON);
    for i in (0..layers.len().saturating_sub(1)).rev() {
        job.check()?;
        let (below, above) = layers.split_at_mut(i + 1);
        let (layer, upper) = (&mut below[i], &above[0]);
        let is_affected = layer.iter().zip(&enabled).any(|(r, enabled)| *enabled && !r.is_empty());
        if !is_affected || upper.iter().all(MultiPolygon::is_empty) {
            continue;
        }
        let current = merged(context, layer, gap);
        let mut cone = merged(context, upper, gap);
        // The layer above closes these holes, for instance recessed screw heads. They are to stay open.
        let mut closed = MultiPolygon::new();
        for hole in current.iter().flat_map(|a| a.holes()).filter(|h| h.area().abs() < max_hole) {
            let mut hole = ExPolygon::new(hole.to_polygon());
            hole.fix_orientation();
            if hole.difference(&cone).is_empty() {
                closed.push(hole.as_ref());
            }
        }
        if !closed.is_empty() {
            cone = cone.difference(&closed);
        }
        let cone = cone.offset(-reach);
        for region in (0..layer.len()).filter(|r| enabled[*r]) {
            let part = upper[region].intersection(&cone);
            let added: MultiPolygon = part.iter().filter(|a| !a.difference(&current).is_empty()).collect();
            if added.is_empty() {
                continue;
            }
            layer[region] = layer[region].union(&added);
            let added = added.snug();
            for other in (0..layer.len()).filter(|r| *r != region) {
                if !layer[other].is_empty() {
                    layer[other] = layer[other].difference(&added);
                }
            }
        }
    }
    Ok(())
}
