//! Selecting, placing and changing objects.

use glam::{DAffine3, DQuat};
use rslicer_config::CustomGcodeItem;
use rslicer_config::enums::BedType;
use rslicer_geometry::Aabb as Bounds;
use rslicer_mesh::Feature;
use rslicer_model::{Part, PartKind};

use super::*;

/// The kinds of parts to add, besides solids.
pub const HELPERS: [PartKind; 4] =
    [PartKind::Negative, PartKind::Modifier, PartKind::SupportBlocker, PartKind::SupportEnforcer];

pub fn kind_label(kind: PartKind) -> &'static str {
    match kind {
        PartKind::Solid => "Part",
        PartKind::Negative => "Cut-out",
        PartKind::Modifier => "Modifier",
        PartKind::SupportBlocker => "Support blocker",
        PartKind::SupportEnforcer => "Support enforcer",
        PartKind::Seam(_) => "Seam",
    }
}

/// Finding a free spot for each of more copies than this takes too long.
pub(super) const EASY_TO_PLACE: usize = 60;

/// Where things were when a drag began, on their plates.
#[derive(Clone, Debug)]
pub enum Grab {
    Copies(Vec<(InstanceId, DAffine3)>),
    /// A part, as seen in one of the copies.
    Part(PartId, InstanceId, DAffine3),
}

/// Something that can be moved: a copy of an object or a part of one, in the coordinates of its plate.
pub struct Placed<'a> {
    pub transform: DAffine3,
    extent: &'a dyn Fn(&DAffine3) -> Bounds<DVec3>,
}

impl Placed<'_> {
    pub fn bounds(&self) -> Bounds<DVec3> {
        (self.extent)(&self.transform)
    }

    /// Applies a map about the middle.
    pub fn about_center(&self, by: DMat3) -> DAffine3 {
        edit::about(self.bounds().center(), by) * self.transform
    }

    /// Neither turned nor scaled, in the same place.
    fn reset(&self) -> DAffine3 {
        let (was, is) = (self.bounds(), (self.extent)(&DAffine3::IDENTITY));
        let shift = was.center().with_z(was.min.z) - is.center().with_z(is.min.z);
        DAffine3::from_translation(shift)
    }
}

/// Angles about X, Y and Z in degrees, applied in that order.
pub fn angles(transform: &DAffine3) -> DVec3 {
    let (_, rotation, _) = transform.to_scale_rotation_translation();
    let (z, y, x) = rotation.to_euler(glam::EulerRot::ZYX);
    DVec3::new(x, y, z).map(f64::to_degrees)
}

pub(super) fn rotation(degrees: DVec3) -> DQuat {
    let [x, y, z] = degrees.to_array().map(f64::to_radians);
    DQuat::from_euler(glam::EulerRot::ZYX, z, y, x)
}

impl Workspace {
    pub fn select(&mut self, copies: impl IntoIterator<Item = InstanceId>, extend: bool) {
        let copies: Vec<InstanceId> = copies.into_iter().collect();
        if extend {
            // Clicking something selected again takes it out.
            let all = copies.iter().all(|id| self.selection.copies.contains(id));
            for id in copies {
                if all {
                    self.selection.copies.remove(&id);
                } else {
                    self.selection.copies.insert(id);
                }
            }
        } else {
            self.selection.copies = copies.into_iter().collect();
        }
        (self.selection.part, self.selection.range, self.selection.is_new) = (None, None, false);
        let first = self.selection.copies.first().copied();
        if let Some(plate) = first.and_then(|id| self.document().instance(id)?.1.plate) {
            self.plate = plate;
        }
    }

    /// For tools that work on an object: if there is only one on the plate, nobody has to click it first.
    pub(super) fn select_only(&mut self) {
        let copies: Vec<_> = self.document().on_plate(self.plate).map(|(_, copy)| copy.id).take(2).collect();
        if let ([only], true) = (&copies[..], self.selection.is_empty()) {
            self.select([*only], false);
        }
    }

