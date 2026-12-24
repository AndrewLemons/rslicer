//! Changing the meshes of an object as a whole.

use std::sync::Arc;

use rslicer_geometry::glam::{DAffine3, DVec3};
use rslicer_mesh::{Monitor, NONE, RepairReport, Simplify};

use super::EditError;
use crate::object::Unit;
use crate::{Object, Origin, Painting, PartId, SharedMesh};

/// What unit an object without one was probably drawn in, judging by how tiny it is in millimetres.
// Orca: Model.cpp::Model::looks_like_saved_in_meters, looks_like_imperial_units
pub fn guess_unit(object: &Object) -> Unit {
    match object.volume() {
        v if v <= 0.0 => Unit::Millimeter,
        // A cube of 0.2 units, and one of 2.
        v if v < 0.008 => Unit::Meter,
        v if v < 8.0 => Unit::Inch,
        _ => Unit::Millimeter,
    }
}

/// Takes the numbers in the meshes of an object as another unit than before. The object grows or shrinks around the place
/// it stands on, and everything attached to it does the same.
// Orca: Model.cpp::ModelObject::convert_units
pub fn rescale_unit(object: &Object, unit: Unit) -> Object {
    let mut object = object.clone();
    let factor = |from: Unit| unit.in_mm() / from.in_mm();
    let whole = object.solids().next().map_or(1.0, |p| factor(p.origin.unit));
    if whole == 1.0 {
        return object;
    }
    object.parts.edit_where(
        |_| true,
        |part| {
            part.transform = DAffine3::from_scale(DVec3::splat(whole)) * part.transform;
            part.origin.unit = unit;
        },
    );
    object.brim_ears.iter_mut().for_each(|ear| ear.position *= whole);
    // Heights of layers would leave the printable range.
    object.layer_heights = Default::default();
    for range in &mut object.height_ranges {
        (range.from, range.to) = (range.from * whole, range.to * whole);
    }
    object
}

/// Exchanges the mesh of a part, for example after its file changed. The middle of the bounds stays. Painting stays where
/// the new mesh has the same triangles.
// Orca: Plater.cpp::Plater::priv::replace_volume_with_stl
pub fn replace_mesh(
    object: &Object,
    part: PartId,
    mesh: impl Into<SharedMesh>,
    origin: Origin,
) -> Result<Object, EditError> {
    let mut object = object.clone();
    let new = object.parts.get_mut(part).ok_or(EditError::NoSuchPart(part))?;
    let mesh = mesh.into();
    // Coordinates in a file mean the same as in its older version.
    let is_new_version = new.origin.file.is_some() && new.origin.file == origin.file;
    if !is_new_version && !mesh.is_empty() && !new.mesh.is_empty() {
        let (old, now) = (new.mesh.bounds().center().as_dvec3(), mesh.bounds().center().as_dvec3());
        new.transform *= DAffine3::from_translation(old - now);
    }
    if mesh.triangles() != new.mesh.triangles() {
        new.paint = Painting::default();
        new.texture = None;
    }
    (new.mesh, new.origin, new.emboss, new.cut) = (mesh, origin, None, None);
    object.recenter_in_place();
    Ok(object)
}

/// Makes the transform of the first copy the shape of the object, so that all its copies are upright and unscaled. Other
/// copies keep their difference to the first.
// Orca: Model.cpp::ModelObject::bake_xy_rotation_into_meshes
pub fn bake(object: &Object) -> Result<Object, EditError> {
    let mut object = object.clone();
    let Some(first) = object.instances.first() else { return Ok(object) };
    let by = DAffine3 { translation: DVec3::ZERO, ..first.transform };
    let back = by.inverse();
    if !back.is_finite() {
        return Err(EditError::NothingLeft);
    }
    object.parts.edit_where(|_| true, |part| part.transform = by * part.transform);
    object.brim_ears.iter_mut().for_each(|ear| ear.position = by.transform_point3(ear.position));
    object.instances.edit_where(|_| true, |i| i.transform *= back);
    object.recenter_in_place();
    Ok(object)
}

/// Reduces the triangles of a part, up to these limits for its mesh. Its painting is lost, as the surface moves.
// Orca: GLGizmoSimplify.cpp::GLGizmoSimplify::apply_simplify
pub fn simplify(
    object: &Object,
    part: PartId,
    limits: Simplify,
    monitor: Monitor,
) -> Result<Object, EditError> {
    let mut object = object.clone();
    let part = object.parts.get_mut(part).ok_or(EditError::NoSuchPart(part))?;
    let (mesh, _) = rslicer_mesh::simplify(&part.mesh, limits, monitor)?;
    if mesh.is_empty() {
        return Err(EditError::NothingLeft);
    }
    part.mesh = mesh.into();
    part.paint = Painting::default();
    (part.emboss, part.texture) = (None, None);
    object.recenter_in_place();
    Ok(object)
}

/// What [`repair`] did to each part it changed.
pub type Repairs = Vec<(PartId, RepairReport)>;

/// Closes and orients the meshes of the solid and negative parts. Painting stays. `None` if they are all fine.
// Orca: MeshRepair.cpp, GUI_ObjectList.cpp::ObjectList::fix_through_cgal
pub fn repair(object: &Object, monitor: Monitor) -> Result<Option<(Object, Repairs)>, EditError> {
    let mut object = object.clone();
    let mut reports = Repairs::new();
    for index in 0..object.parts.len() {
        let part = &object.parts[index];
        let Some(repaired) = rslicer_mesh::repair(&part.mesh, monitor)? else { continue };
        let mesh = Arc::new(repaired.mesh);
        let source = |t: usize| repaired.sources.get(t).filter(|s| **s != NONE).map(|s| (0, *s));
        let paint = Painting::gathered(&[(&part.mesh, &part.paint)], &mesh, source);
        reports.push((part.id, repaired.report));
        let part = object.parts.at_mut(index);
        part.mesh = mesh.into();
        part.paint = paint;
    }
    Ok((!reports.is_empty()).then_some((object, reports)))
}
