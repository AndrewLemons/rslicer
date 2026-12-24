//! Taking objects apart and putting them together.

use std::sync::Arc;

use rslicer_geometry::glam::DAffine3;
use rslicer_mesh::Topology;

use super::EditError;
use crate::{Instance, Object, ObjectId, Origin, Painting, Part, PartId, SharedMesh};

/// The bodies of a part as parts, or `None` if there is only one or none is solid. Bodies without a volume are dropped, so
/// a single one can be left. The first keeps the id.
// Orca: Model.cpp::ModelVolume::split
fn bodies(part: &Part) -> Option<Vec<Part>> {
    let (labels, count) = Topology::new(&part.mesh).bodies();
    if count < 2 {
        return None;
    }
    let mut triangles: Vec<Vec<u32>> = vec![Vec::new(); count];
    for (triangle, body) in labels.iter().enumerate() {
        triangles[*body as usize].push(triangle as u32);
    }
    let mut out = Vec::new();
    for sources in triangles {
        let body = SharedMesh::from(part.mesh.subset(sources.iter().copied()));
        if body.hull().is_empty() {
            continue;
        }
        out.push(Part {
            id: if out.is_empty() { part.id } else { PartId::default() },
            name: format!("{}_{}", part.name, out.len() + 1),
            paint: Painting::gathered(&[(&part.mesh, &part.paint)], body.mesh(), |t| Some((0, sources[t]))),
            mesh: body,
            origin: Origin::default(),
            emboss: None,
            texture: None,
            ..part.clone()
        });
    }
    if let [only] = &mut out[..] {
        only.name.clone_from(&part.name);
    }
    (!out.is_empty()).then_some(out)
}

/// Splits a part into its bodies, within the object. `None` if it has only one.
pub fn split_part(object: &Object, part: PartId) -> Option<Object> {
    let index = object.parts.index_of(part)?;
    let bodies = bodies(&object.parts[index])?;
    let mut object = object.clone();
    object.parts.remove(part);
    for (offset, body) in bodies.into_iter().enumerate() {
        object.parts.insert(index + offset, body);
    }
    object.sort_parts();
    Some(object)
}

/// Splits an object into one for each solid part, or if it has just one, for each body of it. `None` if there is nothing to
/// split. Copies stay where they are.
///
/// Modifiers and the like go with every new object that they reach.
// Orca: Model.cpp::ModelObject::split, which drops them
pub fn split_to_objects(object: &Object) -> Option<Vec<Object>> {
    let solids: Vec<_> = object.solids().collect();
    let pieces: Vec<Part> = match &solids[..] {
        [] => return None,
        [only] => bodies(only)?,
        parts => parts.iter().map(|p| Part::clone(p)).collect(),
    };
    let several = solids.len() > 1;
    let mut out = Vec::new();
    for (index, mut piece) in pieces.into_iter().enumerate() {
        let name = if several { piece.name.clone() } else { format!("{}_{}", object.name, index + 1) };
        let mut settings = object.settings.clone();
        settings.apply(&std::mem::take(&mut piece.settings));
        let reach = piece.mesh.extent(&piece.transform).inflated(1e-4);
        let others = object.parts.iter().filter(|p| !p.is_solid());
        let others = others.filter(|p| p.mesh.extent(&p.transform).intersects(&reach)).cloned();
        let mut new = Object {
            id: ObjectId::default(),
            name,
            parts: std::iter::once(Arc::new(piece)).chain(others).collect(),
            settings,
            brim_ears: Vec::new(),
            layer_heights: Default::default(),
            cut: None,
            ..object.clone()
        };
        new.recenter_in_place();
        // Ears belong to the piece above them.
        let reach = new.bounds(&DAffine3::IDENTITY);
        let shift = object
            .instances
            .first()
            .zip(new.instances.first())
            .map(|(old, new)| new.transform.inverse() * old.transform);
        if let Some(shift) = shift {
            for ear in &object.brim_ears {
                let position = shift.transform_point3(ear.position);
                if reach.contains(position.with_z(reach.center().z)) {
                    new.brim_ears.push(crate::BrimEar { position, ..*ear });
                }
            }
        }
        out.push(new);
    }
    Some(out)
}

/// Moves parts out of an object into one of their own. Both keep their copies in place.
pub fn separate(object: &Object, parts: &[PartId]) -> Result<[Object; 2], EditError> {
    let is_moved = |p: &Part| parts.contains(&p.id);
    let side = |moved: bool| {
        let mut side = object.clone();
        side.parts.retain(|p| is_moved(p) == moved);
        if side.solids().next().is_none() {
            return Err(EditError::NothingLeft);
        }
        side.recenter_in_place();
        Ok(side)
    };
    let mut moved = side(true)?;
    moved.id = ObjectId::default();
    if let [only] = &moved.parts.iter().collect::<Vec<_>>()[..] {
        moved.name = only.name.clone();
    }
    Ok([side(false)?, moved])
}

/// Makes one object of several, each given with a copy that shows where it is. They become its parts, in place.
///
/// The settings of the objects become settings of their parts, except those that all have in common.
// Orca: GUI_ObjectList.cpp::ObjectList::merge
pub fn assemble(name: &str, objects: &[(&Object, &Instance)]) -> Result<Object, EditError> {
    let Some(((first, place), rest)) = objects.split_first() else { return Err(EditError::NothingToCombine) };
    let mut common = first.settings.clone();
    common.retain(|id, value| {
        rest.iter().all(|(o, _)| rslicer_config::Lookup::value(&o.settings, id) == Some(value))
    });
    let mut parts = Vec::new();
    for (object, instance) in objects {
        for part in &object.parts {
            let mut settings = object.settings.clone();
            settings.retain(|id, _| rslicer_config::Lookup::value(&common, id).is_none());
            // Only what is printed takes the settings of its object; modifiers override on purpose.
            if !part.is_solid() {
                settings = Default::default();
            }
            settings.apply(&part.settings);
            let name = if object.parts.len() == 1 { object.name.clone() } else { part.name.clone() };
            let transform = instance.transform * part.transform;
            parts.push(Part { id: PartId::default(), name, settings, transform, ..Part::clone(part) });
        }
    }
    let mut merged = Object { name: name.into(), settings: common, ..Object::default() };
    merged.parts = parts.into_iter().collect();
    merged.sort_parts();
    merged.instances = [Instance { transform: DAffine3::IDENTITY, assembly: None, ..(*place).clone() }]
        .into_iter()
        .collect();
    merged.recenter_in_place();
    Ok(merged)
}