    pub fn select_part(&mut self, part: PartId) {
        let Some((object, _)) = self.document().part(part) else { return };
        let copies = object.instances.iter().map(|c| c.id).collect();
        self.selection = Selection { copies, part: Some(part), ..Selection::default() };
    }

    pub fn select_object(&mut self, object: ObjectId, extend: bool) {
        let object = self.document().object(object);
        let copies: Vec<_> = object.iter().flat_map(|o| o.instances.iter().map(|c| c.id)).collect();
        self.select(copies, extend);
    }

    pub fn select_objects(&mut self, objects: &[ObjectId]) {
        let objects = self.document().objects.iter().filter(|object| objects.contains(&object.id));
        let copies: Vec<_> = objects.flat_map(|o| o.instances.iter().map(|copy| copy.id)).collect();
        self.select(copies, false);
    }

    pub(super) fn place(&mut self, objects: Vec<Object>, at: Option<(PlateId, DVec2)>) -> Vec<ObjectId> {
        self.close_view();
        let plate = at.map_or(self.plate, |(plate, _)| plate);
        let first = self.document().objects.is_empty();
        let count = objects.len();
        let label =
            if count == 1 { format!("Add {}", objects[0].name) } else { format!("Add {count} objects") };
        let volume = self.resolved.volume.clone();
        let spot = at.map(|(_, spot)| spot).filter(|_| count == 1);
        let ids = self.edit(&label, None, |d| {
            let put = |object| put(d, object, plate, spot, &volume);
            objects.into_iter().map(put).collect::<Vec<_>>()
        });
        let owner = |copies: &Vec<InstanceId>| Some(self.document().instance(*copies.first()?)?.0.id);
        let objects = ids.iter().filter_map(owner).collect();
        self.plate = plate;
        self.stage.go(Place::Prepare);
        self.select(ids.into_iter().flatten(), false);
        self.selection.is_new = true;
        if first {
            self.requests.push(Request::Frame(self.plate_bounds(plate)));
        }
        objects
    }

    pub fn add_shape(&mut self, shape: Shape) {
        let object = Object::new(shape.label(), [Part::new(shape.label(), shape.mesh())]);
        self.place(vec![object], None);
    }

    /// Adds a shape to an object, as a modifier or the like.
    pub fn add_part(&mut self, object: ObjectId, kind: PartKind, shape: Shape) {
        let label = kind_label(kind);
        let part = self.edit(&format!("Add {}", label.to_lowercase()), None, |d| {
            let bounds = d.object(object)?.bounds(&DAffine3::IDENTITY);
            let mesh = shape.mesh();
            // Half as large as the object and in its middle, so that it is seen and does something.
            let own = mesh.bounds();
            let scale = bounds.size().max_element() / f64::from(own.size().max_element()) * 0.5;
            let transform = DAffine3::from_translation(bounds.center())
                * DAffine3::from_scale(DVec3::splat(scale))
                * DAffine3::from_translation(-own.center().as_dvec3());
            let name = format!("{label} {}", shape.label().to_lowercase());
            d.add_part(object, Part::new(name, mesh).with_kind(kind).with_transform(transform))
        });
        if let Some(part) = part {
            self.select_part(part);
        }
    }

    pub fn rename_object(&mut self, id: ObjectId, name: &str) {
        let name = name.trim();
        if !name.is_empty() && self.document().object(id).is_some_and(|o| o.name != name) {
            self.edit("Rename", None, |d| {
                if let Some(object) = d.object_mut(id) {
                    object.name = name.into();
                }
            });
        }
    }

    pub fn set_filament(&mut self, slot: usize) {
        let (objects, part) = (self.selected_objects(), self.selection.part);
        self.edit("Assign filament", None, |d| match part {
            Some(part) => _ = d.assign_part_filament(part, Some(slot)),
            None => d.assign_filament(&objects, slot),
        });
    }

