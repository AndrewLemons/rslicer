//! The open project and everything that happens to it. Views read this and call [`Workspace::run`] or a method; they never
//! change the document themselves.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use glam::{Mat3, Mat4, Quat, Vec2, Vec3};
use rslicer_render::{Aabb, GizmoDrag, View};

use super::command::{Command, Shortcuts};
use super::document::{
    Copy, Document, FILAMENT_COLORS, Filament, Id, LayerEvent, Object, Part, PartRole, Transform,
};
use super::history::History;
use super::prefs::Prefs;
use super::settings_list::{self, Editor, Target};
use crate::engine::{
    Calibration, Catalogue, EngineApi, EngineError, Fix, Gcode, GcodeError, ImportedObject, Library, Mesh,
    Preset, PrinterModel, Problem, Scope, Severity, Shape, SliceRequest, Sliced, Values,
};
use crate::jobs::{JobKey, Jobs};
use crate::printers::{PrintJob, PrinterApi, SendError};

/// Plates stand in rows of this many, so adding one never moves the others.
const COLUMNS: usize = 3;
/// Space between plates, as a share of their size.
const PLATE_GAP: f32 = 0.2;
const AUTO_SLICE_DELAY: Duration = Duration::from_millis(600);

#[derive(Clone, Default, PartialEq, Debug)]
pub struct Selection {
    pub copies: BTreeSet<Id>,
    /// A part of the one selected object.
    pub part: Option<Id>,
}

impl Selection {
    pub fn is_empty(&self) -> bool {
        self.copies.is_empty()
    }
}

/// What dragging in the viewport does.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Tool {
    #[default]
    Select,
    Move,
    Rotate,
    Scale,
    PlaceOnFace,
    Measure,
}

/// A message for the user.
#[derive(Clone, PartialEq, Debug)]
pub struct Note {
    pub kind: NoteKind,
    pub text: String,
    pub action: Option<NoteAction>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NoteKind {
    Info,
    Success,
    Error,
}

#[derive(Clone, PartialEq, Debug)]
pub enum NoteAction {
    Undo,
    Reveal(PathBuf),
    /// Drop the changes that were carried over to another preset.
    DiscardChanges(Scope, usize),
}

/// Something only the shell can do.
#[derive(Clone, PartialEq, Debug)]
pub enum Request {
    PickOpen,
    PickImport,
    PickProject,
    PickGcode,
    Discard(Pending),
    Palette,
    FindSetting,
    /// Scrolls to a setting and draws attention to it.
    ShowSetting(&'static str),
    Frame(Aabb),
    View(View),
    ToggleOrthographic,
    ToggleSection,
    ToggleOverhangs,
    ToggleGcode,
    ToggleLeftPanel,
    Sheet(Sheet),
}

/// What waits for the user to give up unsaved changes.
#[derive(Clone, PartialEq, Debug)]
pub enum Pending {
    New,
    Open(PathBuf),
    Quit,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Sheet {
    Print,
    Printers,
    Calibration,
    Presets,
    Preferences,
    Shortcuts,
}

pub struct Outcome {
    pub fingerprint: u64,
    pub sliced: Arc<Sliced>,
}

enum Done {
    Imported(Result<Vec<ImportedObject>, EngineError>, Option<(Id, Vec2)>),
    Loaded(PathBuf, Result<Document, EngineError>),
    Saved(PathBuf, u64, Result<(), EngineError>),
    Exported(PathBuf, Result<(), EngineError>),
    Checked(Id, u64, Vec<Problem>),
    Sliced(Id, u64, Result<Sliced, EngineError>),
    Arranged(Id, Result<Vec<(Id, Transform)>, EngineError>),
    Oriented(Result<Vec<(Id, Quat)>, EngineError>),
    Sent(String, bool, Result<(), SendError>),
}

pub struct Workspace {
    pub engine: Arc<dyn EngineApi>,
    pub library: Arc<Library>,
    pub catalogue: Arc<Catalogue>,
    pub prefs: Prefs,
    pub shortcuts: Shortcuts,
    pub selection: Selection,
    pub tool: Tool,
    pub show_toolpaths: bool,
    pub file: Option<PathBuf>,
    pub notes: Vec<Note>,
    pub requests: Vec<Request>,
    history: History<Document>,
    saved: u64,
    plate: Id,
    jobs: Jobs<Done>,
    results: HashMap<Id, Outcome>,
    problems: HashMap<Id, (u64, Vec<Problem>)>,
    /// Bounds of every copy on its plate, with what they were computed from.
    bounds: HashMap<Id, (Arc<Object>, Transform, Aabb)>,
    fingerprints: (u64, HashMap<Id, u64>),
    changed_at: Instant,
    clipboard: Vec<(Arc<Object>, Vec<Transform>)>,
    pasted: u32,
}

impl Workspace {
    /// `wake` asks for a redraw and may be called from any thread.
    pub fn new(
        engine: Arc<dyn EngineApi>,
        prefs: Prefs,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Result<Self, EngineError> {
        let (library, catalogue) = rayon::join(|| engine.library(), || engine.catalogue());
        let mut library = library?;
        library.qualities.extend(prefs.qualities.iter().cloned());
        library.filaments.extend(prefs.filaments.iter().cloned());
        let document = fresh(&prefs);
        Ok(Self {
            engine,
            library: Arc::new(library),
            catalogue: Arc::new(catalogue?),
            shortcuts: Shortcuts::new(prefs.shortcuts.clone()),
            prefs,
            selection: Selection::default(),
            tool: Tool::default(),
            show_toolpaths: false,
            file: None,
            notes: Vec::new(),
            requests: Vec::new(),
            plate: document.plates[0].id,
            history: History::new(document),
            saved: 0,
            jobs: Jobs::new(wake),
            results: HashMap::new(),
            problems: HashMap::new(),
            bounds: HashMap::new(),
            fingerprints: (u64::MAX, HashMap::new()),
            changed_at: Instant::now(),
            clipboard: Vec::new(),
            pasted: 0,
        })
    }

    // ---- Reading ----

    pub fn document(&self) -> &Arc<Document> {
        self.history.present()
    }

    pub fn undo_label(&self) -> Option<&str> {
        self.history.undo_label()
    }

    pub fn redo_label(&self) -> Option<&str> {
        self.history.redo_label()
    }

    pub fn is_modified(&self) -> bool {
        self.saved != self.history.revision()
    }

    pub fn name(&self) -> String {
        match &self.file {
            Some(path) => path.file_stem().unwrap_or_default().to_string_lossy().into_owned(),
            None => "Untitled".into(),
        }
    }

    pub fn plate(&self) -> Id {
        self.plate
    }

    pub fn set_plate(&mut self, id: Id) {
        if self.plate != id && self.document().plate(id).is_some() {
            self.plate = id;
            self.selection = Selection::default();
        }
    }

    pub fn printer(&self) -> Option<&PrinterModel> {
        self.library.printer(&self.document().printer.model)
    }

    /// Width, depth and height of the plate; a common size if the printer is unknown.
    pub fn bed(&self) -> Vec3 {
        self.printer().map_or(Vec3::new(220.0, 220.0, 250.0), |p| p.bed.into())
    }

    /// Where the front left corner of a plate is in the viewport's world.
    pub fn plate_origin(&self, plate: Id) -> Vec2 {
        let index = self.document().plate_index(plate);
        let step = self.bed().truncate() * (1.0 + PLATE_GAP);
        Vec2::new((index % COLUMNS) as f32, -((index / COLUMNS) as f32)) * step
    }

    /// Bounds of a copy in the viewport's world.
    pub fn world_bounds(&self, copy: &Copy) -> Aabb {
        let offset = self.plate_origin(copy.plate).extend(0.0);
        match self.bounds.get(&copy.id) {
            Some((_, _, b)) if !b.is_empty() => Aabb::new(b.min + offset, b.max + offset),
            _ => Aabb::EMPTY,
        }
    }

    pub fn selection_bounds(&self) -> Aabb {
        let document = self.document();
        self.selected().fold(Aabb::EMPTY, |b, id| match document.copy(id) {
            Some((_, copy)) => b.union(self.world_bounds(copy)),
            None => b,
        })
    }

    pub fn plate_bounds(&self, plate: Id) -> Aabb {
        let origin = self.plate_origin(plate).extend(0.0);
        Aabb::new(origin, origin + self.bed().truncate().extend(0.0))
    }

    /// The plate and everything on it.
    pub fn filled_bounds(&self, plate: Id) -> Aabb {
        let things = self.document().on_plate(plate).map(|(_, copy)| self.world_bounds(copy));
        things.fold(self.plate_bounds(plate), Aabb::union)
    }

    pub fn selected(&self) -> impl Iterator<Item = Id> + '_ {
        self.selection.copies.iter().copied()
    }

