use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use rslicer_config::{CustomGcode, DynamicConfig, Layers, Lookup, OptionId, Value, enums, keys, text};
use rslicer_geometry::glam::{DAffine3, DVec2};
use rslicer_mesh::Paint;
use rslicer_presets::{Choice, Libraries, Library};

use crate::setup::{self, names_filament_from, remap_filament_numbers};
use crate::{
    Color, Info, Instance, InstanceId, List, Object, ObjectId, Part, PartId, Plate, PlateId, Profile,
    Profiles, Setup, Shared,
};

/// A project. Cheap to clone; see the [crate] documentation.
///
/// There is always a plate and a filament, every instance is on a plate that exists or on none, and ids are unique. All
/// methods keep it so; after changing fields directly, [`Document::repair`] restores it.
#[derive(Clone, Debug)]
pub struct Document {
    /// The presets in use, what was changed about them, and what the project sets for itself. This is the one place that
    /// knows them: undo, saving and slicing all start here. None as long as nobody has chosen presets, as after reading a
    /// file of another program.
    pub setup: Option<Shared<Setup>>,
    /// The presets that came with the project because this computer has no equal ones: a library of its own, and that of a
    /// stranger. It is with the project instead of the user's libraries, so that it is there as long as the project is and
    /// in every step of undo. [`libraries`](Self::libraries) joins them.
    pub library: Option<Arc<Library>>,
    /// What is known without presets. Only used while there is no setup.
    pub profiles: Shared<Profiles>,
    pub plates: List<Plate>,
    /// In printing order, for plates that print object by object.
    pub objects: List<Object>,
    pub info: Shared<Info>,
    next_id: u32,
}

impl Default for Document {
    fn default() -> Self {
        Self::new(Profiles::default())
    }
}

impl PartialEq for Document {
    /// Whether the projects say the same. Ids may differ in what they will be next, but not otherwise.
    fn eq(&self, other: &Self) -> bool {
        let library = |document: &Self| document.library.as_ref().map(|library| library.id().clone());
        self.setup == other.setup
            // Its id is made from its content.
            && library(self) == library(other)
            && self.profiles == other.profiles
            && self.plates == other.plates
            && self.objects == other.objects
            && self.info == other.info
    }
}

impl Document {
    /// A project with one empty plate.
    pub fn new(profiles: Profiles) -> Self {
        let mut document = Self {
            setup: None,
            library: None,
            profiles: profiles.into(),
            plates: List::default(),
            objects: List::default(),
            info: Shared::default(),
            next_id: 1,
        };
        document.repair();
        document
    }

    fn new_id(&mut self) -> u32 {
        self.next_id += 1;
        self.next_id - 1
    }

    /// Makes sure that no id of a later state of the same project is given to something else.
    pub(crate) fn reserve_ids(&mut self, later: &Self) {
        self.next_id = self.next_id.max(later.next_id);
    }

    pub(crate) fn has_reserved_ids(&self, later: &Self) -> bool {
        self.next_id >= later.next_id
    }

    // ---- Finding things ----

    pub fn plate(&self, id: PlateId) -> Option<&Arc<Plate>> {
        self.plates.get(id)
    }

    pub fn object(&self, id: ObjectId) -> Option<&Arc<Object>> {
        self.objects.get(id)
    }

    /// An object for changing.
    pub fn object_mut(&mut self, id: ObjectId) -> Option<&mut Object> {
        self.objects.get_mut(id)
    }

    pub fn instance(&self, id: InstanceId) -> Option<(&Arc<Object>, &Arc<Instance>)> {
        self.instances().find(|(_, i)| i.id == id)
    }

    pub fn instance_mut(&mut self, id: InstanceId) -> Option<&mut Instance> {
        let object = self.objects.iter().position(|o| o.instances.contains(id))?;
        self.objects.at_mut(object).instances.get_mut(id)
    }

    pub fn part(&self, id: PartId) -> Option<(&Arc<Object>, &Arc<Part>)> {
        self.objects.iter().find_map(|o| Some((o, o.parts.get(id)?)))
    }

    pub fn part_mut(&mut self, id: PartId) -> Option<&mut Part> {
        let object = self.objects.iter().position(|o| o.parts.contains(id))?;
        self.objects.at_mut(object).parts.get_mut(id)
    }