    /// The slot that all of the selection is printed with, if it is one.
    pub fn selected_filament(&self) -> Option<usize> {
        if let Some((object, part, _)) = self.selected_part() {
            return Some(object.filament_of(part));
        }
        let mut slots = self.selected().filter_map(|id| Some(self.document().instance(id)?.0.filament()));
        let first = slots.next()?;
        slots.all(|slot| slot == first).then_some(first)
    }

    /// The first selected thing: where it is on its plate, and its bounds there.
    pub fn first_placed(&self) -> Option<(DAffine3, Bounds<DVec3>)> {
        if let Some((_, part, copy)) = self.selected_part() {
            let transform = copy.transform * part.transform;
            return Some((transform, part.mesh.extent(&transform)));
        }
        let (object, copy) = self.document().instance(self.selected().next()?)?;
        Some((copy.transform, object.bounds(&copy.transform)))
    }

    /// What a drag starts from.
    pub fn grab(&self) -> Grab {
        if let Some((_, part, copy)) = self.selected_part() {
            return Grab::Part(part.id, copy.id, copy.transform * part.transform);
        }
        let document = self.document();
        let copies = self.selected().filter_map(|id| Some((id, document.instance(id)?.1.transform)));
        Grab::Copies(copies.collect())
    }

    /// Applies a drag that started at `from` around `center`, in world coordinates.
    pub fn drag(&mut self, from: &Grab, center: Vec3, drag: GizmoDrag, tag: u64) {
        let label = match drag {
            GizmoDrag::Translate(_) => "Move",
            GizmoDrag::Rotate(..) => "Rotate",
            GizmoDrag::Scale(_) => "Scale",
        };
        let center_for = |id| {
            let plate = self.document().instance(id).and_then(|(_, c)| c.plate);
            (center - plate.map_or(Vec3::ZERO, |p| self.plate_origin(p))).as_dvec3()
        };
        match from {
            Grab::Part(part, copy, from) => {
                let to = dragged(from, center_for(*copy), drag);
                self.edit(label, Some(tag), |d| move_part(d, *part, *copy, to));
            }
            Grab::Copies(from) => {
                let to = from.iter().map(|(id, from)| (*id, dragged(from, center_for(*id), drag)));
                let to: Vec<_> = to.collect();
                let rest = !matches!(drag, GizmoDrag::Translate(_));
                self.edit(label, Some(tag), |d| {
                    for (id, transform) in to {
                        d.edit_instances(&[id], |object, copy| {
                            copy.transform = transform;
                            if rest {
                                object.rest(&mut copy.transform);
                            }
                        });
                    }
                });
            }
        }
    }

    /// Ends a drag: copies dropped over another plate now belong to it.
    pub fn drop_selection(&mut self) {
        let mut moves = Vec::new();
        for (_, copy) in self.selected().filter_map(|id| self.document().instance(id)) {
            let bounds = self.world_bounds(copy);
            if self.selection.part.is_some() || bounds.is_empty() {
                continue;
            }
            let Some((plate, _)) = self.plate_under(bounds.center().truncate()) else { continue };
            if Some(plate) != copy.plate {
                let from = copy.plate.map_or(Vec3::ZERO, |p| self.plate_origin(p));
                moves.push((copy.id, plate, (from - self.plate_origin(plate)).as_dvec3()));
            }
        }
        if let Some(&(_, plate, _)) = moves.first() {
            // Joins the drag that brought them here.
            let tag = self.history.open_tag();
            self.edit("Move", tag, |d| {
                for (id, plate, offset) in moves {
                    if let Some(copy) = d.instance_mut(id) {
                        copy.plate = Some(plate);
                        copy.transform.translation += offset;
                    }
                }
            });
            self.plate = plate;
        }
        self.seal();
    }