    /// Objects with a selected copy, in document order.
    pub fn selected_objects(&self) -> Vec<Id> {
        let chosen = |o: &&Arc<Object>| o.copies.iter().any(|c| self.selection.copies.contains(&c.id));
        self.document().objects.iter().filter(chosen).map(|o| o.id).collect()
    }

    /// Whose settings the panel edits when it shows print settings.
    pub fn print_target(&self) -> Target {
        if let Some(part) = self.selection.part {
            return Target::Part(part);
        }
        match self.selected_objects() {
            objects if objects.is_empty() => Target::Print,
            objects => Target::Objects(objects),
        }
    }

    pub fn editor(&self) -> Editor<'_> {
        Editor { document: self.document(), library: &self.library, catalogue: &self.catalogue }
    }

    /// A print-wide setting as a number, or 0.
    pub fn number(&self, scope: Scope, slot: usize, key: &str) -> f64 {
        let value = self.document().value(&self.library, &self.catalogue, scope, slot, key);
        crate::engine::settings::number(&value).unwrap_or(0.0)
    }

    pub fn result(&self, plate: Id) -> Option<&Outcome> {
        self.results.get(&plate)
    }

    /// See [`Document::fingerprint`]; current as of the last [`Workspace::tick`] or edit.
    pub fn fingerprint(&self, plate: Id) -> u64 {
        self.fingerprints.1.get(&plate).copied().unwrap_or_default()
    }

    /// The document changed since the plate was sliced.
    pub fn is_stale(&self, plate: Id) -> bool {
        self.results.get(&plate).is_some_and(|r| Some(&r.fingerprint) != self.fingerprints.1.get(&plate))
    }

    pub fn is_sliced(&self, plate: Id) -> bool {
        self.results.contains_key(&plate) && !self.is_stale(plate)
    }

    pub fn is_slicing(&self, plate: Id) -> bool {
        self.jobs.get(JobKey::Slice(plate.0)).is_some()
    }

    pub fn has_printable(&self, plate: Id) -> bool {
        self.document().on_plate(plate).any(|(_, c)| c.printable)
    }

    /// Problems of a plate: live checks first, then what slicing found.
    pub fn problems(&self, plate: Id) -> impl Iterator<Item = &Problem> {
        let sliced = self.results.get(&plate).filter(|_| !self.is_stale(plate));
        let found = self.problems.get(&plate).map(|(_, p)| p.as_slice()).unwrap_or_default();
        found.iter().chain(sliced.map(|r| r.sliced.problems.as_slice()).unwrap_or_default())
    }

    pub fn is_blocked(&self, plate: Id) -> bool {
        self.problems(plate).any(|p| p.severity == Severity::Error)
    }

    /// Jobs worth showing.
    pub fn activity(&self) -> impl Iterator<Item = &crate::jobs::Job> {
        self.jobs.running().iter().filter(|j| j.key != JobKey::Check)
    }

    pub fn stop_job(&mut self, id: u64) {
        self.jobs.stop(|job| job.id() == id);
    }

    pub fn is_idle(&self) -> bool {
        self.jobs.running().is_empty()
    }

    fn job(&self, plate: Id) -> SliceRequest {
        SliceRequest {
            document: self.document().clone(),
            plate,
            library: self.library.clone(),
            catalogue: self.catalogue.clone(),
        }
    }

    // ---- Time passing ----

    /// Collects finished jobs and starts the ones that changes call for. Returns when to call again even if nothing happens.
    pub fn tick(&mut self) -> Option<Duration> {
        for done in self.jobs.poll() {
            match done {
                Ok(done) => self.finish(done),
                Err(crashed) => self.fail(crashed.to_string()),
            }
        }
        self.refresh();
        let plate = self.plate;
        let fingerprint = self.fingerprints.1.get(&plate).copied().unwrap_or_default();
        let checked = self.problems.get(&plate).is_some_and(|(f, _)| *f == fingerprint);
        // A check in flight finishes first; its result asks for the next one if it is already outdated.
        if !checked && self.jobs.get(JobKey::Check).is_none() {
            let (engine, job) = (self.engine.clone(), self.job(plate));
            self.jobs.start(JobKey::Check, "Checking", move |_| {
                Done::Checked(plate, fingerprint, engine.check(&job))
            });
        }
        let wanted = self.prefs.auto_slice && checked && !self.is_sliced(plate) && !self.is_slicing(plate);
        if wanted && self.has_printable(plate) && !self.is_blocked(plate) {
            let waited = self.changed_at.elapsed();
            if waited < AUTO_SLICE_DELAY {
                return Some(AUTO_SLICE_DELAY - waited);
            }
            self.slice(plate);
        }
        None
    }

    /// Brings everything derived from the document up to date.
    fn refresh(&mut self) {
        let revision = self.history.revision();
        if self.fingerprints.0 == revision {
            return;
        }
        let document = self.history.present().clone();
        if document.plate(self.plate).is_none() {
            self.plate = document.plates[0].id;
        }
        self.fingerprints =
            (revision, document.plates.iter().map(|p| (p.id, document.fingerprint(p.id))).collect());
        self.results.retain(|plate, _| document.plate(*plate).is_some());
        self.problems.retain(|plate, _| document.plate(*plate).is_some());
        self.changed_at = Instant::now();

        let mut old = std::mem::take(&mut self.bounds);
        for (object, copy) in document.copies() {
            let t = copy.transform;
            let bounds = match old.remove(&copy.id) {
                // Moving shifts the bounds; only turning, scaling or new geometry needs a pass over the vertices.
                Some((o, was, b))
                    if same_shape(&o, object) && was.rotation == t.rotation && was.scale == t.scale =>
                {
                    if b.is_empty() {
                        b
                    } else {
                        Aabb::new(b.min + t.position - was.position, b.max + t.position - was.position)
                    }
                }
                _ => object.bounds(&t.matrix()),
            };
            self.bounds.insert(copy.id, (object.clone(), t, bounds));
        }
        self.selection.copies.retain(|id| document.copy(*id).is_some());
        self.selection.part = self.selection.part.filter(|id| document.part(*id).is_some());
    }

    fn finish(&mut self, done: Done) {
        match done {
            Done::Imported(Ok(objects), at) => {
                self.place(objects, at);
                // The usual view shows the whole plate, but not what towers over it.
                let filled = self.filled_bounds(self.plate);
                if filled.max.z > self.bed().max_element() * 0.35 {
                    self.requests.push(Request::Frame(filled));
                }
            }
            Done::Loaded(path, Ok(document)) => {
                self.plate = document.plates[0].id;
                self.history = History::new(document);
                self.saved = self.history.revision();
                self.results.clear();
                self.problems.clear();
                self.bounds.clear();
                self.fingerprints.0 = u64::MAX;
                self.selection = Selection::default();
                self.show_toolpaths = false;
                self.prefs.add_recent(&path);
                self.file = Some(path);
                self.refresh();
                self.requests.push(Request::Frame(self.plate_bounds(self.plate)));
            }
            Done::Saved(path, revision, Ok(())) => {
                self.saved = revision;
                self.prefs.add_recent(&path);
                self.note(NoteKind::Success, format!("Saved {}", file_name(&path)), None);
                self.file = Some(path);
            }
            Done::Exported(path, Ok(())) => {
                let text = format!("Exported {}", file_name(&path));
                self.note(NoteKind::Success, text, Some(NoteAction::Reveal(path)));
            }
            Done::Checked(plate, fingerprint, problems) => {
                self.problems.insert(plate, (fingerprint, problems));
            }
            Done::Sliced(plate, fingerprint, Ok(sliced)) => {
                self.results.insert(plate, Outcome { fingerprint, sliced: Arc::new(sliced) });
            }
            Done::Arranged(plate, Ok(places)) => {
                let total = self.document().on_plate(plate).count();
                let left = total - places.len();
                self.edit("Arrange", None, |d| {
                    for (id, transform) in &places {
                        if let Some(copy) = d.copy_mut(*id) {
                            copy.transform = *transform;
                        }
                    }
                });
                if left > 0 {
                    let text =
                        format!("{left} of {total} do not fit on this plate. Move them to another one.");
                    self.note(NoteKind::Error, text, None);
                }
            }
            Done::Oriented(Ok(turns)) => {
                self.edit("Orient", None, |d| {
                    for (id, rotation) in turns {
                        let Some(object) = d.object(id).cloned() else { continue };
                        for copy in &object.copies {
                            if let Some(copy) = d.copy_mut(copy.id) {
                                copy.transform.rotation = rotation;
                                object.rest(&mut copy.transform);
                            }
                        }
                    }
                });
            }
            Done::Sent(printer, started, Ok(())) => {
                let text = if started { "Printing on" } else { "Sent to" };
                self.note(NoteKind::Success, format!("{text} {printer}"), None);
            }
            Done::Sent(_, _, Err(SendError::Cancelled(_))) => {}
            Done::Sent(_, _, Err(error)) => self.fail(error.to_string()),
            Done::Imported(Err(e), _)
            | Done::Loaded(_, Err(e))
            | Done::Saved(_, _, Err(e))
            | Done::Exported(_, Err(e))
            | Done::Sliced(_, _, Err(e))
            | Done::Arranged(_, Err(e))
            | Done::Oriented(Err(e)) => {
                if !matches!(e, EngineError::Cancelled(_)) {
                    self.fail(e.to_string());
                }
            }
        }
    }