    /// All printed copies with their objects, in document order.
    pub fn instances(&self) -> impl Iterator<Item = (&Arc<Object>, &Arc<Instance>)> {
        self.objects.iter().flat_map(|o| o.instances.iter().map(move |i| (o, i)))
    }

    pub fn on_plate(&self, plate: PlateId) -> impl Iterator<Item = (&Arc<Object>, &Arc<Instance>)> {
        self.instances().filter(move |(_, i)| i.plate == Some(plate))
    }

    /// The name of a plate, or its number if it has none.
    pub fn plate_name(&self, id: PlateId) -> String {
        match self.plates.index_of(id) {
            Some(index) if self.plates[index].name.is_empty() => format!("Plate {}", index + 1),
            Some(index) => self.plates[index].name.clone(),
            None => String::new(),
        }
    }

    /// `name`, or "name 2" and so on if it is taken.
    pub fn free_name(&self, name: &str) -> String {
        let taken = |n: &str| self.objects.iter().any(|o| o.name == n);
        if !taken(name) {
            return name.to_owned();
        }
        let stem = name.trim_end_matches(|c: char| c.is_ascii_digit());
        // Only a number of its own counts copies: "M8" is not the eighth M.
        let stem = if stem.ends_with(' ') { stem.trim_end() } else { name };
        (2u32..).map(|i| format!("{stem} {i}")).find(|n| !taken(n)).unwrap_or_default()
    }

    /// Calls `read` with the process settings in force for a plate, an object and a part, as far as given: the most specific
    /// override wins over the plate, the process profile and the defaults.
    ///
    /// Presets are not resolved here, so a project with a [`setup`](Self::setup) needs [`with_config`](Self::with_config).
    pub fn with_settings<R>(
        &self,
        plate: Option<&Plate>,
        object: Option<&Object>,
        part: Option<&Part>,
        read: impl FnOnce(&Layers) -> R,
    ) -> R {
        self.with_config(&self.project_layers(), plate, object, part, read)
    }

    /// As [`with_settings`](Self::with_settings), with the configuration that the presets of the project give.
    pub fn with_config<R>(
        &self,
        config: &dyn Lookup,
        plate: Option<&Plate>,
        object: Option<&Object>,
        part: Option<&Part>,
        read: impl FnOnce(&Layers) -> R,
    ) -> R {
        let mut layers: Vec<&dyn Lookup> = Vec::with_capacity(5);
        layers.extend(part.map(|p| &p.settings as &dyn Lookup));
        layers.extend(object.map(|o| &o.settings as &dyn Lookup));
        layers.extend(plate.map(|p| &p.settings as &dyn Lookup));
        layers.extend([config, &rslicer_config::Defaults]);
        read(&Layers(&layers))
    }

    /// The libraries that the [`setup`](Self::setup) can name: those given, and the one that came with the project. Everything
    /// that looks up or resolves presets of the project needs these.
    pub fn libraries(&self, others: &Libraries) -> Libraries {
        let mut all = others.clone();
        if let Some(library) = &self.library {
            all.insert(library.clone());
        }
        all
    }