    /// Changes the transform of the selected part or of every selected copy. `rest` puts copies back on the plate.
    pub fn transform_selection(
        &mut self,
        label: &str,
        tag: Option<u64>,
        rest: bool,
        change: impl Fn(Placed) -> DAffine3,
    ) {
        if let Some((_, part, copy)) = self.selected_part() {
            let (id, copy, mesh) = (part.id, copy.clone(), part.mesh.clone());
            let extent = |by: &DAffine3| mesh.extent(by);
            let to = change(Placed { transform: copy.transform * part.transform, extent: &extent });
            self.edit(label, tag, |d| move_part(d, id, copy.id, to));
            return;
        }
        let ids: Vec<_> = self.selected().collect();
        if ids.is_empty() {
            return;
        }
        self.edit(label, tag, |d| {
            d.edit_instances(&ids, |object, copy| {
                let extent = |by: &DAffine3| object.bounds(by);
                copy.transform = change(Placed { transform: copy.transform, extent: &extent });
                if rest {
                    object.rest(&mut copy.transform);
                }
            });
        });
    }

    /// Turns everything selected until one of its angles has this value.
    pub fn turn_to(&mut self, axis: usize, degrees: f64, tag: Option<u64>) {
        self.transform_selection("Rotate", tag, true, |placed| {
            let was = angles(&placed.transform);
            let mut is = was;
            is[axis] = degrees;
            let by = rotation(is) * rotation(was).inverse();
            placed.about_center(DMat3::from_quat(by.normalize()))
        });
    }

    pub(super) fn reset_transform(&mut self) {
        self.transform_selection("Reset rotation and scale", None, true, |placed| placed.reset());
    }

    pub(super) fn mirror(&mut self, factors: DVec3) {
        self.transform_selection("Mirror", None, true, |placed| {
            placed.about_center(DMat3::from_diagonal(factors))
        });
    }

    /// Turns a copy so that the face with this normal, in the coordinates of the object, lies on the plate.
    pub fn place_on_face(&mut self, copy: InstanceId, normal: DVec3) {
        self.select([copy], false);
        self.edit("Lay flat", None, |d| {
            d.edit_instances(&[copy], |object, copy| {
                copy.transform = edit::place_on_face(object, &copy.transform, normal);
            });
        });
    }

    /// Moves a copy, or only one of its parts, until its face touches another, middle on middle. Both are in the world.
    // Orca: Measure.cpp::get_assembly_action
    pub fn mate(&mut self, copy: InstanceId, part: Option<PartId>, face: &Feature, onto: &Feature) {
        let (Feature::Face { normal: a, .. }, Feature::Face { normal: b, .. }) = (face, onto) else { return };
        let turn = DQuat::from_rotation_arc(a.normalize(), -b.normalize());
        let by = DAffine3::from_translation(onto.centre())
            * DAffine3::from_quat(turn)
            * DAffine3::from_translation(-face.centre());
        let Some((_, instance)) = self.document().instance(copy) else { return };
        // From the world to where transforms of copies apply, or those of parts.
        let mut frame = self.placement(instance);
        if part.is_none() {
            frame *= instance.transform.inverse();
        }
        let by = frame.inverse() * by * frame;
        self.edit("Put faces together", None, |document| match part {
            None => {
                document.edit_instances(&[copy], |_, copy| copy.transform = by * copy.transform);
            }
            Some(part) => {
                if let Some(part) = document.part_mut(part) {
                    part.transform = by * part.transform;
                }
            }
        });
    }

    /// The selection keeps its places, except for copies that would end up in something that stands there.
    pub fn move_to_plate(&mut self, plate: PlateId) {
        let ids: Vec<_> = self.selected().collect();
        let volume = self.resolved.volume.clone();
        self.edit("Move to plate", None, |d| {
            let there: Vec<_> = d.on_plate(plate).filter(|(_, copy)| !ids.contains(&copy.id)).collect();
            let taken: Vec<_> = there.iter().map(|(object, copy)| object.bounds(&copy.transform)).collect();
            d.move_to_plate(&ids, None);
            for (count, id) in ids.iter().enumerate() {
                let Some((object, copy)) = d.instance(*id) else { continue };
                let own = object.bounds(&copy.transform);
                let is_apart = |other: &Bounds<DVec3>| {
                    let (a, b) = (own.min.max(other.min), own.max.min(other.max));
                    a.x >= b.x || a.y >= b.y
                };
                if count < EASY_TO_PLACE && !taken.iter().all(is_apart) {
                    let spot = free_spot(d, plate, &volume, own.size().truncate()).extend(0.0);
                    let shift = (spot - own.center()).with_z(0.0);
                    d.transform_instances(&[*id], DAffine3::from_translation(shift));
                }
                d.move_to_plate(&[*id], Some(plate));
            }
        });
        self.plate = plate;
    }