    pub fn note(&mut self, kind: NoteKind, text: impl Into<String>, action: Option<NoteAction>) {
        self.notes.push(Note { kind, text: text.into(), action });
    }

    pub fn fail(&mut self, text: impl Into<String>) {
        self.note(NoteKind::Error, text, None);
    }

    // ---- Changing the document ----

    /// Every change goes through here, so every change can be undone. See [`History::edit`] for `tag`.
    pub fn edit<R>(&mut self, label: &str, tag: Option<u64>, change: impl FnOnce(&mut Document) -> R) -> R {
        let result = self.history.edit(label, tag, change);
        self.refresh();
        result
    }

    /// Ends a run of edits with the same tag.
    pub fn seal(&mut self) {
        self.history.seal();
    }

    pub fn undo(&mut self) {
        if let Some(label) = self.history.undo_label().map(str::to_owned) {
            self.history.undo();
            self.refresh();
            self.note(NoteKind::Info, format!("Undid “{label}”"), None);
        }
    }

    pub fn redo(&mut self) {
        if let Some(label) = self.history.redo_label().map(str::to_owned) {
            self.history.redo();
            self.refresh();
            self.note(NoteKind::Info, format!("Redid “{label}”"), None);
        }
    }

    pub fn set_setting(&mut self, target: &Target, key: &str, value: Option<&str>, tag: Option<u64>) {
        let title = self.catalogue.get(key).map_or(key, |s| s.title.as_str()).to_owned();
        let label = match value {
            Some(_) => format!("Change {}", lower_first(&title)),
            None => format!("Revert {}", lower_first(&title)),
        };
        self.edit(&label, tag, |d| settings_list::write(d, target, key, value));
    }

    /// Reverts everything the target changes.
    pub fn revert_all(&mut self, target: &Target) {
        self.edit("Revert settings", None, |d| match target {
            Target::Objects(ids) => ids.iter().for_each(|id| {
                if let Some(object) = d.object_mut(*id) {
                    object.changes.clear();
                }
            }),
            Target::Part(id) => {
                if let Some(part) = d.part_mut(*id) {
                    part.changes.clear();
                }
            }
            _ => {
                if let Some(values) = d.changes_mut(target.scope(), target.slot()) {
                    values.clear();
                }
            }
        });
        self.note(NoteKind::Info, "Settings reverted", Some(NoteAction::Undo));
    }

    pub fn choose_printer(&mut self, model: &str, nozzle: &str) {
        self.edit("Change printer", None, |d| {
            d.printer.model = model.into();
            d.printer.nozzle = nozzle.into();
        });
        let chosen = super::prefs::MyPrinter { model: model.into(), nozzle: nozzle.into() };
        self.prefs.printers.retain(|p| *p != chosen);
        self.prefs.printers.insert(0, chosen);
        self.kept(Scope::Printer, 0);
        self.requests.push(Request::Frame(self.plate_bounds(self.plate)));
    }

    pub fn choose_quality(&mut self, name: &str) {
        self.edit("Change quality", None, |d| d.quality = name.into());
        self.prefs.quality = name.into();
        self.kept(Scope::Print, 0);
    }

    pub fn choose_filament(&mut self, slot: usize, name: &str) {
        self.edit("Change filament", None, |d| {
            if let Some(filament) = d.filaments.get_mut(slot) {
                filament.preset = name.into();
            }
        });
        if slot == 0 {
            self.prefs.filament = name.into();
        }
        self.kept(Scope::Filament, slot);
    }

    /// Tells the user that their changes survived a change of preset, and offers to drop them.
    fn kept(&mut self, scope: Scope, slot: usize) {
        let count = match scope {
            Scope::Print => self.editor().changed(&Target::Print).len(),
            Scope::Filament => self.editor().changed(&Target::Filament(slot)).len(),
            Scope::Printer => self.editor().changed(&Target::Printer).len(),
        };
        if count > 0 {
            let text = format!("Kept your {}", counted(count, "changed setting"));
            self.note(NoteKind::Info, text, Some(NoteAction::DiscardChanges(scope, slot)));
        }
    }

    pub fn add_filament(&mut self) {
        self.edit("Add filament", None, |d| {
            let color = FILAMENT_COLORS[d.filaments.len() % FILAMENT_COLORS.len()];
            let preset = d.filaments.last().map_or_else(|| "Generic PLA".into(), |f| f.preset.clone());
            d.filaments.push(Filament { preset, color, changes: Values::default() });
        });
    }

    pub fn remove_filament(&mut self, slot: usize) {
        if self.document().filaments.len() < 2 {
            return;
        }
        self.edit("Remove filament", None, |d| {
            d.filaments.remove(slot);
            let shift = |f: usize| {
                if f > slot {
                    f - 1
                } else if f == slot {
                    0
                } else {
                    f
                }
            };
            for object in &mut d.objects {
                let object = Arc::make_mut(object);
                object.filament = shift(object.filament);
                for part in &mut object.parts {
                    part.filament = part.filament.filter(|f| *f != slot).map(shift);
                }
            }
        });
        self.note(NoteKind::Info, format!("Removed filament {}", slot + 1), Some(NoteAction::Undo));
    }

    pub fn save_preset(&mut self, scope: Scope, slot: usize, name: &str) {
        let name = name.trim();
        if name.is_empty() || scope == Scope::Printer {
            return;
        }
        let document = self.document().clone();
        let (base, list) = match scope {
            Scope::Filament => {
                let base = document.filaments.get(slot).and_then(|f| self.library.filament(&f.preset));
                (base, &self.library.filaments)
            }
            _ => (self.library.quality(&document.quality), &self.library.qualities),
        };
        if list.iter().any(|p| p.name == name && !p.own) {
            return self.fail(format!("“{name}” is a built-in preset. Choose another name."));
        }
        let mut values = base.map(|p| p.values.clone()).unwrap_or_default();
        values.extend(document.changes(scope, slot));
        let about = base.map_or_else(String::new, |p| format!("Based on {}", p.name));
        let preset = Preset { name: name.into(), about, values, own: true };
        let library = Arc::make_mut(&mut self.library);
        let (all, own) = match scope {
            Scope::Filament => (&mut library.filaments, &mut self.prefs.filaments),
            _ => (&mut library.qualities, &mut self.prefs.qualities),
        };
        for list in [all, own] {
            list.retain(|p| p.name != name);
            list.push(preset.clone());
        }
        self.edit("Save preset", None, |d| {
            if let Some(changes) = d.changes_mut(scope, slot) {
                changes.clear();
            }
            match scope {
                Scope::Filament => d.filaments[slot].preset = name.into(),
                _ => d.quality = name.into(),
            }
        });
        self.note(NoteKind::Success, format!("Saved preset “{name}”"), None);
    }

    pub fn delete_preset(&mut self, scope: Scope, name: &str) {
        let library = Arc::make_mut(&mut self.library);
        let (all, own) = match scope {
            Scope::Filament => (&mut library.filaments, &mut self.prefs.filaments),
            _ => (&mut library.qualities, &mut self.prefs.qualities),
        };
        all.retain(|p| !(p.own && p.name == name));
        own.retain(|p| p.name != name);
    }

    // ---- Objects ----

    pub fn select(&mut self, copies: impl IntoIterator<Item = Id>, extend: bool) {
        let copies: Vec<Id> = copies.into_iter().collect();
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
        self.selection.part = None;
        let first = self.selection.copies.first().copied();
        if let Some((_, copy)) = first.and_then(|id| self.document().copy(id)) {
            self.plate = copy.plate;
        }
    }

    pub fn select_part(&mut self, part: Id) {
        let Some((object, _)) = self.document().part(part) else { return };
        let copies = object.copies.iter().map(|c| c.id).collect();
        self.selection = Selection { copies, part: Some(part) };
    }

    pub fn select_object(&mut self, object: Id, extend: bool) {
        let copies: Vec<Id> = self
            .document()
            .object(object)
            .map(|o| o.copies.iter().map(|c| c.id).collect())
            .unwrap_or_default();
        self.select(copies, extend);
    }

