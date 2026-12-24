//! The project: everything that is saved and that undo covers.

use std::hash::{Hash, Hasher};
use std::sync::Arc;

use glam::{Mat4, Quat, Vec3};
use rslicer_render::Aabb;
use serde::{Deserialize, Serialize};

use crate::engine::{Catalogue, Library, Mesh, Scope, Values, settings};

/// Identifies a plate, object, part or copy within one document.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Id(pub u32);

/// Cheap to clone: objects are shared until changed, meshes always.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Document {
    pub printer: Printer,
    /// Name of the quality preset.
    pub quality: String,
    /// Print settings that differ from the quality preset.
    pub changes: Values,
    pub filaments: Vec<Filament>,
    pub plates: Vec<Plate>,
    pub objects: Vec<Arc<Object>>,
    next_id: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Printer {
    pub model: String,
    pub nozzle: String,
    pub changes: Values,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Filament {
    /// Name of the filament preset.
    pub preset: String,
    pub color: [u8; 3],
    pub changes: Values,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Plate {
    pub id: Id,
    /// Empty for "Plate 3".
    pub name: String,
    /// Arranging and deleting leave a locked plate alone.
    pub locked: bool,
    /// Pauses and the like, by height.
    pub events: Vec<LayerEvent>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LayerEvent {
    /// Top of the layer it happens before, mm.
    pub z: f32,
    pub kind: LayerEventKind,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum LayerEventKind {
    Pause,
    /// Continue with another filament slot.
    Filament(usize),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Object {
    pub id: Id,
    pub name: String,
    pub parts: Vec<Part>,
    pub copies: Vec<Copy>,
    /// Filament slot, from 0.
    pub filament: usize,
    /// Print settings of its own.
    pub changes: Values,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Part {
    pub id: Id,
    pub name: String,
    pub role: PartRole,
    pub mesh: Arc<Mesh>,
    /// Places the mesh in the object, whose origin is the middle of its footprint.
    pub matrix: Mat4,
    /// Filament slot, if not the object's.
    pub filament: Option<usize>,
    pub changes: Values,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub enum PartRole {
    Solid,
    /// Cut out of the solids.
    Negative,
    /// Other settings where it overlaps.
    Modifier,
    SupportBlocker,
    SupportEnforcer,
}

impl PartRole {
    pub const ALL: [PartRole; 5] =
        [Self::Solid, Self::Negative, Self::Modifier, Self::SupportBlocker, Self::SupportEnforcer];

    pub fn label(self) -> &'static str {
        match self {
            Self::Solid => "Part",
            Self::Negative => "Cut-out",
            Self::Modifier => "Modifier",
            Self::SupportBlocker => "Support blocker",
            Self::SupportEnforcer => "Support enforcer",
        }
    }
}

/// One printed copy of an object. Copies share meshes, settings and slicing work.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Copy {
    pub id: Id,
    pub plate: Id,
    /// Relative to the front left corner of the plate.
    pub transform: Transform,
    /// Off keeps it on the plate without printing it.
    pub printable: bool,
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub struct Transform {
    pub position: Vec3,
    pub rotation: Quat,
    /// Negative factors mirror.
    pub scale: Vec3,
}

impl Default for Transform {
    fn default() -> Self {
        Self { position: Vec3::ZERO, rotation: Quat::IDENTITY, scale: Vec3::ONE }
    }
}

impl Transform {
    pub fn matrix(&self) -> Mat4 {
        Mat4::from_scale_rotation_translation(self.scale, self.rotation, self.position)
    }

    /// Rotation as angles about X, Y and Z in degrees, applied in that order.
    pub fn angles(&self) -> Vec3 {
        let (z, y, x) = self.rotation.to_euler(glam::EulerRot::ZYX);
        Vec3::new(x.to_degrees(), y.to_degrees(), z.to_degrees())
    }

    pub fn set_angles(&mut self, degrees: Vec3) {
        let [x, y, z] = degrees.to_array().map(f32::to_radians);
        self.rotation = Quat::from_euler(glam::EulerRot::ZYX, z, y, x);
    }
}

impl Object {
    /// Bounds of the printed parts after `matrix`.
    pub fn bounds(&self, matrix: &Mat4) -> Aabb {
        let printed = self.parts.iter().filter(|p| p.role == PartRole::Solid);
        printed.fold(Aabb::EMPTY, |b, p| b.union(p.mesh.bounds_in(&(*matrix * p.matrix))))
    }

    pub fn triangles(&self) -> usize {
        self.parts.iter().map(|p| p.mesh.triangles().len()).sum()
    }

    /// Moves `transform` up or down until the object stands on the plate.
    pub fn rest(&self, transform: &mut Transform) {
        let bounds = self.bounds(&transform.matrix());
        if !bounds.is_empty() {
            transform.position.z -= bounds.min.z;
        }
    }

    pub fn has_role(&self, role: PartRole) -> bool {
        self.parts.iter().any(|p| p.role == role)
    }
}

/// Where the value of a setting comes from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Source {
    Preset,
    Changed,
}

/// Colours for new filament slots, apart in hue and lightness.
pub const FILAMENT_COLORS: [[u8; 3]; 8] = [
    [0xE9, 0xE6, 0xDC],
    [0xD9, 0x5B, 0x2B],
    [0x2E, 0x6F, 0x9E],
    [0x2B, 0x2B, 0x2B],
    [0xE3, 0xB5, 0x2C],
    [0x4B, 0x8F, 0x63],
    [0x9C, 0x5B, 0x8E],
    [0x8C, 0x93, 0x95],
];

impl Document {
    pub fn new(printer: &str, nozzle: &str, quality: &str, filament: &str) -> Self {
        let mut document = Self {
            printer: Printer { model: printer.into(), nozzle: nozzle.into(), changes: Values::default() },
            quality: quality.into(),
            changes: Values::default(),
            filaments: vec![Filament {
                preset: filament.into(),
                color: FILAMENT_COLORS[0],
                changes: Values::default(),
            }],
            plates: Vec::new(),
            objects: Vec::new(),
            next_id: 1,
        };
        document.add_plate();
        document
    }

    pub fn new_id(&mut self) -> Id {
        self.next_id += 1;
        Id(self.next_id - 1)
    }

    pub fn add_plate(&mut self) -> Id {
        let id = self.new_id();
        self.plates.push(Plate { id, name: String::new(), locked: false, events: Vec::new() });
        id
    }

    /// Removes a plate and what stands on it. The last plate stays.
    pub fn remove_plate(&mut self, id: Id) {
        if self.plates.len() > 1 {
            self.plates.retain(|p| p.id != id);
            self.remove_copies(|c| c.plate == id);
        }
    }

    pub fn plate(&self, id: Id) -> Option<&Plate> {
        self.plates.iter().find(|p| p.id == id)
    }

    pub fn plate_mut(&mut self, id: Id) -> Option<&mut Plate> {
        self.plates.iter_mut().find(|p| p.id == id)
    }

    pub fn plate_index(&self, id: Id) -> usize {
        self.plates.iter().position(|p| p.id == id).unwrap_or(0)
    }

    pub fn plate_name(&self, id: Id) -> String {
        match self.plate(id) {
            Some(plate) if !plate.name.is_empty() => plate.name.clone(),
            _ => format!("Plate {}", self.plate_index(id) + 1),
        }
    }

    pub fn object(&self, id: Id) -> Option<&Arc<Object>> {
        self.objects.iter().find(|o| o.id == id)
    }

    pub fn object_mut(&mut self, id: Id) -> Option<&mut Object> {
        self.objects.iter_mut().find(|o| o.id == id).map(Arc::make_mut)
    }

    pub fn copy(&self, id: Id) -> Option<(&Arc<Object>, &Copy)> {
        self.copies().find(|(_, c)| c.id == id)
    }

    pub fn copy_mut(&mut self, id: Id) -> Option<&mut Copy> {
        let object = self.objects.iter_mut().find(|o| o.copies.iter().any(|c| c.id == id))?;
        Arc::make_mut(object).copies.iter_mut().find(|c| c.id == id)
    }

    pub fn part(&self, id: Id) -> Option<(&Arc<Object>, &Part)> {
        self.objects.iter().find_map(|o| Some((o, o.parts.iter().find(|p| p.id == id)?)))
    }

    pub fn part_mut(&mut self, id: Id) -> Option<&mut Part> {
        let object = self.objects.iter_mut().find(|o| o.parts.iter().any(|p| p.id == id))?;
        Arc::make_mut(object).parts.iter_mut().find(|p| p.id == id)
    }

    pub fn copies(&self) -> impl Iterator<Item = (&Arc<Object>, &Copy)> {
        self.objects.iter().flat_map(|o| o.copies.iter().map(move |c| (o, c)))
    }

    pub fn on_plate(&self, plate: Id) -> impl Iterator<Item = (&Arc<Object>, &Copy)> {
        self.copies().filter(move |(_, c)| c.plate == plate)
    }

    /// Adds an object with one copy standing at `at`. Meshes are centred on the object's origin.
    pub fn add_object(&mut self, name: &str, parts: Vec<(String, Arc<Mesh>)>, plate: Id, at: Vec3) -> Id {
        let bounds = parts.iter().fold(Aabb::EMPTY, |b, (_, mesh)| b.union(mesh.bounds()));
        let matrix = if bounds.is_empty() {
            Mat4::IDENTITY
        } else {
            let center = bounds.center();
            Mat4::from_translation(-Vec3::new(center.x, center.y, bounds.min.z))
        };
        let parts = parts
            .into_iter()
            .map(|(name, mesh)| Part {
                id: self.new_id(),
                name,
                role: PartRole::Solid,
                mesh,
                matrix,
                filament: None,
                changes: Values::default(),
            })
            .collect();
        let copy = Copy {
            id: self.new_id(),
            plate,
            transform: Transform { position: at, ..Transform::default() },
            printable: true,
        };
        let id = self.new_id();
        self.objects.push(Arc::new(Object {
            id,
            name: self.free_name(name),
            parts,
            copies: vec![copy],
            filament: 0,
            changes: Values::default(),
        }));
        id
    }

    /// `name`, or "name 2" and so on if it is taken.
    pub fn free_name(&self, name: &str) -> String {
        let taken = |n: &str| self.objects.iter().any(|o| o.name == n);
        if !taken(name) {
            return name.to_owned();
        }
        let stem = name.trim_end_matches(|c: char| c.is_ascii_digit()).trim_end();
        (2..).map(|i| format!("{stem} {i}")).find(|n| !taken(n)).unwrap_or_default()
    }

    /// Objects without copies go too.
    pub fn remove_copies(&mut self, which: impl Fn(&Copy) -> bool) {
        for object in &mut self.objects {
            if object.copies.iter().any(&which) {
                Arc::make_mut(object).copies.retain(|c| !which(c));
            }
        }
        self.objects.retain(|o| !o.copies.is_empty());
    }

    pub fn remove_part(&mut self, id: Id) {
        if let Some(object) = self.objects.iter_mut().find(|o| o.parts.iter().any(|p| p.id == id)) {
            let solids = object.parts.iter().filter(|p| p.role == PartRole::Solid && p.id != id).count();
            if solids > 0 {
                Arc::make_mut(object).parts.retain(|p| p.id != id);
            }
        }
    }

    /// The changes stored for a scope. `slot` picks the filament.
    pub fn changes(&self, scope: Scope, slot: usize) -> &Values {
        static NONE: std::sync::LazyLock<Values> = std::sync::LazyLock::new(Values::default);
        match scope {
            Scope::Print => &self.changes,
            Scope::Filament => self.filaments.get(slot).map_or(&NONE, |f| &f.changes),
            Scope::Printer => &self.printer.changes,
        }
    }

    pub fn changes_mut(&mut self, scope: Scope, slot: usize) -> Option<&mut Values> {
        match scope {
            Scope::Print => Some(&mut self.changes),
            Scope::Filament => self.filaments.get_mut(slot).map(|f| &mut f.changes),
            Scope::Printer => Some(&mut self.printer.changes),
        }
    }

    /// The value the chosen preset gives a setting.
    pub fn preset_value(
        &self,
        library: &Library,
        catalogue: &Catalogue,
        scope: Scope,
        slot: usize,
        key: &str,
    ) -> String {
        let preset = match scope {
            Scope::Print => library.quality(&self.quality),
            Scope::Filament => self.filaments.get(slot).and_then(|f| library.filament(&f.preset)),
            Scope::Printer => {
                match key {
                    "nozzle_diameter" => return self.printer.nozzle.clone(),
                    "printable_height" => {
                        if let Some(model) = library.printer(&self.printer.model) {
                            return model.bed[2].to_string();
                        }
                    }
                    _ => {}
                }
                None
            }
        };
        preset
            .and_then(|p| p.values.get(key))
            .or_else(|| catalogue.get(key).map(|s| s.default.as_str()))
            .unwrap_or_default()
            .to_owned()
    }

    /// The value in force for the whole print.
    pub fn value(
        &self,
        library: &Library,
        catalogue: &Catalogue,
        scope: Scope,
        slot: usize,
        key: &str,
    ) -> String {
        match self.changes(scope, slot).get(key) {
            Some(value) => value.to_owned(),
            None => self.preset_value(library, catalogue, scope, slot, key),
        }
    }

    /// Changes when anything that affects slicing `plate` changes, and only then, so that undoing an edit makes its old
    /// toolpaths current again.
    pub fn fingerprint(&self, plate: Id) -> u64 {
        let mut h = std::hash::DefaultHasher::new();
        let values = |h: &mut std::hash::DefaultHasher, v: &Values| v.iter().for_each(|pair| pair.hash(h));
        (&self.printer.model, &self.printer.nozzle, &self.quality).hash(&mut h);
        values(&mut h, &self.printer.changes);
        values(&mut h, &self.changes);
        for f in &self.filaments {
            (&f.preset, f.color).hash(&mut h);
            values(&mut h, &f.changes);
        }
        for event in self.plate(plate).iter().flat_map(|p| &p.events) {
            event.z.to_bits().hash(&mut h);
            match event.kind {
                LayerEventKind::Pause => 0.hash(&mut h),
                LayerEventKind::Filament(slot) => (1, slot).hash(&mut h),
            }
        }
        for (object, copy) in self.on_plate(plate).filter(|(_, c)| c.printable) {
            (object.id, object.filament).hash(&mut h);
            values(&mut h, &object.changes);
            for part in &object.parts {
                (Arc::as_ptr(&part.mesh) as usize, part.role, part.filament).hash(&mut h);
                part.matrix.to_cols_array().map(f32::to_bits).hash(&mut h);
                values(&mut h, &part.changes);
            }
            copy.transform.matrix().to_cols_array().map(f32::to_bits).hash(&mut h);
        }
        h.finish()
    }

    /// Repairs references that no longer lead anywhere, after loading a file or removing a filament.
    pub fn repair(&mut self) {
        if self.plates.is_empty() {
            self.add_plate();
        }
        if self.filaments.is_empty() {
            self.filaments.push(Filament {
                preset: "Generic PLA".into(),
                color: FILAMENT_COLORS[0],
                changes: Values::default(),
            });
        }
        let (slots, first) = (self.filaments.len(), self.plates[0].id);
        let plates: Vec<Id> = self.plates.iter().map(|p| p.id).collect();
        for object in &mut self.objects {
            let lost = |c: &Copy| !plates.contains(&c.plate);
            let wrong = object.filament >= slots
                || object.copies.iter().any(lost)
                || object.parts.iter().any(|p| p.filament.is_some_and(|f| f >= slots));
            if wrong {
                let object = Arc::make_mut(object);
                object.filament = object.filament.min(slots - 1);
                object.copies.iter_mut().filter(|c| lost(c)).for_each(|c| c.plate = first);
                object.parts.iter_mut().for_each(|p| p.filament = p.filament.filter(|f| *f < slots));
            }
        }
    }

    pub fn is_on(&self, library: &Library, catalogue: &Catalogue, key: &str) -> bool {
        settings::is_on(&self.value(library, catalogue, Scope::Print, 0, key))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::engine::mock::shapes;

    pub(crate) fn document() -> Document {
        let mut d = Document::new("Bambu Lab X1 Carbon", "0.4", "0.20mm Standard", "Generic PLA");
        let plate = d.plates[0].id;
        let cube = shapes::cube(Vec3::splat(20.0));
        d.add_object("Cube", vec![("Cube".into(), cube)], plate, Vec3::new(100.0, 100.0, 0.0));
        d
    }

    #[test]
    fn objects_stand_centred_on_their_position() {
        let d = document();
        let (object, copy) = d.copies().next().unwrap();
        let bounds = object.bounds(&copy.transform.matrix());
        assert!(bounds.min.distance(Vec3::new(90.0, 90.0, 0.0)) < 1e-4, "{bounds:?}");
        let mut tilted = copy.transform;
        tilted.rotation = Quat::from_rotation_x(0.6);
        object.rest(&mut tilted);
        assert!(object.bounds(&tilted.matrix()).min.z.abs() < 1e-4);
    }

    #[test]
    fn fingerprints_follow_meaning() {
        let mut d = document();
        let plate = d.plates[0].id;
        let before = d.fingerprint(plate);
        d.object_mut(d.objects[0].id).unwrap().name = "Renamed".into();
        assert_eq!(d.fingerprint(plate), before, "names do not affect slicing");
        d.changes.set("wall_loops", "4");
        assert_ne!(d.fingerprint(plate), before);
        d.changes.remove("wall_loops");
        assert_eq!(d.fingerprint(plate), before);
        let other = d.add_plate();
        let empty = d.fingerprint(other);
        let id = d.objects[0].copies[0].id;
        d.copy_mut(id).unwrap().transform.position.x += 1.0;
        assert_ne!(d.fingerprint(plate), before);
        assert_eq!(d.fingerprint(other), empty);
    }

    #[test]
    fn clones_share_meshes() {
        let d = document();
        let mut other = d.clone();
        other.object_mut(d.objects[0].id).unwrap().name = "Other".into();
        assert!(Arc::ptr_eq(&d.objects[0].parts[0].mesh, &other.objects[0].parts[0].mesh));
        assert_eq!(d.objects[0].name, "Cube");
    }

    #[test]
    fn angles_round_trip() {
        let mut t = Transform::default();
        t.set_angles(Vec3::new(30.0, -45.0, 120.0));
        assert!(t.angles().distance(Vec3::new(30.0, -45.0, 120.0)) < 1e-3, "{}", t.angles());
    }

    #[test]
    fn names_stay_unique() {
        let mut d = document();
        assert_eq!(d.free_name("Cube"), "Cube 2");
        let plate = d.plates[0].id;
        d.add_object("Cube", vec![("Cube".into(), shapes::cube(Vec3::ONE))], plate, Vec3::ZERO);
        assert_eq!(d.free_name("Cube 2"), "Cube 3");
    }

    #[test]
    fn repair_fixes_dangling_references() {
        let mut d = document();
        d.object_mut(d.objects[0].id).unwrap().filament = 7;
        d.plates.clear();
        d.repair();
        assert_eq!(d.objects[0].filament, 0);
        assert_eq!(d.objects[0].copies[0].plate, d.plates[0].id);
    }
}