    pub(crate) fn project_layers(&self) -> ProjectLayers<'_> {
        ProjectLayers(self)
    }

    /// What the project sets for itself: colours, flush volumes, bed type and mixtures of filaments, and settings that go
    /// before those of all presets.
    pub fn project(&self) -> &DynamicConfig {
        self.setup.as_ref().map_or(&self.profiles.project, |setup| &setup.project)
    }

    pub fn project_mut(&mut self) -> &mut DynamicConfig {
        match &mut self.setup {
            Some(setup) => &mut setup.edit().project,
            None => &mut self.profiles.edit().project,
        }
    }

    // ---- Adding and removing ----

    /// Adds an object and returns its id. It and everything in it get new ids, so that copies are independent. Instances on
    /// plates that do not exist are parked.
    pub fn insert(&mut self, mut object: Object) -> ObjectId {
        object.name = self.free_name(&object.name);
        self.append(object)
    }

    /// Like [`insert`](Self::insert), but keeps the name even if another object has it, as when a project is read.
    pub fn append(&mut self, mut object: Object) -> ObjectId {
        self.adopt(&mut object, None);
        let id = object.id;
        self.objects.push(object);
        id
    }

    /// Gives an object ids. Those that it has in common with `former` stay.
    fn adopt(&mut self, object: &mut Object, former: Option<&Object>) {
        if former.is_none_or(|f| f.id != object.id) {
            object.id = ObjectId(self.new_id());
        }
        for index in 0..object.parts.len() {
            if !former.is_some_and(|f| f.parts.contains(object.parts[index].id)) {
                object.parts.at_mut(index).id = PartId(self.new_id());
            }
        }
        for index in 0..object.instances.len() {
            let instance = &object.instances[index];
            let is_lost = instance.plate.is_some_and(|p| !self.plates.contains(p));
            let is_new = !former.is_some_and(|f| f.instances.contains(instance.id));
            if is_new || is_lost {
                let id = if is_new { InstanceId(self.new_id()) } else { instance.id };
                let instance = object.instances.at_mut(index);
                instance.id = id;
                instance.plate = instance.plate.filter(|_| !is_lost);
            }
        }
    }

    /// Puts the results of an operation in the place of the object it worked on. What still has the ids of the old object
    /// keeps them, unless several claim the same; everything else gets new ones. Returns the ids of the new objects.
    pub fn replace_object(&mut self, id: ObjectId, with: impl IntoIterator<Item = Object>) -> Vec<ObjectId> {
        let Some(index) = self.objects.index_of(id) else {
            return with.into_iter().map(|object| self.insert(object)).collect();
        };
        let mut former = self.objects.remove(id).map(Arc::unwrap_or_clone);
        let mut ids = Vec::new();
        for mut object in with {
            self.adopt(&mut object, former.as_ref());
            if let Some(former) = &mut former {
                former.parts.retain(|p| !object.parts.contains(p.id));
                former.instances.retain(|i| !object.instances.contains(i.id));
                if former.id == object.id {
                    former.id = ObjectId(u32::MAX);
                }
            }
            if self.objects.iter().any(|o| o.name == object.name) {
                object.name = self.free_name(&object.name);
            }
            self.objects.insert(index + ids.len(), object);
            ids.push(self.objects[index + ids.len()].id);
        }
        ids
    }

    /// Adds a part to an object, placed in the object's coordinates.
    pub fn add_part(&mut self, object: ObjectId, mut part: Part) -> Option<PartId> {
        let id = PartId(self.new_id());
        part.id = id;
        self.change_parts(object, |o| o.parts.push(part)).then_some(id)
    }

    /// Changes the parts of an object and restores their order and the origin. Copies stay where they are.
    pub(crate) fn change_parts(&mut self, object: ObjectId, change: impl FnOnce(&mut Object)) -> bool {
        let Some(object) = self.objects.get_mut(object) else { return false };
        change(object);
        object.sort_parts();
        object.recenter_in_place();
        true
    }

    /// Adds copies of an object.
    pub fn add_instances(
        &mut self,
        object: ObjectId,
        instances: impl IntoIterator<Item = Instance>,
    ) -> Vec<InstanceId> {
        if !self.objects.contains(object) {
            return Vec::new();
        }
        let mut added: Vec<Instance> = instances.into_iter().collect();
        for instance in &mut added {
            instance.id = InstanceId(self.new_id());
            instance.plate = instance.plate.filter(|p| self.plates.contains(*p));
        }
        let ids = added.iter().map(|i| i.id).collect();
        if let Some(object) = self.objects.get_mut(object) {
            added.into_iter().for_each(|i| object.instances.push(i));
        }
        ids
    }

    /// Gives copies the numbers that a file has for them, because G-code and printers refer to those. Numbers that are
    /// out of range or claimed more than once are ignored. Afterwards `wanted` has the new ids of the copies.
    // Orca: Model.hpp::ModelInstance::loaded_id
    pub fn number_instances(&mut self, wanted: &mut [(u32, InstanceId)]) {
        /// Pictures tell copies apart by a colour with the number in it.
        const LIMIT: u32 = 1 << 24;
        let mut claims: HashMap<u32, u32> = HashMap::new();
        for (number, _) in &*wanted {
            *claims.entry(*number).or_default() += 1;
        }
        let is_good = |number: u32| (1..LIMIT).contains(&number) && claims.get(&number) == Some(&1);
        let numbers: HashMap<InstanceId, u32> =
            wanted.iter().filter(|(number, _)| is_good(*number)).map(|(number, id)| (*id, *number)).collect();
        let Some(last) = numbers.values().max() else { return };
        self.next_id = self.next_id.max(last + 1);
        let taken: HashSet<u32> = numbers.values().copied().collect();
        let mut next_id = self.next_id;
        let mut changed = HashMap::new();
        let is_affected = |i: &Instance| numbers.contains_key(&i.id) || taken.contains(&i.id.0);
        self.objects.edit_where(
            |o| o.instances.iter().any(|i| is_affected(i)),
            |o| {
                o.instances.edit_where(is_affected, |i| {
                    let id = InstanceId(numbers.get(&i.id).copied().unwrap_or_else(|| {
                        next_id += 1;
                        next_id - 1
                    }));
                    changed.insert(std::mem::replace(&mut i.id, id), id);
                });
            },
        );
        self.next_id = next_id;
        for (_, id) in wanted {
            *id = changed.get(id).copied().unwrap_or(*id);
        }
    }

    /// Removes the copies for which `which` holds, and objects that have none left.
    pub fn remove_instances(&mut self, which: impl Fn(&Instance) -> bool) {
        self.objects
            .edit_where(|o| o.instances.iter().any(|i| which(i)), |o| o.instances.retain(|i| !which(i)));
        self.objects.retain(|o| !o.instances.is_empty());
    }

    pub fn remove_object(&mut self, id: ObjectId) -> Option<Arc<Object>> {
        self.objects.remove(id)
    }

    /// Removes a part. The last solid part stays, since there would be nothing to print.
    pub fn remove_part(&mut self, id: PartId) -> bool {
        let Some((object, part)) = self.part(id) else { return false };
        if part.is_solid() && object.solids().count() == 1 {
            return false;
        }
        let object = object.id;
        self.change_parts(object, |o| {
            o.parts.remove(id);
        })
    }

    // ---- Plates ----

    pub fn add_plate(&mut self) -> PlateId {
        let id = PlateId(self.new_id());
        self.plates.push(Plate { id, ..Plate::default() });
        id
    }

    /// Adds a copy of a plate and of everything on it behind the plate. The copies are objects of their own.
    pub fn duplicate_plate(&mut self, id: PlateId) -> Option<PlateId> {
        let index = self.plates.index_of(id)?;
        let mut plate = Plate::clone(&self.plates[index]);
        plate.id = PlateId(self.new_id());
        plate.thumbnails = None;
        let copy = plate.id;
        self.plates.insert(index + 1, plate);
        let objects: Vec<_> = self.on_plate(id).map(|(o, _)| o.clone()).collect();
        for object in &mut Vec::from_iter(dedup(objects)) {
            let mut object = Object::clone(object);
            object.instances.retain(|i| i.plate == Some(id));
            object.instances.edit_where(|_| true, |i| i.plate = Some(copy));
            self.insert(object);
        }
        Some(copy)
    }

    /// Removes a plate and what stands on it. The last plate stays, as an empty one.
    pub fn remove_plate(&mut self, id: PlateId) {
        self.remove_instances(|i| i.plate == Some(id));
        if self.plates.len() > 1 {
            self.plates.remove(id);
        }
    }

    // ---- Filaments ----

    /// Mixed filaments are slots as well and come after the real ones; see
    /// [`MixedFilaments`](rslicer_config::mixed::MixedFilaments).
    pub fn filament_count(&self) -> usize {
        self.setup.as_ref().map_or(self.profiles.filaments.len(), |setup| setup.filaments.len())
    }

    /// The colour of a filament slot.
    pub fn color(&self, slot: usize) -> Option<Color> {
        setup::color(self.project(), slot)
    }

    /// Gives a filament slot a single colour.
    pub fn set_color(&mut self, slot: usize, color: Color) {
        let count = self.filament_count();
        setup::set_color(self.project_mut(), slot, count, color);
    }

    pub fn bed_type(&self) -> enums::BedType {
        self.project().get_or_default(keys::CURR_BED_TYPE)
    }

    /// How much to flush when a nozzle changes from one filament to another, before the multiplier, in mm³.
    pub fn flush_volume(&self, nozzle: usize, from: usize, to: usize) -> f64 {
        setup::flush_volume(self.project(), self.filament_count(), nozzle, from, to)
    }

    /// Adds a slot for a filament without a preset.
    pub fn add_filament(&mut self, profile: Profile, color: Color) -> usize {
        self.profiles.edit().add_filament(profile, color)
    }

    /// Adds a slot for a filament. None if the project has no [`setup`](Self::setup) yet.
    pub fn add_choice(&mut self, filament: impl Into<Choice>, color: Color) -> Option<usize> {
        let setup = self.setup.as_mut()?.edit();
        let slot = setup.filaments.len();
        setup.filaments.push(filament.into());
        setup::add_slot(&mut setup.project, slot, color);
        Some(slot)
    }

    /// Removes a filament slot. What was printed with it uses the replacement, a slot counted before the removal, or what
    /// it would use without a choice of its own. The last slot stays.
    // Orca: Plater.cpp::Sidebar::delete_filament, Model.cpp::ModelVolume::update_extruder_count_when_delete_filament
    pub fn remove_filament(&mut self, slot: usize, replacement: Option<usize>) -> bool {
        let count = self.filament_count();
        if count < 2 || slot >= count {
            return false;
        }
        let replacement =
            replacement.filter(|r| *r != slot && *r < count).map(|r| if r > slot { r - 1 } else { r });
        if let Some(setup) = &mut self.setup {
            let setup = setup.edit();
            setup.filaments.remove(slot);
            setup::remove_slot(&mut setup.project, slot, count);
            setup::drop_filament_changes(&mut setup.project, slot, count);
            remap_filament_numbers(&mut setup.project, slot, replacement);
            remap_filament_numbers(&mut setup.process.edits, slot, replacement);
        } else {
            let profiles = self.profiles.edit();
            profiles.filaments.remove(slot);
            setup::remove_slot(&mut profiles.project, slot, count);
            remap_filament_numbers(&mut profiles.process.changes, slot, replacement);
        }

        self.plates.edit_where(|_| true, |plate| plate.remap_filaments(slot, replacement));
        let number = slot as u8 + 1;
        // Colour states count filaments from one. Without a replacement the paint is removed.
        let new_state = |state: u8| match state {
            s if s > number => s - 1,
            s if s == number => replacement.map_or(0, |r| r as u8 + 1),
            s => s,
        };
        let is_affected = |settings: &DynamicConfig| names_filament_from(settings, slot);
        let is_painted = |p: &Part| !p.paint.color.is_empty();
        self.objects.edit_where(
            |o| {
                is_affected(&o.settings)
                    || o.height_ranges.iter().any(|r| is_affected(&r.settings))
                    || o.parts.iter().any(|p| is_affected(&p.settings) || is_painted(p))
            },
            |object| {
                remap_filament_numbers(&mut object.settings, slot, replacement);
                for range in &mut object.height_ranges {
                    remap_filament_numbers(&mut range.settings, slot, replacement);
                }
                object.parts.edit_where(
                    |p| is_affected(&p.settings) || is_painted(p),
                    |part| {
                        remap_filament_numbers(&mut part.settings, slot, replacement);
                        if part.paint.color.states().any(|s| s >= number) {
                            part.paint.color = part.paint.color.map(new_state).into();
                        }
                    },
                );
            },
        );
        true
    }

    // ---- Consistency ----

    /// Restores what the document promises about itself, after its fields were changed or read from a file.
    pub fn repair(&mut self) {
        if self.profiles.filaments.is_empty() {
            self.profiles.edit().filaments.push(Profile::default());
        }
        if self.plates.is_empty() {
            self.add_plate();
        }
        for index in 0..self.plates.len() {
            if self.plates[index].id == PlateId::default() {
                self.plates.at_mut(index).id = PlateId(self.new_id());
            }
        }
        let plates = self.plates.clone();
        let is_lost = |i: &Instance| i.plate.is_some_and(|p| !plates.contains(p));
        self.objects.edit_where(
            |o| o.instances.iter().any(|i| is_lost(i)),
            |o| o.instances.edit_where(is_lost, |i| i.plate = None),
        );
    }

    // ---- Comparing ----

    /// A number that changes when something that affects slicing a plate does, and that returns when the change is undone.
    /// Only good for comparing within one run of the program.
    ///
    /// The values of presets are not in the project, so one with a [`setup`](Self::setup) needs
    /// [`fingerprint_with`](Self::fingerprint_with).
    pub fn fingerprint(&self, plate: PlateId) -> u64 {
        self.fingerprint_of(self.profiles.hashed(profiles_hash), plate)
    }

    /// As [`fingerprint`](Self::fingerprint), with the configuration that the presets of the project give.
    pub fn fingerprint_with(&self, config: &Shared<DynamicConfig>, plate: PlateId) -> u64 {
        self.fingerprint_of(config.hashed(config_hash), plate)
    }

    fn fingerprint_of(&self, settings: u64, plate: PlateId) -> u64 {
        let mut h = DefaultHasher::new();
        settings.hash(&mut h);
        if let Some(plate) = self.plate(plate) {
            hash_config(&plate.settings, &mut h);
            hash_custom_gcode(&plate.custom_gcode, &mut h);
            plate.tower.map(|t: DVec2| t.to_array().map(f64::to_bits)).hash(&mut h);
        }
        let mut last = None;
        for (object, instance) in self.on_plate(plate).filter(|(_, i)| i.printable) {
            if last != Some(object.id) {
                hash_object(object, &mut h);
                last = Some(object.id);
            }
            hash_transform(&instance.transform, &mut h);
        }
        h.finish()
    }
}