    /// The same with a plate that is made for it.
    pub fn move_to_new_plate(&mut self) {
        let ids: Vec<_> = self.selected().collect();
        let plate = self.edit("Move to a new plate", None, |document| {
            let plate = document.add_plate();
            document.move_to_plate(&ids, Some(plate));
            plate
        });
        self.plate = plate;
        self.requests.push(Request::Frame(self.plate_bounds(plate)));
    }

    /// What the plate on show is printed on. `None` for what the whole project is.
    pub fn set_plate_surface(&mut self, surface: Option<BedType>) {
        let plate = self.plate;
        self.edit("Change build surface", None, |document| {
            let Some(plate) = document.plates.get_mut(plate) else { return };
            match surface {
                Some(surface) => plate.settings.set(keys::BED_TYPE, surface),
                None => _ = plate.settings.remove(keys::BED_TYPE),
            }
        });
    }

    /// What the selected part does.
    pub fn set_part_kind(&mut self, kind: PartKind) {
        let Some(part) = self.selection.part else { return };
        if !self.edit("Change what a part does", None, |document| document.set_part_kind(part, kind)) {
            self.fail("An object needs at least one solid part.");
        }
    }

    /// Why nothing can be inserted between the layers on show, if so.
    // Orca: IMSlider.cpp::IMSlider::render_add_menu
    pub fn why_no_layer_events(&self) -> Option<&'static str> {
        if self.is_viewing() {
            Some("This file is finished. Open its project to insert something.")
        } else if self.job(self.plate).is_by_object() {
            // There are several layers at every height.
            Some("Not while objects are printed one after the other.")
        } else {
            None
        }
    }

    /// Adds something that happens before the layer at its height, in place of what did so far.
    pub fn add_layer_event(&mut self, event: CustomGcodeItem) {
        let plate = self.plate;
        self.edit("Add layer event", None, |d| {
            if let Some(plate) = d.plates.get_mut(plate) {
                let items = &mut plate.custom_gcode.items;
                items.retain(|e| (e.print_z - event.print_z).abs() > 1e-3);
                items.push(event);
                items.sort_by(|a, b| a.print_z.total_cmp(&b.print_z));
            }
        });
    }

    pub fn remove_layer_event(&mut self, z: f64) {
        let plate = self.plate;
        self.edit("Remove layer event", None, |d| {
            if let Some(plate) = d.plates.get_mut(plate) {
                plate.custom_gcode.items.retain(|e| (e.print_z - z).abs() > 1e-3);
            }
        });
    }

    pub(super) fn delete(&mut self) {
        if let Some(part) = self.selection.part {
            if self.edit("Delete part", None, |d| d.remove_part(part)) {
                self.note(NoteKind::Info, "Deleted part", Some(NoteAction::Undo));
            } else {
                self.fail("An object needs at least one solid part.");
            }
            return;
        }
        let document = self.document();
        let locked =
            |copy: &Instance| copy.plate.and_then(|id| document.plate(id)).is_some_and(|plate| plate.locked);
        let doomed: BTreeSet<_> = self
            .selected()
            .filter(|id| document.instance(*id).is_some_and(|(_, copy)| !locked(copy)))
            .collect();
        if doomed.is_empty() {
            return self.fail("This plate is locked.");
        }
        let label = match doomed.first().and_then(|id| document.instance(*id)) {
            Some((object, _)) if doomed.len() == 1 => format!("Deleted {}", object.name),
            _ => format!("Deleted {}", counted(doomed.len(), "object")),
        };
        self.edit("Delete", None, |d| d.remove_instances(|copy| doomed.contains(&copy.id)));
        self.note(NoteKind::Info, label, Some(NoteAction::Undo));
    }

    /// Adds a linked copy of everything selected, beside the originals.
    pub(super) fn duplicate(&mut self) {
        let volume = self.resolved.volume.clone();
        let chosen: Vec<_> = self.selected().collect();
        let ids = self.edit("Duplicate", None, |d| {
            let mut ids = Vec::new();
            for id in chosen {
                let Some((object, copy)) = d.instance(id).map(|(o, c)| (o.clone(), c.clone())) else {
                    continue;
                };
                let mut copy = Instance::clone(&copy);
                let bounds = object.bounds(&copy.transform);
                if let Some(plate) = copy.plate {
                    let spot = free_spot(d, plate, &volume, bounds.size().truncate());
                    copy.transform.translation += (spot - bounds.center().truncate()).extend(0.0);
                }
                ids.extend(d.add_instances(object.id, [copy]));
            }
            ids
        });
        self.select(ids, false);
    }

    pub(super) fn copy(&mut self) {
        let chosen = |o: &Object| {
            let of = o.instances.iter().filter(|c| self.selection.copies.contains(&c.id));
            of.map(|c| c.transform).collect::<Vec<_>>()
        };
        let objects = self.document().objects.iter().map(|o| (o.clone(), chosen(o)));
        self.clipboard = objects.filter(|(_, copies)| !copies.is_empty()).collect();
        self.pasted = 0;
    }

    pub(super) fn paste(&mut self) {
        self.pasted += 1;
        let shift = DAffine3::from_translation(DVec3::new(8.0, -8.0, 0.0) * f64::from(self.pasted));
        let (clipboard, plate) = (self.clipboard.clone(), self.plate);
        let ids = self.edit("Paste", None, |d| {
            let mut ids = Vec::new();
            for (object, transforms) in &clipboard {
                let mut object = Object::clone(object);
                object.instances = transforms.iter().map(|t| Instance::new(plate, shift * *t)).collect();
                ids.extend(copies_of(d, [object]));
            }
            ids
        });
        self.select(ids, false);
    }

    pub(super) fn split(&mut self) {
        let Some(object) =
            self.selected_objects().first().and_then(|id| self.document().object(*id)).cloned()
        else {
            return;
        };
        let Some(pieces) = edit::split_to_objects(&object) else {
            return self.note(NoteKind::Info, format!("“{}” is a single body", object.name), None);
        };
        let ids = self.edit("Split", None, |d| {
            let ids = d.replace_object(object.id, pieces);
            ids.into_iter().flat_map(|id| instances_of(d, id)).collect::<Vec<_>>()
        });
        self.select(ids, false);
    }

    /// Makes a part of each body of the selected part or object.
    pub(super) fn split_parts(&mut self) {
        let Some(object) =
            self.selected_objects().first().and_then(|id| self.document().object(*id)).cloned()
        else {
            return;
        };
        let chosen: Vec<PartId> = match self.selection.part {
            Some(part) => vec![part],
            None => object.solids().map(|p| p.id).collect(),
        };
        let mut split = None;
        for part in chosen {
            split = edit::split_part(split.as_ref().unwrap_or(&object), part).or(split);
        }
        let Some(split) = split else {
            return self.note(NoteKind::Info, format!("“{}” is a single body", object.name), None);
        };
        self.edit("Split into parts", None, |d| d.replace_object(object.id, [split]));
    }

    /// Joins the selected objects, as they stand, into one with several parts.
    pub(super) fn merge(&mut self) {
        let document = self.document().clone();
        let mut chosen: Vec<(&Object, &Instance)> = self
            .selected()
            .filter_map(|id| document.instance(id))
            .map(|(object, copy)| (&**object, &**copy))
            .collect();
        let Some((first, copy)) = chosen.first().copied() else { return };
        // Places are relative to plates, so only what shares one can be joined.
        chosen.retain(|(_, c)| c.plate == copy.plate);
        let merged = match edit::assemble(&first.name, &chosen) {
            Ok(merged) => merged,
            Err(error) => return self.fail(error.to_string()),
        };
        let gone: BTreeSet<_> = chosen.iter().map(|(_, c)| c.id).collect();
        let ids = self.edit("Combine", None, |d| {
            d.remove_instances(|c| gone.contains(&c.id));
            copies_of(d, [merged])
        });
        self.select(ids, false);
    }

    pub(super) fn make_independent(&mut self) {
        let ids: Vec<_> = self.selected().collect();
        let ids = self.edit("Make independent", None, |d| {
            let made = d.make_independent(&ids);
            made.into_iter().flat_map(|id| instances_of(d, id)).collect::<Vec<_>>()
        });
        self.select(ids, false);
    }

    pub(super) fn duplicate_plate(&mut self) {
        let from = self.plate;
        let Some(id) = self.edit("Duplicate plate", None, |d| d.duplicate_plate(from)) else { return };
        self.set_plate(id);
        self.requests.push(Request::Frame(self.plate_bounds(id)));
    }
}

