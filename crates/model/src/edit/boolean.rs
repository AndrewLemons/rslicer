//! Combining the parts of an object.

use std::sync::Arc;

use rslicer_geometry::TransformExt;
use rslicer_geometry::glam::DAffine3;
use rslicer_mesh::{BooleanOp, Mesh, Monitor, Operand, boolean_traced};

use super::EditError;
use crate::{Object, Origin, Painting, Part, PartId, PartKind, paint};

/// A mesh with its painting, in the coordinates of the object.
struct Painted {
    mesh: Arc<Mesh>,
    paint: Painting,
}

/// Brings a part into other coordinates. A mirrored mesh is wound the other way, and its painting with it.
pub(super) fn placed(part: &Part, by: &DAffine3) -> Result<(Arc<Mesh>, Painting), EditError> {
    let by = *by * part.transform;
    let mesh = Arc::new(part.mesh.transformed(&by)?);
    if part.paint.is_empty() || !by.is_mirrored() {
        return Ok((mesh, part.paint.clone()));
    }
    Ok((mesh, part.paint.map(|p| paint::flipped(&part.mesh, p))))
}

impl Painted {
    fn of(part: &Part) -> Result<Self, EditError> {
        let (mesh, paint) = placed(part, &DAffine3::IDENTITY)?;
        Ok(Self { mesh, paint })
    }

    fn combine(self, op: BooleanOp, other: &Self, monitor: Monitor) -> Result<Self, EditError> {
        let (mesh, sources) = boolean_traced(op, &self.mesh, &other.mesh, monitor)?;
        let mesh = Arc::new(mesh);
        let from = [(&*self.mesh, &self.paint), (&*other.mesh, &other.paint)];
        let paint = Painting::gathered(&from, &mesh, |t| {
            sources.get(t).map(|s| (usize::from(s.operand == Operand::Second), s.triangle))
        });
        Ok(Self { mesh, paint })
    }
}

fn find<'o>(object: &'o Object, ids: &[PartId]) -> Result<Vec<&'o Part>, EditError> {
    ids.iter().map(|id| object.parts.get(*id).map(|p| &**p).ok_or(EditError::NoSuchPart(*id))).collect()
}

/// Puts a combined mesh in the place of the first part and removes the others.
fn finish(object: &Object, mesh: Arc<Mesh>, paint: Painting, parts: &[PartId]) -> Result<Object, EditError> {
    if mesh.is_empty() {
        return Err(EditError::NothingLeft);
    }
    let mut object = object.clone();
    let Some((first, others)) = parts.split_first() else { return Err(EditError::NothingToCombine) };
    object.parts.retain(|p| !others.contains(&p.id));
    if let Some(part) = object.parts.get_mut(*first) {
        part.mesh = mesh.into();
        part.transform = DAffine3::IDENTITY;
        part.paint = paint;
        part.origin = Origin::default();
        (part.emboss, part.texture, part.cut) = (None, None, None);
    }
    object.sort_parts();
    object.recenter_in_place();
    Ok(object)
}

/// Combines parts into the first one: `first` are joined, then those in `second` are joined, removed or intersected with
/// them. With no second operand, the first are combined among themselves.
// Orca: GLGizmoMeshBoolean.cpp, MeshBoolean.cpp::mcut::make_boolean
pub fn boolean(
    object: &Object,
    op: BooleanOp,
    first: &[PartId],
    second: &[PartId],
    monitor: Monitor,
) -> Result<Object, EditError> {
    let mut all: Vec<PartId> = first.to_vec();
    all.extend(second.iter().filter(|id| !first.contains(id)));
    if all.len() < 2 || first.is_empty() {
        return Err(EditError::NothingToCombine);
    }
    let join = |parts: Vec<&Part>, op: BooleanOp| -> Result<Painted, EditError> {
        let mut parts = parts.into_iter().map(Painted::of);
        let start = parts.next().ok_or(EditError::NothingToCombine)??;
        parts.try_fold(start, |all, next| all.combine(op, &next?, monitor))
    };
    let result = if second.is_empty() {
        join(find(object, first)?, op)?
    } else {
        let base = join(find(object, first)?, BooleanOp::Union)?;
        let tool = join(find(object, second)?, BooleanOp::Union)?;
        base.combine(op, &tool, monitor)?
    };
    finish(object, result.mesh, result.paint, &all)
}

/// Applies the negative parts to the solids they are to be cut from, and removes them. `None` if there are none.
// Orca: Model.cpp::ModelObject::make_boolean
pub fn carve(object: &Object, monitor: Monitor) -> Result<Option<Object>, EditError> {
    let is_negative = |p: &&Part| p.kind == PartKind::Negative;
    let negatives: Vec<&Part> = object.parts.iter().map(|p| &**p).filter(is_negative).collect();
    if negatives.is_empty() {
        return Ok(None);
    }
    let cutters: Vec<_> = negatives.iter().map(|p| Painted::of(p)).collect::<Result<_, _>>()?;
    let mut carved = object.clone();
    carved.parts.retain(|p| p.kind != PartKind::Negative);
    for index in 0..carved.parts.len() {
        if !carved.parts[index].is_solid() {
            continue;
        }
        let mut solid = Painted::of(&carved.parts[index])?;
        let mut is_changed = false;
        for cutter in
            cutters.iter().filter(|c| c.mesh.bounds().intersects(&solid.mesh.bounds())).collect::<Vec<_>>()
        {
            solid = solid.combine(BooleanOp::Difference, cutter, monitor)?;
            is_changed = true;
        }
        if is_changed {
            let part = carved.parts.at_mut(index);
            (part.mesh, part.paint, part.transform) = (solid.mesh.into(), solid.paint, DAffine3::IDENTITY);
            (part.emboss, part.texture) = (None, None);
        }
    }
    carved.parts.retain(|p| !p.is_solid() || !p.mesh.is_empty());
    if carved.solids().next().is_none() {
        return Err(EditError::NothingLeft);
    }
    carved.recenter_in_place();
    Ok(Some(carved))
}

/// Puts the meshes of parts together as they are, as bodies of the first part. Unlike a union this accepts any mesh and
/// changes no surface.
// Orca: Model.cpp::ModelObject::merge
pub fn merge_parts(object: &Object, parts: &[PartId]) -> Result<Object, EditError> {
    let found = find(object, parts)?;
    if found.len() < 2 {
        return Err(EditError::NothingToCombine);
    }
    let placed: Vec<_> =
        found.iter().map(|p| placed(p, &DAffine3::IDENTITY)).collect::<Result<Vec<_>, _>>()?;
    let mesh = Mesh::merged(placed.iter().map(|(mesh, _)| &**mesh))?;
    let mesh = Arc::new(mesh);
    let starts: Vec<usize> = placed
        .iter()
        .scan(0, |end, (mesh, _)| Some(std::mem::replace(end, *end + mesh.triangles().len())))
        .collect();
    let from: Vec<_> = placed.iter().map(|(mesh, paint)| (&**mesh, paint)).collect();
    let paint = Painting::gathered(&from, &mesh, |t| {
        let part = starts.partition_point(|start| *start <= t) - 1;
        Some((part, (t - starts[part]) as u32))
    });
    finish(object, mesh, paint, parts)
}