    fn place(&mut self, objects: Vec<ImportedObject>, at: Option<(Id, Vec2)>) {
        let (plate, target) = at.unwrap_or((self.plate, self.bed().truncate() / 2.0));
        let first = self.document().objects.is_empty();
        let count = objects.len();
        let label =
            if count == 1 { format!("Add {}", objects[0].name) } else { format!("Add {count} objects") };
        let bed = self.bed().truncate();
        let ids = self.edit(&label, None, |d| {
            let mut ids = Vec::new();
            for object in objects {
                let bounds = object.parts.iter().fold(Aabb::EMPTY, |b, (_, m)| b.union(m.bounds()));
                let spot =
                    if at.is_some() && count == 1 { target } else { free_spot(d, plate, bed, bounds.size()) };
                let id = d.add_object(&object.name, object.parts, plate, spot.extend(0.0));
                if let Some(added) = d.object_mut(id) {
                    added.changes = object.changes;
                    ids.extend(added.copies.iter().map(|c| c.id));
                }
            }
            ids
        });
        self.plate = plate;
        self.show_toolpaths = false;
        self.select(ids, false);
        if first {
            self.requests.push(Request::Frame(self.plate_bounds(plate)));
        }
    }

    pub fn add_shape(&mut self, shape: Shape) {
        let mesh = self.engine.shape(shape);
        let name = shape.label().to_owned();
        let object = ImportedObject { parts: vec![(name.clone(), mesh)], name, changes: Values::default() };
        self.place(vec![object], None);
    }

    /// Adds a shape to the selected object, as a modifier or the like.
    pub fn add_part(&mut self, object: Id, role: PartRole, shape: Shape) {
        let mesh = self.engine.shape(shape);
        let part = self.edit(&format!("Add {}", role.label().to_lowercase()), None, |d| {
            let id = d.new_id();
            let object = d.object_mut(object)?;
            let bounds = object.bounds(&Mat4::IDENTITY);
            let size = mesh.bounds().size().max_element();
            // Half as large as the object and in its middle, so that it is seen and does something.
            let scale = bounds.size().max_element() / size * 0.5;
            let matrix = Mat4::from_translation(bounds.center())
                * Mat4::from_scale(Vec3::splat(scale))
                * Mat4::from_translation(-mesh.bounds().center());
            object.parts.push(Part {
                id,
                name: format!("{} {}", role.label(), shape.label().to_lowercase()),
                role,
                mesh,
                matrix,
                filament: None,
                changes: Values::default(),
            });
            Some(id)
        });
        if let Some(part) = part {
            self.select_part(part);
        }
    }

    pub fn rename_object(&mut self, id: Id, name: &str) {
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
            Some(part) => {
                if let Some(part) = d.part_mut(part) {
                    part.filament = Some(slot);
                }
            }
            None => objects.iter().for_each(|id| {
                if let Some(object) = d.object_mut(*id) {
                    object.filament = slot;
                }
            }),
        });
    }

    /// The transforms a drag starts from.
    pub fn transforms(&self) -> Vec<(Id, Transform)> {
        let document = self.document();
        self.selected().filter_map(|id| document.copy(id).map(|(_, c)| (id, c.transform))).collect()
    }

    /// Applies a drag that started at `from` around `center`, in world coordinates.
    pub fn drag(&mut self, from: &[(Id, Transform)], center: Vec3, drag: GizmoDrag, tag: u64) {
        let label = match drag {
            GizmoDrag::Translate(_) => "Move",
            GizmoDrag::Rotate(..) => "Rotate",
            GizmoDrag::Scale(_) => "Scale",
        };
        let origins: Vec<Vec3> = from
            .iter()
            .map(|(id, _)| {
                self.document().copy(*id).map_or(Vec2::ZERO, |(_, c)| self.plate_origin(c.plate)).extend(0.0)
            })
            .collect();
        self.edit(label, Some(tag), |d| {
            for ((id, from), origin) in from.iter().zip(origins) {
                let transform = dragged(*from, center - origin, drag);
                let Some(object) = d.copy(*id).map(|(o, _)| o.clone()) else { continue };
                if let Some(copy) = d.copy_mut(*id) {
                    copy.transform = transform;
                    if !matches!(drag, GizmoDrag::Translate(_)) {
                        object.rest(&mut copy.transform);
                    }
                }
            }
        });
    }

    /// Ends a drag: copies dropped over another plate now belong to it.
    pub fn drop_selection(&mut self) {
        let document = self.document().clone();
        let bed = self.bed().truncate();
        let mut moves = Vec::new();
        for (_, copy) in self.selected().filter_map(|id| document.copy(id)) {
            let bounds = self.world_bounds(copy);
            if bounds.is_empty() {
                continue;
            }
            let center = bounds.center().truncate();
            let over = document.plates.iter().find(|p| {
                let local = center - self.plate_origin(p.id);
                local.min_element() >= 0.0 && local.x <= bed.x && local.y <= bed.y
            });
            if let Some(plate) = over.filter(|p| p.id != copy.plate) {
                moves.push((copy.id, plate.id, self.plate_origin(copy.plate) - self.plate_origin(plate.id)));
            }
        }
        if let Some(&(_, plate, _)) = moves.first() {
            // Joins the drag that brought them here.
            let tag = self.history.open_tag();
            self.edit("Move", tag, |d| {
                for (id, plate, offset) in moves {
                    if let Some(copy) = d.copy_mut(id) {
                        copy.plate = plate;
                        copy.transform.position += offset.extend(0.0);
                    }
                }
            });
            self.plate = plate;
        }
        self.seal();
    }

    /// Changes the transform of every selected copy. `rest` puts them back on the plate.
    pub fn transform_selection(
        &mut self,
        label: &str,
        tag: Option<u64>,
        rest: bool,
        change: impl Fn(&mut Transform),
    ) {
        let ids: Vec<Id> = self.selected().collect();
        if ids.is_empty() {
            return;
        }
        self.edit(label, tag, |d| {
            for id in ids {
                let Some(object) = d.copy(id).map(|(o, _)| o.clone()) else { continue };
                if let Some(copy) = d.copy_mut(id) {
                    change(&mut copy.transform);
                    if rest {
                        object.rest(&mut copy.transform);
                    }
                }
            }
        });
    }

    /// Turns a copy so that the face with this world normal lies on the plate.
    pub fn place_on_face(&mut self, copy: Id, normal: Vec3) {
        self.select([copy], false);
        let turn = Quat::from_rotation_arc(normal.normalize_or(Vec3::NEG_Z), Vec3::NEG_Z);
        self.transform_selection("Place on face", None, true, |t| {
            t.rotation = (turn * t.rotation).normalize()
        });
    }

    pub fn move_to_plate(&mut self, plate: Id) {
        let ids: Vec<Id> = self.selected().collect();
        self.edit("Move to plate", None, |d| {
            for id in &ids {
                if let Some(copy) = d.copy_mut(*id) {
                    copy.plate = plate;
                }
            }
        });
        self.plate = plate;
    }

    pub fn add_layer_event(&mut self, event: LayerEvent) {
        let plate = self.plate;
        self.edit("Add layer event", None, |d| {
            if let Some(plate) = d.plate_mut(plate) {
                plate.events.retain(|e| (e.z - event.z).abs() > 1e-3);
                plate.events.push(event);
            }
        });
    }

    pub fn remove_layer_event(&mut self, z: f32) {
        let plate = self.plate;
        self.edit("Remove layer event", None, |d| {
            if let Some(plate) = d.plate_mut(plate) {
                plate.events.retain(|e| (e.z - z).abs() > 1e-3);
            }
        });
    }

    pub fn apply_fix(&mut self, problem: &Problem) {
        match problem.fix {
            Some(Fix::Arrange) => self.arrange(),
            Some(Fix::DropToPlate) => {
                if let Some(object) = problem.object {
                    self.select_object(object, false);
                }
                self.transform_selection("Drop to plate", None, true, |_| {});
            }
            Some(Fix::TurnOn(key)) => {
                let target = problem.object.map_or(Target::Print, |id| Target::Objects(vec![id]));
                self.set_setting(&target, key, Some("1"), None);
            }
            None => {}
        }
    }

    pub fn show_problem(&mut self, problem: &Problem) {
        if let Some(object) = problem.object {
            self.show_toolpaths = false;
            self.select_object(object, false);
            self.requests.push(Request::Frame(self.selection_bounds()));
        }
        if let Some(key) = problem.setting {
            self.requests.push(Request::ShowSetting(key));
        }
    }

    // ---- Jobs ----

    pub fn slice(&mut self, plate: Id) {
        self.refresh();
        if !self.has_printable(plate) || self.is_sliced(plate) || self.is_slicing(plate) {
            return;
        }
        let fingerprint = self.fingerprints.1.get(&plate).copied().unwrap_or_default();
        let (engine, job) = (self.engine.clone(), self.job(plate));
        let label = format!("Slicing {}", self.document().plate_name(plate));
        self.jobs.start(JobKey::Slice(plate.0), label, move |ctx| {
            Done::Sliced(plate, fingerprint, engine.slice(&job, ctx))
        });
    }