fn instances_of(document: &Document, object: ObjectId) -> Vec<InstanceId> {
    document.object(object).map(|o| o.instances.iter().map(|c| c.id).collect()).unwrap_or_default()
}

/// Adds objects and returns their copies.
pub(super) fn copies_of(
    document: &mut Document,
    objects: impl IntoIterator<Item = Object>,
) -> Vec<InstanceId> {
    let ids: Vec<_> = objects.into_iter().map(|object| document.insert(object)).collect();
    ids.into_iter().flat_map(|id| instances_of(document, id)).collect()
}

/// Adds an object with one copy at `at`, or in a free place. Returns its copies.
pub(super) fn put(
    document: &mut Document,
    mut object: Object,
    plate: PlateId,
    at: Option<DVec2>,
    volume: &BuildVolume,
) -> Vec<InstanceId> {
    // Files can say how copies stand. Where, was meant for another plate.
    let mut turns: Vec<DMat3> = object.instances.iter().map(|copy| copy.transform.matrix3).collect();
    if turns.is_empty() {
        turns.push(DMat3::IDENTITY);
    }
    object.instances = Default::default();
    let mut made = Vec::new();
    if turns.len() > EASY_TO_PLACE {
        return put_many(document, object, plate, &turns, volume);
    }
    for turn in turns {
        let mut transform = DAffine3::from_mat3(turn);
        let size = object.bounds(&transform).size().truncate();
        let spot = at.unwrap_or_else(|| free_spot(document, plate, volume, size));
        transform.translation = spot.extend(0.0);
        object.rest(&mut transform);
        match made.first() {
            None => {
                object.instances = [Instance::new(plate, transform)].into_iter().collect();
                made = copies_of(document, [object.clone()]);
            }
            Some(first) => {
                let id = document.instance(*first).map(|(object, _)| object.id);
                made.extend(
                    id.map(|id| document.add_instances(id, [Instance::new(plate, transform)]))
                        .into_iter()
                        .flatten(),
                );
            }
        }
    }
    made
}

