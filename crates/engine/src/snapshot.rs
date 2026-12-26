//! What is to be sliced: an immutable copy of everything that the result depends on.

use std::sync::Arc;

use rslicer_config::{CustomGcode, DynamicConfig, keys};
use rslicer_geometry::glam::DAffine3;
use rslicer_mesh::{Mesh, Paint, State};
use rslicer_model::{BrimEar, Document, Instance, ObjectId, PartKind, PlateId, Shared};
use rslicer_print::Knot;

/// A plate with objects, settings included. Cheap to clone: meshes and settings are shared.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    /// The settings of printer, process and filaments with their lists as the presets have them. Options that are not
    /// set have their defaults.
    pub config: Arc<DynamicConfig>,
    pub objects: Vec<Object>,
    /// Pauses, filament changes and other insertions at heights.
    pub custom_gcode: Arc<CustomGcode>,
    pub about: About,
}

/// What G-code and its templates say about a print besides its settings.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct About {
    pub plate_name: Arc<str>,
    /// Counts from one.
    pub plate_number: u32,
    pub created: Moment,
}

/// A local date and time. The engine has no clock, so that equal snapshots give equal files.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Moment {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
}

impl Snapshot {
    /// What is to be printed on a plate of a project. `config` are all settings of the project, which those of the plate
    /// go on top of.
    pub fn of_plate(document: &Document, plate: PlateId, mut config: DynamicConfig) -> Self {
        let mut custom_gcode = Arc::default();
        let mut about = About::default();
        if let Some(index) = document.plates.index_of(plate) {
            let plate = &document.plates[index];
            about.plate_name = plate.name.as_str().into();
            about.plate_number = index as u32 + 1;
            config.apply(&plate.settings);
            if let Some(tower) = plate.tower {
                config.set(keys::PROJECT_PRIME_TOWER_X, [tower.x].into_iter().collect());
                config.set(keys::PROJECT_PRIME_TOWER_Y, [tower.y].into_iter().collect());
            }
            custom_gcode = Arc::new(plate.custom_gcode.clone());
        }
        let copies = document.on_plate(plate).filter(|(_, i)| i.printable);
        let mut objects: Vec<(ObjectId, Object)> = Vec::new();
        for (object, instance) in copies {
            match objects.last_mut() {
                Some((id, last)) if *id == object.id => {
                    last.instances.push(instance.transform);
                    last.numbers.push(instance.id.0);
                }
                _ => objects.push((object.id, Object::with_copy(object, instance))),
            }
        }
        Self {
            config: Arc::new(config),
            objects: objects.into_iter().map(|(_, object)| object).collect(),
            custom_gcode,
            about,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Object {
    pub name: Arc<str>,
    /// In the order of the object list. Later parts take the room of earlier ones, and modifiers change parts before
    /// them.
    pub parts: Arc<[Part]>,
    /// Overrides of the plate's settings. `extruder` sets the filament of every feature without one of its own.
    pub config: Arc<DynamicConfig>,
    pub ranges: Arc<[Range]>,
    /// Edited layer heights. Empty for those that the settings and `ranges` give. Ignored if it does not fit the object.
    pub heights: Arc<[Knot]>,
    pub brim_ears: Arc<[BrimEar]>,
    /// Where copies stand: from the object to the plate, whose origin is that of the printer's coordinates, in mm. Leave
    /// out those that are not to be printed.
    pub instances: Vec<DAffine3>,
    /// The numbers by which the project and the printer know the copies. Those without one get the next free ones.
    pub numbers: Vec<u32>,
}

impl Object {
    fn with_copy(object: &rslicer_model::Object, copy: &Instance) -> Self {
        let part = |part: &Arc<rslicer_model::Part>| Part {
            mesh: part.mesh.mesh().clone(),
            transform: part.transform,
            kind: part.kind,
            config: Arc::new(part.settings.clone()),
            colors: part.paint.color.clone(),
            supports: part.paint.supports.clone(),
            name: part.name.as_str().into(),
            seams: part.paint.seam.clone(),
            fuzzy_skin: part.paint.fuzzy.clone(),
        };
        let range = |range: &rslicer_model::HeightRange| Range {
            from: range.from,
            to: range.to,
            config: Arc::new(range.settings.clone()),
        };
        Self {
            name: object.name.as_str().into(),
            parts: object.parts.iter().map(part).collect(),
            config: Arc::new(object.settings.clone()),
            ranges: object.height_ranges.iter().map(range).collect(),
            heights: object.layer_heights.iter().map(|k| Knot { z: k.z, height: k.height }).collect(),
            brim_ears: object.brim_ears.as_slice().into(),
            instances: vec![copy.transform],
            numbers: vec![copy.id.0],
        }
    }
}

/// Settings for a part of an object's height, in mm above the bed. `layer.height` is one of them.
#[derive(Clone, Debug)]
pub struct Range {
    pub from: f64,
    pub to: f64,
    pub config: Arc<DynamicConfig>,
}

/// The states of paint for supports and seams.
pub const ENFORCED: State = 1;
pub const BLOCKED: State = 2;

#[derive(Clone, Debug)]
pub struct Part {
    /// To tell users about it.
    pub name: Arc<str>,
    pub mesh: Arc<Mesh>,
    /// From the mesh to the object.
    pub transform: DAffine3,
    pub kind: PartKind,
    pub config: Arc<DynamicConfig>,
    /// Filaments, counted from one.
    pub colors: Shared<Paint>,
    /// [`ENFORCED`] and [`BLOCKED`].
    pub supports: Shared<Paint>,
    pub seams: Shared<Paint>,
    /// State 1 is fuzzy.
    pub fuzzy_skin: Shared<Paint>,
}

impl Part {
    pub fn new(mesh: impl Into<Arc<Mesh>>) -> Self {
        Self {
            name: "".into(),
            mesh: mesh.into(),
            transform: DAffine3::IDENTITY,
            kind: PartKind::Solid,
            config: Arc::default(),
            colors: Shared::default(),
            supports: Shared::default(),
            seams: Shared::default(),
            fuzzy_skin: Shared::default(),
        }
    }
}

/// Whether two shared values are equal, without looking at them if they are the same one.
pub(crate) fn same<T: PartialEq + ?Sized>(a: &Arc<T>, b: &Arc<T>) -> bool {
    Arc::ptr_eq(a, b) || **a == **b
}

/// What differs between two versions of a part, settings aside.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct PartChanges {
    /// Shape, kind, colours or fuzzy skin: the slices.
    pub shape: bool,
    pub supports: bool,
    pub seams: bool,
}

impl PartChanges {
    pub fn between(old: &Part, new: &Part) -> Self {
        let affects_support =
            |p: &Part| matches!(p.kind, PartKind::SupportEnforcer | PartKind::SupportBlocker);
        let moved = old.kind != new.kind || old.transform != new.transform || !same(&old.mesh, &new.mesh);
        let only_support = affects_support(old) && affects_support(new);
        Self {
            shape: (moved && !only_support) || old.colors != new.colors || old.fuzzy_skin != new.fuzzy_skin,
            supports: moved || old.supports != new.supports,
            seams: moved || old.seams != new.seams,
        }
    }
}

#[cfg(test)]
mod tests {
    use rslicer_config::Lookup;
    use rslicer_geometry::glam::{DVec2, DVec3};
    use rslicer_model::{Instance, SeamModifier};

    use super::*;
    use crate::testing::cuboid;

    #[test]
    fn takes_what_is_printed_on_a_plate() {
        let mut document = Document::default();
        let plates = [document.plates.first().unwrap().id, document.add_plate()];
        let mesh = rslicer_model::SharedMesh::new(cuboid(DVec3::ZERO, DVec3::ONE));
        let at = |plate, x| Instance::new(plate, DAffine3::from_translation(DVec3::new(x, 0.0, 0.0)));
        for name in ["a", "b"] {
            let seam = rslicer_model::Part::new("seam", mesh.clone())
                .with_kind(PartKind::Seam(SeamModifier::Center));
            let mut object =
                rslicer_model::Object::new(name, [rslicer_model::Part::new("part", mesh.clone()), seam]);
            object.instances =
                [at(plates[0], 1.0), at(plates[1], 2.0), at(plates[0], 3.0)].into_iter().collect();
            object
                .instances
                .edit_where(|i| i.transform.translation.x == 3.0 && name == "b", |i| i.printable = false);
            document.insert(object);
        }
        let place = |p: &mut rslicer_model::Plate| p.tower = Some(DVec2::new(7.0, 8.0));
        document.plates.edit_where(|p| p.id == plates[0], place);

        let snapshot = Snapshot::of_plate(&document, plates[0], DynamicConfig::default());
        let copies: Vec<_> = snapshot.objects.iter().map(|o| (&*o.name, o.instances.len())).collect();
        assert_eq!(copies, [("a", 2), ("b", 1)]);
        let parts = &snapshot.objects[0].parts;
        assert!(Arc::ptr_eq(&parts[0].mesh, mesh.mesh()) && parts[1].kind != PartKind::Solid);
        assert_eq!(snapshot.config.get_or_default(keys::PROJECT_PRIME_TOWER_Y).at(0), 8.0);
        assert_eq!(Snapshot::of_plate(&document, plates[1], DynamicConfig::default()).objects.len(), 2);
    }
}