    fn arrange(&mut self) {
        let plate = self.plate;
        if self.document().plate(plate).is_some_and(|p| p.locked) {
            return self.fail("This plate is locked.");
        }
        let (engine, job) = (self.engine.clone(), self.job(plate));
        self.jobs
            .start(JobKey::Arrange, "Arranging", move |ctx| Done::Arranged(plate, engine.arrange(&job, ctx)));
    }

    fn orient(&mut self) {
        let mut ids = self.selected_objects();
        if ids.is_empty() {
            ids = self.document().on_plate(self.plate).map(|(o, _)| o.id).collect();
            ids.dedup();
        }
        let objects: Vec<Arc<Object>> =
            ids.iter().filter_map(|id| self.document().object(*id).cloned()).collect();
        let engine = self.engine.clone();
        self.jobs.start(JobKey::Orient, "Orienting", move |ctx| {
            Done::Oriented(objects.iter().map(|o| Ok((o.id, engine.orient(o, ctx)?))).collect())
        });
    }

    /// Opens a project, or adds a model to the plate; `at` is a spot in the world, such as where a file was dropped.
    pub fn open(&mut self, path: &Path, at: Option<Vec2>) {
        let extension = path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
        if extension == self.engine.project_extension() {
            if self.is_modified() && !self.document().objects.is_empty() {
                self.requests.push(Request::Discard(Pending::Open(path.into())));
            } else {
                self.load(path);
            }
            return;
        }
        self.prefs.add_recent(path);
        let at = at.and_then(|world| {
            let bed = self.bed().truncate();
            let plate = self.document().plates.iter().find(|p| {
                let local = world - self.plate_origin(p.id);
                local.min_element() >= 0.0 && local.x <= bed.x && local.y <= bed.y
            })?;
            Some((plate.id, world - self.plate_origin(plate.id)))
        });
        let (engine, owned) = (self.engine.clone(), path.to_owned());
        self.jobs.start(JobKey::Independent, format!("Opening {}", file_name(path)), move |ctx| {
            Done::Imported(engine.import(&owned, ctx), at)
        });
    }

    pub fn load(&mut self, path: &Path) {
        let (engine, path) = (self.engine.clone(), path.to_owned());
        self.jobs.start(JobKey::Load, format!("Opening {}", file_name(&path)), move |ctx| {
            let result = engine.load_project(&path, ctx);
            Done::Loaded(path, result)
        });
    }

    pub fn save(&mut self, path: &Path) {
        let path = path.with_extension(self.engine.project_extension());
        let (engine, document) = (self.engine.clone(), self.document().clone());
        let revision = self.history.revision();
        self.jobs.start(JobKey::Independent, format!("Saving {}", file_name(&path)), move |ctx| {
            let result = engine.save_project(&document, &path, ctx);
            Done::Saved(path, revision, result)
        });
    }

    pub fn export_gcode(&mut self, path: &Path) {
        let Some(outcome) = self.results.get(&self.plate) else { return };
        let gcode: Arc<dyn Gcode> = outcome.sliced.gcode.clone();
        let path = path.to_owned();
        self.jobs.start(JobKey::Independent, format!("Exporting {}", file_name(&path)), move |ctx| {
            let result = std::fs::File::create(&path).map_err(GcodeError::from).and_then(|file| {
                let mut out = std::io::BufWriter::with_capacity(1 << 20, file);
                gcode.write(&mut out, ctx)?;
                Ok(std::io::Write::flush(&mut out)?)
            });
            let result = result.map_err(|error| {
                _ = std::fs::remove_file(&path);
                match error {
                    GcodeError::Cancelled(cancelled) => EngineError::Cancelled(cancelled),
                    GcodeError::Io(source) => EngineError::Write { path: path.clone(), source },
                }
            });
            Done::Exported(path, result)
        });
    }

    pub fn send(&mut self, printers: Arc<dyn PrinterApi>, name: String, job: PrintJob) {
        self.jobs.start(JobKey::Independent, format!("Sending to {name}"), move |ctx| {
            let start = job.start;
            let result = printers.send(job, ctx);
            Done::Sent(name, start, result)
        });
    }

    pub fn calibrate(&mut self, kind: Calibration) {
        let objects = match self.engine.calibration(kind, &self.job(self.plate)) {
            Ok(objects) => objects,
            Err(error) => return self.fail(error.to_string()),
        };
        let bed = self.bed().truncate();
        let plate = self.edit(&format!("Add {} calibration", kind.label().to_lowercase()), None, |d| {
            let id = d.add_plate();
            if let Some(plate) = d.plate_mut(id) {
                plate.name = kind.label().into();
            }
            for object in objects {
                let size = object.parts.iter().fold(Aabb::EMPTY, |b, (_, m)| b.union(m.bounds())).size();
                let spot = free_spot(d, id, bed, size);
                let added = d.add_object(&object.name, object.parts, id, spot.extend(0.0));
                if let Some(added) = d.object_mut(added) {
                    added.changes = object.changes;
                }
            }
            id
        });
        self.set_plate(plate);
        self.show_toolpaths = false;
        self.requests.push(Request::Frame(self.plate_bounds(plate)));
        self.note(NoteKind::Info, format!("Added a plate for “{}”", kind.label()), Some(NoteAction::Undo));
    }

    pub fn act(&mut self, action: NoteAction) {
        match action {
            NoteAction::Undo => {
                self.history.undo();
                self.refresh();
            }
            NoteAction::DiscardChanges(scope, slot) => {
                self.edit("Discard changes", None, |d| {
                    if let Some(changes) = d.changes_mut(scope, slot) {
                        changes.clear();
                    }
                });
            }
            NoteAction::Reveal(path) => reveal(&path),
        }
    }

    pub fn proceed(&mut self, pending: &Pending) {
        match pending {
            Pending::New => self.start_new(),
            Pending::Open(path) => self.load(path),
            Pending::Quit => {}
        }
    }

    fn start_new(&mut self) {
        let document = fresh(&self.prefs);
        self.plate = document.plates[0].id;
        self.history = History::new(document);
        self.saved = self.history.revision();
        self.results.clear();
        self.problems.clear();
        self.bounds.clear();
        self.fingerprints.0 = u64::MAX;
        self.selection = Selection::default();
        self.file = None;
        self.show_toolpaths = false;
        self.refresh();
        self.requests.push(Request::Frame(self.plate_bounds(self.plate)));
    }

    // ---- Commands ----

    /// Whether a command would do something now.
    pub fn can(&self, command: Command) -> bool {
        use Command::*;
        let selected = !self.selection.is_empty();
        let plate = self.plate;
        match command {
            Undo => self.history.undo_label().is_some(),
            Redo => self.history.redo_label().is_some(),
            Copy | Duplicate | Delete | Deselect | DropToPlate | MirrorX | MirrorY | MirrorZ
            | ResetTransform | Move | Rotate | Scale | TogglePrintable => selected,
            Split => self.selected_objects().len() == 1,
            Merge => self.selected_objects().len() > 1,
            MakeIndependent => {
                self.selection.copies.len() == 1
                    && self
                        .selected()
                        .next()
                        .and_then(|id| self.document().copy(id))
                        .is_some_and(|(o, _)| o.copies.len() > 1)
            }
            Paste => !self.clipboard.is_empty(),
            SelectAll | Arrange | Orient | PlaceOnFace | Measure => {
                self.document().on_plate(plate).next().is_some()
            }
            NextPlate | PreviousPlate | DeletePlate => self.document().plates.len() > 1,
            Slice => self.has_printable(plate) && !self.is_blocked(plate) && !self.is_sliced(plate),
            StopSlicing => self.is_slicing(plate),
            Print | ExportGcode => self.is_sliced(plate),
            GcodeText => self.results.contains_key(&plate),
            ToggleToolpaths => self.show_toolpaths || self.results.contains_key(&plate) || self.can(Slice),
            _ => true,
        }
    }