/// Puts copies in rows around the middle of the plate, whether they fit or not.
fn put_many(
    document: &mut Document,
    mut object: Object,
    plate: PlateId,
    turns: &[DMat3],
    volume: &BuildVolume,
) -> Vec<InstanceId> {
    let sizes = turns.iter().map(|turn| object.bounds(&DAffine3::from_mat3(*turn)).size().truncate());
    let step = sizes.fold(DVec2::ZERO, DVec2::max) + 4.0;
    let columns = (turns.len() as f64).sqrt().ceil() as usize;
    let first = volume.outline.bounds().center() - step * (columns - 1) as f64 / 2.0;
    let copies = turns.iter().enumerate().map(|(i, turn)| {
        let mut transform = DAffine3::from_mat3(*turn);
        let at = first + step * DVec2::new((i % columns) as f64, (i / columns) as f64);
        transform.translation = at.extend(0.0);
        object.rest(&mut transform);
        Instance::new(plate, transform)
    });
    object.instances = copies.collect::<Vec<_>>().into_iter().collect();
    copies_of(document, [object])
}

/// Gives a part a new place on the plate, as seen in a copy.
fn move_part(document: &mut Document, part: PartId, seen_in: InstanceId, to: DAffine3) {
    let Some((object, copy)) = document.instance(seen_in) else { return };
    let (object, home) = (object.id, copy.transform.inverse());
    if let Some(part) = document.part_mut(part) {
        part.transform = home * to;
    }
    // The origin of an object follows its footprint.
    if let Some(object) = document.object_mut(object) {
        object.recenter_in_place();
    }
}

