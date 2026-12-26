use std::sync::Arc;

use crate::{Document, Instance, Object, ObjectId, Part, PlateId};

/// What differs between two states of a project. Finding out compares pointers first, so it costs little for what did not
/// change.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Changes {
    /// Printer, process, filaments or project options.
    pub setup: bool,
    pub info: bool,
    /// Plates that were added, removed or changed, not counting what stands on them.
    pub plates: Vec<PlateId>,
    /// Whether plates or objects are in another order. Objects are printed in order on plates that print one by one.
    pub order: bool,
    pub added: Vec<ObjectId>,
    pub removed: Vec<ObjectId>,
    pub objects: Vec<(ObjectId, ObjectChanges)>,
}

/// What changed about an object.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ObjectChanges {
    /// Names and other facts that no layer depends on.
    pub labels: bool,
    /// Meshes, kinds, order or transforms of parts. The object has to be sliced again.
    pub geometry: bool,
    pub paint: bool,
    /// Settings of the object, its parts or height ranges.
    pub settings: bool,
    /// Variable layer heights.
    pub layers: bool,
    pub brim_ears: bool,
    /// Copies were added, removed, moved, or switched on or off.
    pub instances: bool,
    /// A copy was turned, tilted or scaled, not just moved. The object has to be sliced again unless it only turned about Z.
    pub orientation: bool,
}

impl ObjectChanges {
    pub fn any(&self) -> bool {
        *self != Self::default()
    }

    // The arms list all fields so that a new one is not forgotten.
    fn between(old: &Object, new: &Object) -> Self {
        let Object {
            id: _,
            name,
            module,
            file,
            parts,
            instances,
            settings,
            height_ranges,
            layer_heights,
            brim_ears,
            floats,
            cut,
        } = old;
        let mut out = Self {
            labels: (name, module, file, floats, cut)
                != (&new.name, &new.module, &new.file, &new.floats, &new.cut),
            settings: *settings != new.settings || *height_ranges != new.height_ranges,
            layers: *layer_heights != new.layer_heights,
            brim_ears: *brim_ears != new.brim_ears,
            ..Self::default()
        };
        if !parts.is_same(&new.parts) {
            out.geometry = parts.len() != new.parts.len();
            for (old, new) in parts.iter().zip(&new.parts).filter(|(old, new)| !Arc::ptr_eq(old, new)) {
                out.add_part(old, new);
            }
        }
        if !instances.is_same(&new.instances) {
            out.instances = *instances != new.instances;
            let turned = |i: &Arc<Instance>| {
                let old = old.instances.get(i.id);
                old.is_none_or(|old| old.transform.matrix3 != i.transform.matrix3)
            };
            out.orientation = new.instances.iter().any(turned);
        }
        out
    }

    fn add_part(&mut self, old: &Part, new: &Part) {
        let Part { id, name, kind, mesh, transform, settings, paint, origin, emboss, cut, texture } = old;
        self.geometry |= (id, kind, mesh, transform) != (&new.id, &new.kind, &new.mesh, &new.transform);
        self.labels |= (name, origin, emboss, cut) != (&new.name, &new.origin, &new.emboss, &new.cut);
        self.settings |= *settings != new.settings;
        self.paint |= *paint != new.paint || *texture != new.texture;
    }
}

impl Changes {
    pub fn between(old: &Document, new: &Document) -> Self {
        let mut out = Self {
            setup: old.setup != new.setup
                || old.library.as_ref().map(|l| l.id()) != new.library.as_ref().map(|l| l.id())
                || old.filament_count() != new.filament_count(),
            info: old.info != new.info,
            ..Self::default()
        };
        if !old.plates.is_same(&new.plates) {
            let removed = old.plates.iter().filter(|p| !new.plates.contains(p.id));
            let is_other = |p: &&Arc<_>| old.plates.get(crate::Node::id(&***p)) != Some(*p);
            out.plates = removed.chain(new.plates.iter().filter(is_other)).map(|p| p.id).collect();
            out.order = !in_same_order(old.plates.iter().map(|p| p.id), new.plates.iter().map(|p| p.id));
        }
        if !old.objects.is_same(&new.objects) {
            out.removed = old.objects.iter().map(|o| o.id).filter(|id| !new.objects.contains(*id)).collect();
            for object in &new.objects {
                match old.objects.get(object.id) {
                    None => out.added.push(object.id),
                    Some(before) if Arc::ptr_eq(before, object) => {}
                    Some(before) => {
                        let changes = ObjectChanges::between(before, object);
                        if changes.any() {
                            out.objects.push((object.id, changes));
                        }
                    }
                }
            }
            out.order |= !in_same_order(old.objects.iter().map(|o| o.id), new.objects.iter().map(|o| o.id));
        }
        out
    }

    pub fn any(&self) -> bool {
        *self != Self::default()
    }
}

/// Whether the ids that both lists have come in the same order.
fn in_same_order<I: Copy + PartialEq>(old: impl Iterator<Item = I>, new: impl Iterator<Item = I>) -> bool {
    let (old, new): (Vec<_>, Vec<_>) = (old.collect(), new.collect());
    let kept = old.iter().filter(|id| new.contains(id));
    kept.eq(new.iter().filter(|id| old.contains(id)))
}