    pub fn run(&mut self, command: Command) {
        if !self.can(command) {
            return;
        }
        use Command as C;
        match command {
            C::New if self.is_modified() && !self.document().objects.is_empty() => {
                self.requests.push(Request::Discard(Pending::New));
            }
            C::New => self.start_new(),
            C::Open => self.requests.push(Request::PickOpen),
            C::Import => self.requests.push(Request::PickImport),
            C::Save => match self.file.clone() {
                Some(path) => self.save(&path),
                None => self.requests.push(Request::PickProject),
            },
            C::SaveAs => self.requests.push(Request::PickProject),
            C::Preferences => self.requests.push(Request::Sheet(Sheet::Preferences)),
            C::Undo => self.undo(),
            C::Redo => self.redo(),
            C::Copy => {
                let document = self.document().clone();
                let chosen = |o: &Object| {
                    let of = o.copies.iter().filter(|c| self.selection.copies.contains(&c.id));
                    of.map(|c| c.transform).collect::<Vec<_>>()
                };
                self.clipboard = document
                    .objects
                    .iter()
                    .map(|o| (o.clone(), chosen(o)))
                    .filter(|(_, copies)| !copies.is_empty())
                    .collect();
                self.pasted = 0;
            }
            C::Paste => self.paste(),
            C::Duplicate => self.duplicate(),
            C::Delete => self.delete(),
            C::SelectAll => {
                let all: Vec<Id> = self.document().on_plate(self.plate).map(|(_, c)| c.id).collect();
                self.select(all, false);
            }
            C::Deselect => self.selection = Selection::default(),
            C::Palette => self.requests.push(Request::Palette),
            C::FindSetting => {
                self.prefs.right_open = true;
                self.requests.push(Request::FindSetting);
            }
            C::ToggleToolpaths => {
                self.show_toolpaths = !self.show_toolpaths;
                if self.show_toolpaths && !self.results.contains_key(&self.plate) {
                    self.slice(self.plate);
                }
            }
            C::Frame => {
                let bounds = self.selection_bounds();
                let bounds = if bounds.is_empty() { self.plate_bounds(self.plate) } else { bounds };
                self.requests.push(Request::Frame(bounds));
            }
            C::ViewDefault => self.requests.push(Request::View(View::Default)),
            C::ViewTop => self.requests.push(Request::View(View::Top)),
            C::ViewBottom => self.requests.push(Request::View(View::Bottom)),
            C::ViewFront => self.requests.push(Request::View(View::Front)),
            C::ViewBack => self.requests.push(Request::View(View::Back)),
            C::ViewLeft => self.requests.push(Request::View(View::Left)),
            C::ViewRight => self.requests.push(Request::View(View::Right)),
            C::Orthographic => self.requests.push(Request::ToggleOrthographic),
            C::Overhangs => self.requests.push(Request::ToggleOverhangs),
            C::Section => self.requests.push(Request::ToggleSection),
            C::GcodeText => self.requests.push(Request::ToggleGcode),
            C::LeftPanel => self.requests.push(Request::ToggleLeftPanel),
            C::RightPanel => self.prefs.right_open = !self.prefs.right_open,
            C::Move => self.pick_tool(Tool::Move),
            C::Rotate => self.pick_tool(Tool::Rotate),
            C::Scale => self.pick_tool(Tool::Scale),
            C::PlaceOnFace => self.pick_tool(Tool::PlaceOnFace),
            C::Measure => self.pick_tool(Tool::Measure),
            C::Arrange => self.arrange(),
            C::Orient => self.orient(),
            C::DropToPlate => self.transform_selection("Drop to plate", None, true, |_| {}),
            C::MirrorX => self.mirror(Vec3::new(-1.0, 1.0, 1.0)),
            C::MirrorY => self.mirror(Vec3::new(1.0, -1.0, 1.0)),
            C::MirrorZ => self.mirror(Vec3::new(1.0, 1.0, -1.0)),
            C::ResetTransform => self.transform_selection("Reset rotation and scale", None, true, |t| {
                t.rotation = Quat::IDENTITY;
                t.scale = Vec3::ONE;
            }),
            C::Split => self.split(),
            C::Merge => self.merge(),
            C::MakeIndependent => self.make_independent(),
            C::TogglePrintable => {
                let document = self.document().clone();
                let ids: Vec<Id> = self.selected().collect();
                let on = !ids.iter().filter_map(|id| document.copy(*id)).all(|(_, c)| c.printable);
                self.edit(if on { "Print object" } else { "Skip object" }, None, |d| {
                    ids.iter().for_each(|id| {
                        if let Some(copy) = d.copy_mut(*id) {
                            copy.printable = on;
                        }
                    });
                });
            }
            C::AddCube => self.add_shape(Shape::Cube),
            C::AddCylinder => self.add_shape(Shape::Cylinder),
            C::AddSphere => self.add_shape(Shape::Sphere),
            C::AddCone => self.add_shape(Shape::Cone),
            C::AddTorus => self.add_shape(Shape::Torus),
            C::AddDisc => self.add_shape(Shape::Disc),
            C::NextPlate => self.step_plate(1),
            C::PreviousPlate => self.step_plate(-1),
            C::NewPlate => {
                let id = self.edit("Add plate", None, Document::add_plate);
                self.set_plate(id);
                self.requests.push(Request::Frame(self.plate_bounds(id)));
            }
            C::DuplicatePlate => self.duplicate_plate(),
            C::DeletePlate => {
                let (plate, name) = (self.plate, self.document().plate_name(self.plate));
                if self.document().plate(plate).is_some_and(|p| p.locked) {
                    return self.fail("This plate is locked.");
                }
                self.edit("Delete plate", None, |d| d.remove_plate(plate));
                self.requests.push(Request::Frame(self.plate_bounds(self.plate)));
                self.note(NoteKind::Info, format!("Deleted {name}"), Some(NoteAction::Undo));
            }
            C::LockPlate => {
                let plate = self.plate;
                self.edit("Lock plate", None, |d| {
                    if let Some(plate) = d.plate_mut(plate) {
                        plate.locked = !plate.locked;
                    }
                });
            }
            C::Slice => {
                self.slice(self.plate);
                self.show_toolpaths = true;
            }
            C::SliceAll => {
                let plates: Vec<Id> = self.document().plates.iter().map(|p| p.id).collect();
                plates.into_iter().for_each(|p| self.slice(p));
                self.show_toolpaths = true;
            }
            C::AutoSlice => self.prefs.auto_slice = !self.prefs.auto_slice,
            C::StopSlicing => self.jobs.cancel(JobKey::Slice(self.plate.0)),
            C::Print => self.requests.push(Request::Sheet(Sheet::Print)),
            C::ExportGcode => self.requests.push(Request::PickGcode),
            C::Printers => self.requests.push(Request::Sheet(Sheet::Printers)),
            C::Calibrate => self.requests.push(Request::Sheet(Sheet::Calibration)),
            C::Presets => self.requests.push(Request::Sheet(Sheet::Presets)),
            C::Shortcuts => self.requests.push(Request::Sheet(Sheet::Shortcuts)),
        }
    }

    /// Choosing the active tool again puts it away.
    fn pick_tool(&mut self, tool: Tool) {
        self.tool = if self.tool == tool { Tool::Select } else { tool };
        self.show_toolpaths = false;
    }

    fn mirror(&mut self, factors: Vec3) {
        self.transform_selection("Mirror", None, true, |t| {
            // Mirroring in world space: conjugate the rotation and flip the scale.
            let flip = Mat3::from_diagonal(factors);
            let turned = flip * Mat3::from_quat(t.rotation) * flip;
            t.rotation = Quat::from_mat3(&turned).normalize();
            t.scale *= factors;
        });
    }

    fn step_plate(&mut self, by: isize) {
        let plates = &self.document().plates;
        let index = self.document().plate_index(self.plate) as isize + by;
        let id = plates[index.rem_euclid(plates.len() as isize) as usize].id;
        self.set_plate(id);
        self.requests.push(Request::Frame(self.plate_bounds(id)));
    }

    fn delete(&mut self) {
        if let Some(part) = self.selection.part {
            self.edit("Delete part", None, |d| d.remove_part(part));
            self.note(NoteKind::Info, "Deleted part", Some(NoteAction::Undo));
            return;
        }
        let document = self.document().clone();
        let locked = |id: Id| document.plate(id).is_some_and(|p| p.locked);
        let doomed: BTreeSet<Id> =
            self.selected().filter(|id| document.copy(*id).is_some_and(|(_, c)| !locked(c.plate))).collect();
        if doomed.is_empty() {
            return self.fail("This plate is locked.");
        }
        let label = match doomed.first().and_then(|id| document.copy(*id)) {
            Some((object, _)) if doomed.len() == 1 => format!("Deleted {}", object.name),
            _ => format!("Deleted {}", counted(doomed.len(), "object")),
        };
        self.edit("Delete", None, |d| d.remove_copies(|c| doomed.contains(&c.id)));
        self.note(NoteKind::Info, label, Some(NoteAction::Undo));
    }

    /// Adds a linked copy of everything selected, beside the originals.
    fn duplicate(&mut self) {
        let (bed, document) = (self.bed().truncate(), self.document().clone());
        let chosen: Vec<Id> = self.selected().collect();
        let sizes: HashMap<Id, Vec3> =
            chosen.iter().filter_map(|id| self.bounds.get(id).map(|(_, _, b)| (*id, b.size()))).collect();
        let ids = self.edit("Duplicate", None, |d| {
            let mut ids = Vec::new();
            for (object, copy) in chosen.iter().filter_map(|id| document.copy(*id)) {
                let size = sizes.get(&copy.id).copied().unwrap_or(Vec3::ONE);
                let spot = free_spot(d, copy.plate, bed, size);
                let id = d.new_id();
                let mut transform = copy.transform;
                transform.position = spot.extend(transform.position.z);
                if let Some(object) = d.object_mut(object.id) {
                    object.copies.push(Copy { id, transform, ..copy.clone() });
                    ids.push(id);
                }
            }
            ids
        });
        self.select(ids, false);
    }