/// The settings of a project without its presets: what it sets for itself, the process, the printer.
pub(crate) struct ProjectLayers<'a>(&'a Document);

impl Lookup for ProjectLayers<'_> {
    fn value(&self, id: OptionId) -> Option<&Value> {
        match &self.0.setup {
            Some(setup) => setup.project.value(id).or_else(|| setup.process.edits.value(id)),
            None => {
                let Profiles { printer, process, project, .. } = &*self.0.profiles;
                project.value(id).or_else(|| process.value(id)).or_else(|| printer.value(id))
            }
        }
    }
}

/// The objects without repetitions, which are next to each other.
fn dedup(mut objects: Vec<Arc<Object>>) -> Vec<Arc<Object>> {
    objects.dedup_by(|a, b| Arc::ptr_eq(a, b));
    objects
}

fn hash_transform(transform: &DAffine3, h: &mut impl Hasher) {
    // Adding zero makes both zeros equal.
    transform.to_cols_array().map(|v| (v + 0.0).to_bits()).hash(h);
}

fn content_hash(paint: &Paint) -> u64 {
    let mut h = DefaultHasher::new();
    paint.hash(&mut h);
    h.finish()
}

fn hash_config(config: &DynamicConfig, h: &mut impl Hasher) {
    config.len().hash(h);
    for (id, value) in config.iter() {
        id.def().key.hash(h);
        text::format_value(value).hash(h);
    }
}

