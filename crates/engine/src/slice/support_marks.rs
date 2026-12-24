//! Where the user wants support, and where not.

use rslicer_geometry::{AreaOps, MultiPolygon, Point, Vector, mm_to_units};
use rslicer_mesh::{SliceParams, slice, slice_slabs};
use rslicer_print::{Job, ObjectContext, SliceError};

use super::{Phases, append};
use crate::plate::PrintObject;
use crate::snapshot::{BLOCKED, ENFORCED};
use rslicer_model::PartKind;

/// Volumes and painting that force or forbid support, by layer. Each list is empty if nothing of its kind is there.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SupportMarks {
    pub enforcers: Vec<MultiPolygon>,
    pub blockers: Vec<MultiPolygon>,
    /// Middles of vertical triangles painted as enforcers, which have no area on any layer, and where they face.
    pub enforced_points: Vec<Vec<(Point, Vector)>>,
}

/// Finds the marks for the layers of a sliced object.
// Orca: PrintObjectSlice.cpp::PrintObject::slice_support_volumes,
// PrintObject.cpp::PrintObject::project_and_append_custom_facets
pub fn support_marks(
    job: &Job,
    context: &ObjectContext,
    object: &PrintObject,
) -> Result<SupportMarks, SliceError> {
    let phases = Phases::silent(job);
    let zs: Vec<f32> = context.plan.layers().iter().map(|l| l.slice_z as f32).collect();
    let mut marks = SupportMarks::default();
    let add = |to: &mut Vec<MultiPolygon>, areas: Vec<MultiPolygon>| {
        if areas.iter().any(|a| !a.is_empty()) {
            to.resize(zs.len(), MultiPolygon::new());
            to.iter_mut().zip(areas).filter(|(_, a)| !a.is_empty()).for_each(|(to, area)| append(to, area));
        }
    };
    for (i, part) in object.object.parts.iter().enumerate() {
        let transform = object.part_transform(i);
        let mesh = &part.mesh;
        match part.kind {
            PartKind::SupportEnforcer | PartKind::SupportBlocker => {
                let params = SliceParams { transform, ..SliceParams::default() };
                let areas = phases.mesh(0..0, |monitor| slice(mesh, &zs, &params, monitor))?;
                let enforces = part.kind == PartKind::SupportEnforcer;
                add(if enforces { &mut marks.enforcers } else { &mut marks.blockers }, areas);
            }
            PartKind::Solid => {
                if part.supports.is_empty() {
                    continue;
                }
                let facets = part.supports.facets(mesh);
                for (state, to) in [(ENFORCED, &mut marks.enforcers), (BLOCKED, &mut marks.blockers)] {
                    let patch = facets.joined_patch(state).mesh;
                    if patch.is_empty() {
                        continue;
                    }
                    add(
                        to,
                        phases.mesh(0..0, |monitor| slice_slabs(&patch, &zs, &transform, monitor))?.bottom,
                    );
                    if state != ENFORCED {
                        continue;
                    }
                    for t in 0..patch.triangles().len() {
                        let corners = patch.corners(t).map(|p| transform.transform_point3(p.as_dvec3()));
                        let [a, b, c] = corners.map(|p| Point::new(mm_to_units(p.x), mm_to_units(p.y)));
                        // A vertical triangle has no area seen from above, and one that shrinks to a point has none.
                        if rslicer_geometry::cross3(a, b, c) != 0 || (a == b && b == c) {
                            continue;
                        }
                        let middle = (corners[0] + corners[1] + corners[2]) / 3.0;
                        // Nothing can support the first layer.
                        let layer = zs.partition_point(|z| f64::from(*z) < middle.z);
                        if (1..zs.len()).contains(&layer) {
                            marks.enforced_points.resize(zs.len(), Vec::new());
                            let normal = (corners[1] - corners[0]).cross(corners[2] - corners[0]).normalize();
                            marks.enforced_points[layer].push((
                                Point::from_mm(middle.truncate()),
                                Vector::from_mm(normal.truncate()),
                            ));
                        }
                    }
                }
            }
            PartKind::Negative | PartKind::Modifier | PartKind::Seam(_) => {}
        }
    }
    for areas in [&mut marks.enforcers, &mut marks.blockers] {
        *areas = phases
            .layers(0..0, std::mem::take(areas), |_, a| Ok(if a.len() > 1 { a.merged() } else { a }))?;
    }
    Ok(marks)
}