    fn paste(&mut self) {
        self.pasted += 1;
        let shift = Vec3::new(8.0, -8.0, 0.0) * self.pasted as f32;
        let (clipboard, plate) = (self.clipboard.clone(), self.plate);
        let ids = self.edit("Paste", None, |d| {
            let mut ids = Vec::new();
            for (object, transforms) in &clipboard {
                let mut object = (**object).clone();
                object.id = d.new_id();
                object.name = d.free_name(&object.name);
                object.parts.iter_mut().for_each(|p| p.id = d.new_id());
                object.copies = transforms
                    .iter()
                    .map(|t| Copy {
                        id: d.new_id(),
                        plate,
                        transform: Transform { position: t.position + shift, ..*t },
                        printable: true,
                    })
                    .collect();
                ids.extend(object.copies.iter().map(|c| c.id));
                d.objects.push(Arc::new(object));
            }
            d.repair();
            ids
        });
        self.select(ids, false);
    }

    fn split(&mut self) {
        let Some(object) =
            self.selected_objects().first().and_then(|id| self.document().object(*id).cloned())
        else {
            return;
        };
        let bodies: Vec<(String, Arc<Mesh>, Mat4)> = object
            .parts
            .iter()
            .filter(|p| p.role == PartRole::Solid)
            .flat_map(|p| p.mesh.bodies().into_iter().map(|m| (p.name.clone(), m, p.matrix)))
            .collect();
        if bodies.len() < 2 {
            return self.note(NoteKind::Info, format!("“{}” is a single body", object.name), None);
        }
        let ids = self.edit("Split", None, |d| {
            let mut ids = Vec::new();
            for (i, (name, mesh, matrix)) in bodies.into_iter().enumerate() {
                let mut piece = (*object).clone();
                piece.id = d.new_id();
                piece.name = format!("{name} {}", i + 1);
                // The origin moves under the body, so that it turns about its own middle.
                let bounds = mesh.bounds_in(&matrix);
                let shift = Vec3::new(bounds.center().x, bounds.center().y, bounds.min.z);
                piece.parts = vec![Part {
                    id: d.new_id(),
                    name,
                    role: PartRole::Solid,
                    mesh,
                    matrix: Mat4::from_translation(-shift) * matrix,
                    filament: None,
                    changes: Values::default(),
                }];
                for copy in &mut piece.copies {
                    copy.id = d.new_id();
                    copy.transform.position = copy.transform.matrix().transform_point3(shift);
                    ids.push(copy.id);
                }
                d.objects.push(Arc::new(piece));
            }
            d.objects.retain(|o| o.id != object.id);
            ids
        });
        self.select(ids, false);
    }

    /// Joins the selected objects, as they stand, into one with several parts.
    fn merge(&mut self) {
        let document = self.document().clone();
        let chosen: Vec<_> = self.selected().filter_map(|id| document.copy(id)).collect();
        let Some(&(first, first_copy)) = chosen.first() else { return };
        let home = first_copy.transform.matrix().inverse();
        let ids = self.edit("Combine", None, |d| {
            let mut parts = Vec::new();
            for (object, copy) in &chosen {
                for part in &object.parts {
                    let mut part = part.clone();
                    part.id = d.new_id();
                    part.matrix = home * copy.transform.matrix() * part.matrix;
                    part.filament = part.filament.or(Some(object.filament));
                    parts.push(part);
                }
            }
            let id = d.new_id();
            let copy = Copy { id: d.new_id(), ..first_copy.clone() };
            let ids = vec![copy.id];
            let gone: BTreeSet<Id> = chosen.iter().map(|(_, c)| c.id).collect();
            d.remove_copies(|c| gone.contains(&c.id));
            let object = Object { id, parts, copies: vec![copy], ..(**first).clone() };
            d.objects.push(Arc::new(object));
            ids
        });
        self.select(ids, false);
    }

    fn make_independent(&mut self) {
        let Some(id) = self.selected().next() else { return };
        self.edit("Make independent", None, |d| {
            let Some((object, copy)) = d.copy(id).map(|(o, c)| (o.clone(), c.clone())) else { return };
            d.remove_copies(|c| c.id == id);
            let mut own = (*object).clone();
            own.id = d.new_id();
            own.name = d.free_name(&object.name);
            own.parts.iter_mut().for_each(|p| p.id = d.new_id());
            own.copies = vec![copy];
            d.objects.push(Arc::new(own));
        });
    }

    fn duplicate_plate(&mut self) {
        let from = self.plate;
        let id = self.edit("Duplicate plate", None, |d| {
            let id = d.add_plate();
            let source = d.plate(from).cloned();
            if let (Some(plate), Some(source)) = (d.plate_mut(id), source) {
                plate.name =
                    if source.name.is_empty() { String::new() } else { format!("{} copy", source.name) };
                plate.events = source.events;
            }
            let copies: Vec<(Id, Copy)> = d.on_plate(from).map(|(o, c)| (o.id, c.clone())).collect();
            for (object, copy) in copies {
                let copy = Copy { id: d.new_id(), plate: id, ..copy };
                if let Some(object) = d.object_mut(object) {
                    object.copies.push(copy);
                }
            }
            id
        });
        self.set_plate(id);
        self.requests.push(Request::Frame(self.plate_bounds(id)));
    }
}

fn fresh(prefs: &Prefs) -> Document {
    let printer = &prefs.printers[0];
    Document::new(&printer.model, &printer.nozzle, &prefs.quality, &prefs.filament)
}

fn same_shape(a: &Arc<Object>, b: &Arc<Object>) -> bool {
    Arc::ptr_eq(a, b)
        || a.parts.len() == b.parts.len()
            && a.parts
                .iter()
                .zip(&b.parts)
                .all(|(a, b)| Arc::ptr_eq(&a.mesh, &b.mesh) && a.matrix == b.matrix && a.role == b.role)
}

fn dragged(from: Transform, center: Vec3, drag: GizmoDrag) -> Transform {
    let mut t = from;
    match drag {
        GizmoDrag::Translate(by) => t.position += by,
        GizmoDrag::Rotate(axis, angle) => {
            let turn = Quat::from_axis_angle(axis, angle);
            t.position = center + turn * (from.position - center);
            t.rotation = (turn * from.rotation).normalize();
        }
        GizmoDrag::Scale(factors) => {
            t.position = center + factors * (from.position - center);
            // Scaling a turned object along world axes would shear it, so each of its own axes takes the factors of the
            // world axes it points along.
            let axes = Mat3::from_quat(from.rotation);
            let own = |axis: Vec3| (axis * axis).dot(factors);
            t.scale = from.scale * Vec3::new(own(axes.x_axis), own(axes.y_axis), own(axes.z_axis));
        }
    }
    t
}

/// The free place for something of this size closest to the middle of the plate. The middle if there is none.
fn free_spot(document: &Document, plate: Id, bed: Vec2, size: Vec3) -> Vec2 {
    const GAP: f32 = 4.0;
    const STEP: f32 = 5.0;
    let taken: Vec<(Vec2, Vec2)> = document
        .on_plate(plate)
        .map(|(o, c)| o.bounds(&c.transform.matrix()))
        .filter(|b| !b.is_empty())
        .map(|b| (b.min.truncate() - GAP, b.max.truncate() + GAP))
        .collect();
    let half = size.truncate() / 2.0;
    let middle = bed / 2.0;
    let free = |at: Vec2| {
        let (min, max) = (at - half, at + half);
        min.min_element() >= 0.0
            && max.x <= bed.x
            && max.y <= bed.y
            && taken.iter().all(|(a, b)| max.x <= a.x || min.x >= b.x || max.y <= a.y || min.y >= b.y)
    };
    let steps = (bed.max_element() / 2.0 / STEP) as i32;
    let mut best: Option<(f32, Vec2)> = None;
    for y in -steps..=steps {
        for x in -steps..=steps {
            let at = middle + Vec2::new(x as f32, y as f32) * STEP;
            let distance = at.distance_squared(middle);
            if best.is_none_or(|(d, _)| distance < d) && free(at) {
                best = Some((distance, at));
            }
        }
    }
    best.map_or(middle, |(_, at)| at)
}

pub fn counted(count: usize, noun: &str) -> String {
    if count == 1 { format!("1 {noun}") } else { format!("{count} {noun}s") }
}

