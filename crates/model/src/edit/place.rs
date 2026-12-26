//! Moving, turning and scaling.

use rslicer_geometry::TransformExt;
use rslicer_geometry::glam::{DAffine3, DMat3, DVec3};
use rslicer_mesh::{RestingFace, lay_flat, resting_faces};

use crate::{
    Document, Instance, InstanceId, Object, ObjectId, Part, PartId, PartKind, PlateId, Profiles, Setup,
};

/// Applies a linear map about a point that stays where it is.
///
/// `about(center, DMat3::from_rotation_z(a))` turns, and `about(center, DMat3::from_diagonal(DVec3::new(-1.0, 1.0, 1.0)))`
/// mirrors along X.
pub fn about(pivot: DVec3, by: DMat3) -> DAffine3 {
    DAffine3 { matrix3: by, translation: pivot - by * pivot }
}

/// The faces that an object can stand on with a transform, largest first.
///
/// They are those of the hull around the solid parts together, so the feet of a table make one face.
pub fn faces(object: &Object, transform: &DAffine3) -> Vec<RestingFace> {
    resting_faces(object.extreme_points(DAffine3::IDENTITY), transform)
}

/// Turns a transform so that the direction `normal` points down, about the middle of the object, and stands the object on
/// the plate. `normal` is in the coordinates of the object, as in [`RestingFace::normal`].
// Orca: LayOnFace.cpp::lay_on_face
pub fn place_on_face(object: &Object, transform: &DAffine3, normal: DVec3) -> DAffine3 {
    let turn = lay_flat(normal, transform);
    let mut placed = about(object.bounds(transform).center(), turn) * *transform;
    object.rest(&mut placed);
    placed
}

/// Scales a transform along the axes of the object until it has the given size before rotation, and stands it on the
/// plate. The middle of the footprint stays. Axes without extent, or with a size of zero, are left alone.
pub fn scaled_to(object: &Object, transform: &DAffine3, size: DVec3) -> DAffine3 {
    let natural = object.bounds(&DAffine3::IDENTITY).size();
    let mut parts = transform.decompose();
    let mut scale = parts.scale();
    for axis in 0..3 {
        if natural[axis] > 1e-9 && size[axis] > 0.0 {
            scale[axis] = size[axis] / natural[axis];
        }
    }
    parts.set_scale(scale);
    let mut scaled = parts.compose();
    let moved = object.bounds(transform).center() - object.bounds(&scaled).center();
    scaled.translation += moved.with_z(0.0);
    object.rest(&mut scaled);
    scaled
}

impl Document {
    /// Applies a map to copies, in the coordinates of their plates.
    pub fn transform_instances(&mut self, ids: &[InstanceId], by: DAffine3) {
        self.edit_instances(ids, |_, instance| instance.transform = by * instance.transform);
    }

    /// Changes copies together with what they are copies of.
    pub fn edit_instances(&mut self, ids: &[InstanceId], mut change: impl FnMut(&Object, &mut Instance)) {
        let is_meant = |i: &Instance| ids.contains(&i.id);
        for index in 0..self.objects.len() {
            if !self.objects[index].instances.iter().any(|i| is_meant(i)) {
                continue;
            }
            let object = self.objects[index].clone();
            self.objects.at_mut(index).instances.edit_where(is_meant, |instance| change(&object, instance));
        }
    }

    /// After moving: lets copies in the air fall onto the plate, see [`Object::settle`].
    pub fn settle(&mut self, ids: &[InstanceId]) {
        self.edit_instances(ids, |object, instance| object.settle(&mut instance.transform));
    }

    /// Stands copies on the plate, also those that reach below it.
    pub fn rest(&mut self, ids: &[InstanceId]) {
        self.edit_instances(ids, |object, instance| object.rest(&mut instance.transform));
    }

    /// Puts copies on another plate, in the same place on it.
    pub fn move_to_plate(&mut self, ids: &[InstanceId], plate: Option<PlateId>) {
        let plate = plate.filter(|p| self.plates.contains(*p));
        self.edit_instances(ids, |_, instance| instance.plate = plate);
    }