fn profiles_hash(profiles: &Profiles) -> u64 {
    let mut h = DefaultHasher::new();
    let mut profile = |p: &Profile| {
        p.name.hash(&mut h);
        p.base.hashed(config_hash).hash(&mut h);
        hash_config(&p.changes, &mut h);
    };
    profile(&profiles.printer);
    profile(&profiles.process);
    profiles.filaments.iter().for_each(profile);
    hash_config(&profiles.project, &mut h);
    h.finish()
}

fn config_hash(config: &DynamicConfig) -> u64 {
    let mut h = DefaultHasher::new();
    hash_config(config, &mut h);
    h.finish()
}

fn hash_custom_gcode(custom: &CustomGcode, h: &mut impl Hasher) {
    custom.mode.hash(h);
    for item in &custom.items {
        (item.print_z.to_bits(), item.kind, item.extruder, &item.color, &item.extra).hash(h);
    }
}

fn hash_object(object: &Object, h: &mut impl Hasher) {
    object.id.hash(h);
    hash_config(&object.settings, h);
    for range in &object.height_ranges {
        [range.from, range.to].map(f64::to_bits).hash(h);
        hash_config(&range.settings, h);
    }
    for knot in object.layer_heights.iter() {
        [knot.z, knot.height].map(f64::to_bits).hash(h);
    }
    for ear in &object.brim_ears {
        (ear.position.to_array().map(f64::to_bits), ear.radius.to_bits()).hash(h);
    }
    for part in &object.parts {
        (part.kind, part.mesh.version()).hash(h);
        hash_transform(&part.transform, h);
        hash_config(&part.settings, h);
        for paint in part.paint.all() {
            paint.hashed(content_hash).hash(h);
        }
        part.texture.as_ref().map(Shared::version).hash(h);
    }
}