fn lower_first(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        // "X-Y hole compensation" and "G-code" keep their capital.
        Some(c) if chars.clone().next().is_some_and(char::is_lowercase) => {
            c.to_lowercase().chain(chars).collect()
        }
        _ => text.to_owned(),
    }
}

fn file_name(path: &Path) -> String {
    path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned()
}

/// Shows a file in the system's file manager.
fn reveal(path: &Path) {
    #[cfg(target_os = "macos")]
    let command = std::process::Command::new("open").arg("-R").arg(path).spawn();
    #[cfg(windows)]
    let command = std::process::Command::new("explorer").arg(format!("/select,{}", path.display())).spawn();
    #[cfg(not(any(target_os = "macos", windows)))]
    let command = std::process::Command::new("xdg-open").arg(path.parent().unwrap_or(path)).spawn();
    if let Err(error) = command {
        tracing::warn!(%error, "could not open the file manager");
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::engine::mock::MockEngine;

    pub(crate) fn workspace() -> Workspace {
        Workspace::new(Arc::new(MockEngine), Prefs::default(), || {}).unwrap()
    }

    pub(crate) fn settle(w: &mut Workspace) {
        for _ in 0..2000 {
            w.tick();
            if w.is_idle() {
                return;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        panic!("jobs never ended");
    }

    #[test]
    fn everything_the_user_does_can_be_undone() {
        let mut w = workspace();
        w.run(Command::AddCube);
        w.run(Command::Duplicate);
        assert_eq!(w.document().objects[0].copies.len(), 2);
        w.run(Command::Delete);
        assert_eq!(w.document().objects[0].copies.len(), 1);
        assert!(w.selection.is_empty(), "nothing deleted stays selected");
        w.run(Command::Undo);
        w.run(Command::Undo);
        w.run(Command::Undo);
        assert!(w.document().objects.is_empty());
        w.run(Command::Redo);
        assert_eq!(w.document().objects.len(), 1);
    }

    #[test]
    fn slicing_goes_stale_and_undo_makes_it_current_again() {
        let mut w = workspace();
        w.run(Command::AddCube);
        settle(&mut w);
        w.run(Command::Slice);
        settle(&mut w);
        let plate = w.plate();
        assert!(w.is_sliced(plate) && !w.can(Command::Slice) && w.can(Command::Print));
        w.set_setting(&Target::Print, "wall_loops", Some("5"), None);
        assert!(w.is_stale(plate) && w.can(Command::Slice) && !w.can(Command::Print));
        assert!(w.result(plate).is_some(), "the old toolpaths stay for comparison");
        w.run(Command::Undo);
        assert!(w.is_sliced(plate));
    }

    #[test]
    fn problems_block_slicing_until_fixed() {
        let mut w = workspace();
        w.run(Command::AddCube);
        w.transform_selection("Move", None, false, |t| t.position.x = -5.0);
        settle(&mut w);
        assert!(w.is_blocked(w.plate()) && !w.can(Command::Slice));
        let problem = w.problems(w.plate()).next().unwrap().clone();
        w.apply_fix(&problem);
        settle(&mut w);
        assert!(!w.is_blocked(w.plate()));
    }

    #[test]
    fn dropping_on_another_plate_moves_there() {
        let mut w = workspace();
        w.run(Command::AddCube);
        let first = w.plate();
        w.run(Command::NewPlate);
        let second = w.plate();
        w.run(Command::PreviousPlate);
        assert_eq!(w.plate(), first);
        w.run(Command::SelectAll);
        let before = w.selection_bounds().center();
        let from = w.transforms();
        let shift = Vec3::new(w.bed().x * 1.2, 0.0, 0.0);
        w.drag(&from, before, GizmoDrag::Translate(shift), 1);
        w.drop_selection();
        assert_eq!(w.plate(), second);
        assert!(w.selection_bounds().center().distance(before + shift) < 1e-2, "it must not jump");
        w.run(Command::Undo);
        assert_eq!(w.document().on_plate(first).count(), 1, "one undo takes the whole move back");
    }

    #[test]
    fn rotating_keeps_objects_on_the_plate_and_mirrors_flip() {
        let mut w = workspace();
        w.run(Command::AddCone);
        let from = w.transforms();
        let center = w.selection_bounds().center();
        w.drag(&from, center, GizmoDrag::Rotate(Vec3::X, 1.0), 1);
        assert!(w.selection_bounds().min.z.abs() < 1e-3);
        let before = w.selection_bounds().size();
        w.run(Command::MirrorY);
        assert!(w.selection_bounds().size().distance(before) < 1e-3);
        assert!(w.transforms()[0].1.matrix().determinant() < 0.0);
    }

    #[test]
    fn scaling_a_turned_object_follows_the_world_axis() {
        let mut w = workspace();
        w.run(Command::AddCube);
        w.transform_selection("Rotate", None, true, |t| t.set_angles(Vec3::new(0.0, 0.0, 90.0)));
        let from = w.transforms();
        w.drag(&from, w.selection_bounds().center(), GizmoDrag::Scale(Vec3::new(2.0, 1.0, 1.0)), 1);
        let size = w.selection_bounds().size();
        assert!(size.distance(Vec3::new(40.0, 20.0, 20.0)) < 1e-2, "{size}");
    }

    #[test]
    fn merging_and_splitting_leave_everything_in_place() {
        let mut w = workspace();
        w.run(Command::AddCube);
        w.run(Command::AddSphere);
        w.run(Command::SelectAll);
        let before = w.selection_bounds();
        w.run(Command::Merge);
        assert_eq!((w.document().objects.len(), w.document().objects[0].parts.len()), (1, 2));
        let merged = w.selection_bounds();
        assert!(merged.min.distance(before.min) < 1e-3 && merged.max.distance(before.max) < 1e-3);
        w.run(Command::Split);
        assert_eq!(w.document().objects.len(), 2);
        assert!(w.selection_bounds().min.distance(before.min) < 1e-3);
    }

    #[test]
    fn switching_presets_keeps_changes_and_offers_to_drop_them() {
        let mut w = workspace();
        w.set_setting(&Target::Print, "wall_loops", Some("7"), None);
        w.choose_quality("0.12mm Fine");
        assert_eq!(w.number(Scope::Print, 0, "wall_loops"), 7.0);
        let action = w.notes.pop().unwrap().action.unwrap();
        w.act(action);
        assert!(w.document().changes.is_empty());
        w.set_setting(&Target::Print, "wall_loops", Some("7"), None);
        w.save_preset(Scope::Print, 0, "Strong");
        assert!(w.document().changes.is_empty() && w.document().quality == "Strong");
        assert_eq!(w.number(Scope::Print, 0, "wall_loops"), 7.0);
        w.save_preset(Scope::Print, 0, "0.12mm Fine");
        assert_eq!(w.notes.pop().unwrap().kind, NoteKind::Error, "built-in presets are read-only");
    }

    #[test]
    fn removing_a_filament_renumbers_the_rest() {
        let mut w = workspace();
        w.add_filament();
        w.add_filament();
        w.run(Command::AddCube);
        w.set_filament(2);
        w.remove_filament(1);
        assert_eq!(w.document().objects[0].filament, 1);
        w.remove_filament(1);
        assert_eq!(w.document().objects[0].filament, 0);
        w.remove_filament(0);
        assert_eq!(w.document().filaments.len(), 1, "the last one stays");
    }

    #[test]
    fn calibration_adds_a_plate_and_keeps_the_project() {
        let mut w = workspace();
        w.run(Command::AddCube);
        w.calibrate(Calibration::FlowRate);
        assert_eq!(w.document().plates.len(), 2);
        assert_eq!(w.document().on_plate(w.plate()).count(), 9);
        settle(&mut w);
        assert!(!w.is_blocked(w.plate()), "{:?}", w.problems(w.plate()).collect::<Vec<_>>());
    }

    #[test]
    fn auto_slice_waits_for_calm_and_follows_changes() {
        let mut w = workspace();
        w.run(Command::AutoSlice);
        w.run(Command::AddCube);
        settle(&mut w);
        assert!(w.tick().is_some_and(|wait| wait <= AUTO_SLICE_DELAY));
        std::thread::sleep(AUTO_SLICE_DELAY);
        w.tick();
        settle(&mut w);
        assert!(w.is_sliced(w.plate()));
    }

    #[test]
    fn pasted_objects_are_independent() {
        let mut w = workspace();
        w.run(Command::AddCube);
        w.run(Command::Copy);
        w.run(Command::Paste);
        assert_eq!(w.document().objects.len(), 2);
        assert!(Arc::ptr_eq(&w.document().objects[0].parts[0].mesh, &w.document().objects[1].parts[0].mesh));
        w.run(Command::DuplicatePlate);
        assert_eq!(w.document().on_plate(w.plate()).count(), 2);
    }
}
