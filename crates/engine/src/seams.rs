//! Hands the shape of objects to the search for seams.

use rslicer_mesh::Paint;
use rslicer_model::{PartKind, SeamModifier};
use rslicer_plan::seam::{Seams, Surface, SurfacePart, Visibility, Zone, ZoneKind};
use rslicer_print::{Job, SliceError};

use crate::PrintObject;
use crate::print::Finished;

/// Finds the seams of an object from its walls, its shape, and the paint and zones on it.
pub(crate) fn find_seams(job: &Job, finished: &Finished, object: &PrintObject) -> Result<Seams, SliceError> {
    let surface = surface_of(object);
    let made;
    let visibility = match &finished.visibility {
        Some(visibility) => visibility,
        None => {
            made = Visibility::new(job, &surface, finished.context.config.seam.position)?;
            &made
        }
    };
    Seams::new(job, &finished.context, &finished.layers, &surface, visibility)
}

/// Looks at an object from outside for [`find_seams`], which may be done before it has walls.
pub(crate) fn find_visibility(job: &Job, object: &PrintObject) -> Result<Visibility, SliceError> {
    Visibility::new(job, &surface_of(object), object.config.seam.position)
}

fn surface_of(object: &PrintObject) -> Surface<'_> {
    let mut surface = Surface::default();
    for (i, part) in object.object.parts.iter().enumerate() {
        let (mesh, transform) = (&*part.mesh, object.part_transform(i));
        match part.kind {
            PartKind::Solid | PartKind::Negative => {
                let paint: &Paint = &part.seams;
                surface.parts.push(SurfacePart {
                    mesh,
                    transform,
                    is_hole: part.kind == PartKind::Negative,
                    paint,
                });
            }
            PartKind::Seam(kind) => {
                let kind = match kind {
                    SeamModifier::Center => ZoneKind::Center,
                    SeamModifier::Left => ZoneKind::Left,
                    SeamModifier::Right => ZoneKind::Right,
                    SeamModifier::Enforced => ZoneKind::Enforced,
                    SeamModifier::Blocked => ZoneKind::Blocked,
                    SeamModifier::Neutral => ZoneKind::Neutral,
                };
                surface.zones.push(Zone { name: &part.name, mesh, transform, kind });
            }
            PartKind::Modifier | PartKind::SupportBlocker | PartKind::SupportEnforcer => (),
        }
    }
    surface
}