fn dragged(from: &DAffine3, center: DVec3, drag: GizmoDrag) -> DAffine3 {
    match drag {
        GizmoDrag::Translate(by) => DAffine3::from_translation(by.as_dvec3()) * *from,
        GizmoDrag::Rotate(axis, angle) => {
            let turn = DMat3::from_axis_angle(axis.as_dvec3().normalize(), f64::from(angle));
            edit::about(center, turn) * *from
        }
        GizmoDrag::Scale(factors) => {
            let factors = factors.as_dvec3();
            // Scaling a turned object along world axes would shear it, so each of its own axes takes the factors of the
            // world axes it points along.
            let own = |axis: DVec3| {
                let axis = axis.normalize_or_zero();
                (axis * axis).dot(factors)
            };
            let m = from.matrix3;
            let own = DVec3::new(own(m.x_axis), own(m.y_axis), own(m.z_axis));
            DAffine3 {
                matrix3: m * DMat3::from_diagonal(own),
                translation: center + factors * (from.translation - center),
            }
        }
    }
}

/// The free place for something of this size closest to the middle of the plate. The middle if there is none.
fn free_spot(document: &Document, plate: PlateId, volume: &BuildVolume, size: DVec2) -> DVec2 {
    const GAP: f64 = 4.0;
    const STEP: f64 = 5.0;
    let bed = volume.outline.bounds();
    let occupied = document.on_plate(plate).map(|(o, c)| o.bounds(&c.transform));
    let occupied =
        occupied.filter(|b| !b.is_empty()).map(|b| (b.min.truncate() - GAP, b.max.truncate() + GAP));
    let excluded = volume.excluded.iter().map(|area| {
        let bounds: Bounds<DVec2> = area.outline.iter().copied().collect();
        (bounds.min, bounds.max)
    });
    let taken: Vec<(DVec2, DVec2)> = occupied.chain(excluded).collect();
    let round = matches!(volume.outline, rslicer_model::Outline::Circle { .. });
    let half = size / 2.0;
    let free = |at: DVec2| {
        let (min, max) = (at - half, at + half);
        let corners = [min, max, DVec2::new(min.x, max.y), DVec2::new(max.x, min.y)];
        corners.iter().all(|p| if round { volume.outline.contains(*p) } else { bed.contains(*p) })
            && taken.iter().all(|(a, b)| max.x <= a.x || min.x >= b.x || max.y <= a.y || min.y >= b.y)
    };
    let steps = (bed.size().max_element() / 2.0 / STEP) as i32;
    let mut best: Option<(f64, DVec2)> = None;
    for y in -steps..=steps {
        for x in -steps..=steps {
            let at = bed.center() + DVec2::new(f64::from(x), f64::from(y)) * STEP;
            let distance = at.distance_squared(bed.center());
            if best.is_none_or(|(d, _)| distance < d) && free(at) {
                best = Some((distance, at));
            }
        }
    }
    best.map_or(bed.center(), |(_, at)| at)
}