    /// Applies a map to parts of an object as seen in one of its copies, in the coordinates of the plate. The parts of the
    /// other copies move the same way relative to them.
    pub fn transform_parts(&mut self, seen_in: InstanceId, parts: &[PartId], by: DAffine3) -> bool {
        let Some((object, instance)) = self.instance(seen_in) else { return false };
        let to_plate = instance.transform;
        if to_plate.matrix3.determinant().abs() < 1e-12 {
            return false;
        }
        let local = to_plate.inverse() * by * to_plate;
        let object = object.id;
        self.change_parts(object, |object| {
            object.parts.edit_where(|p| parts.contains(&p.id), |p| p.transform = local * p.transform);
        })
    }

    /// Changes what a part does. The last solid part stays solid.
    pub fn set_part_kind(&mut self, id: PartId, kind: PartKind) -> bool {
        let Some((object, part)) = self.part(id) else { return false };
        if part.kind == kind {
            return true;
        }
        if part.is_solid() && object.solids().count() == 1 {
            return false;
        }
        let object = object.id;
        self.change_parts(object, |object| {
            if let Some(part) = object.parts.get_mut(id) {
                part.kind = kind;
            }
        })
    }

    /// Prints objects with a filament, including the parts that had one of their own.
    // Orca: GUI_ObjectList.cpp::ObjectList::set_extruder_for_selected_items
    pub fn assign_filament(&mut self, objects: &[ObjectId], slot: usize) {
        self.objects.edit_where(
            |o| objects.contains(&o.id),
            |object| {
                object.set_filament(slot);
                object.parts.edit_where(|p| p.filament().is_some(), |p| p.set_filament(None));
            },
        );
    }

    /// Assigns a filament to a part, or lets it use that of the object.
    pub fn assign_part_filament(&mut self, part: PartId, slot: Option<usize>) -> bool {
        self.part_mut(part).map(|p| p.set_filament(slot)).is_some()
    }

    /// Adds copies of objects beside the originals, shifted by `offset`, with settings and parts of their own.
    pub fn duplicate_objects(&mut self, ids: &[ObjectId], offset: DVec3) -> Vec<ObjectId> {
        let originals: Vec<_> = self.objects.iter().filter(|o| ids.contains(&o.id)).cloned().collect();
        let mut duplicate = |original: std::sync::Arc<Object>| {
            let mut object = std::sync::Arc::unwrap_or_clone(original);
            object.instances.edit_where(|_| true, |i| i.transform.translation += offset);
            self.insert(object)
        };
        originals.into_iter().map(&mut duplicate).collect()
    }

    /// Turns copies of an object into an object of their own, so that they can be changed without the others.
    // Orca: GUI_ObjectList.cpp::ObjectList::split_instances
    pub fn make_independent(&mut self, ids: &[InstanceId]) -> Vec<ObjectId> {
        let affected: Vec<_> = self
            .objects
            .iter()
            .filter(|o| o.instances.iter().any(|i| ids.contains(&i.id)))
            .cloned()
            .collect();
        let mut made = Vec::new();
        for object in affected {
            if object.instances.iter().all(|i| ids.contains(&i.id)) {
                made.push(object.id);
                continue;
            }
            let (mut old, mut new) = (Object::clone(&object), Object::clone(&object));
            old.instances.retain(|i| !ids.contains(&i.id));
            new.instances.retain(|i| ids.contains(&i.id));
            new.id = ObjectId::default();
            made.extend(self.replace_object(object.id, [old, new]).pop());
        }
        made
    }

    /// Replaces the printer, process and filaments. Slots that no longer exist are remapped as if they were removed.
    ///
    /// From then on the project is about these presets, and what was read from a file of another program is forgotten.
    pub fn set_setup(&mut self, setup: Setup) {
        self.drop_slots_from(setup.filaments.len());
        self.setup = Some(setup.into());
        self.profiles = Default::default();
    }

    /// As [`set_setup`](Self::set_setup), for settings without presets.
    pub fn set_profiles(&mut self, profiles: Profiles) {
        self.drop_slots_from(profiles.filaments.len());
        (self.setup, self.profiles) = (None, profiles.into());
        self.repair();
    }

    fn drop_slots_from(&mut self, count: usize) {
        while self.filament_count() > count.max(1) {
            if !self.remove_filament(self.filament_count() - 1, None) {
                return;
            }
        }
    }
}

impl Object {
    /// The transform of a new part, given in the coordinates of a plate as seen in a copy.
    pub fn part_seen_in(&self, instance: &Instance, mut part: Part) -> Part {
        part.transform = instance.transform.inverse() * part.transform;
        part
    }
}
