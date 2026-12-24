//! The open project and everything that happens to it. Views read this and call [`Workspace::run`] or a method; they never
//! change the document themselves.

mod objects;
mod presets;

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use glam::{DAffine3, DMat3, DQuat, DVec2, DVec3, Vec2, Vec3};
use rslicer_config::validate::{Reason, validate};
use rslicer_config::{DynamicConfig, OptionId};
use rslicer_model::{
    BuildVolume, Document, History, Instance, InstanceId, Object, ObjectId, PartId, PlateGrid, PlateId, edit,
};
use rslicer_presets::{Catalog, Choice};
use rslicer_render::{Aabb, GizmoDrag, View};

use super::catalogue::{self, Catalogue, Scope, Variant};
use super::command::{Command, Shortcuts};
use super::prefs::Prefs;
use super::project::Project;
use super::settings_list::{self, Editor, Target};
use crate::engine::{
    self, Calibration, EngineApi, EngineError, Fix, Gcode, GcodeError, Problem, Severity, Shape,
    SliceRequest, Sliced,
};
use crate::jobs::{JobKey, Jobs};
use crate::printers::{PrintJob, PrinterApi, SendError};

pub use objects::{Grab, HELPERS, angles, kind_label};
pub use presets::{Offer, Offers, PresetError};

/// Plates stand in rows of this many, so adding one never moves the others.
const COLUMNS: usize = 3;
const AUTO_SLICE_DELAY: Duration = Duration::from_millis(600);

#[derive(Clone, Default, PartialEq, Debug)]
pub struct Selection {
    pub copies: BTreeSet<InstanceId>,
    /// A part of the one selected object.
    pub part: Option<PartId>,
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
    Imported(Result<Vec<Object>, EngineError>, Option<(PlateId, DVec2)>),
    Loaded(PathBuf, Result<Project, EngineError>),
    Saved(PathBuf, u64, Result<(), EngineError>),
    Exported(PathBuf, Result<(), EngineError>),
    Checked(PlateId, u64, Vec<Problem>),
    Sliced(PlateId, u64, Result<Sliced, EngineError>),
    Arranged(PlateId, Result<Vec<(InstanceId, DAffine3)>, EngineError>),
    Oriented(Result<Vec<(InstanceId, DQuat)>, EngineError>),
    Sent(String, bool, Result<(), SendError>),
}

/// What follows from the presets, kept until they change.
struct Derived {
    /// Of the document's setup.
    version: u64,
    config: Arc<DynamicConfig>,
    volume: Arc<BuildVolume>,
    invalid: HashMap<OptionId, String>,
}

pub struct Workspace {
    pub engine: Arc<dyn EngineApi>,
    pub catalog: Catalog,
    pub catalogue: &'static Catalogue,
    pub prefs: Prefs,
    pub shortcuts: Shortcuts,
    pub selection: Selection,
    pub tool: Tool,
    pub show_toolpaths: bool,
    pub file: Option<PathBuf>,
    pub notes: Vec<Note>,
    pub requests: Vec<Request>,
    /// Which nozzle's values the settings panel shows where they differ.
    pub variant: Variant,
    history: History<Project>,
    derived: Derived,
    offers: presets::Cached,
    plate: PlateId,
    jobs: Jobs<Done>,
    results: HashMap<PlateId, Outcome>,
    problems: HashMap<PlateId, (u64, Vec<Problem>)>,
    /// Bounds of every copy on its plate, with what they were computed from.
    bounds: HashMap<InstanceId, (Arc<Object>, DAffine3, Aabb)>,
    fingerprints: (u64, HashMap<PlateId, u64>),
    changed_at: Instant,
    clipboard: Vec<(Arc<Object>, Vec<DAffine3>)>,
    pasted: u32,
}

impl Workspace {
    /// `wake` asks for a redraw and may be called from any thread.
    pub fn new(
        engine: Arc<dyn EngineApi>,
        mut catalog: Catalog,
        prefs: Prefs,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Result<Self, EngineError> {
        catalog.enabled = Some(prefs.enabled());
        let project = presets::fresh(&catalog, &prefs)?;
        let mut workspace = Self {
            engine,
            catalog,
            catalogue: catalogue::catalogue(),
            shortcuts: Shortcuts::new(prefs.shortcuts.clone()),
            prefs,
            selection: Selection::default(),
            tool: Tool::default(),
            show_toolpaths: false,
            file: None,
            notes: Vec::new(),
            requests: Vec::new(),
            variant: Variant::default(),
            derived: Derived::of(&project),
            offers: presets::Cached::default(),
            plate: project.document.plates[0].id,
            history: History::new(project),
            jobs: Jobs::new(wake),
            results: HashMap::new(),
            problems: HashMap::new(),
            bounds: HashMap::new(),
            fingerprints: (u64::MAX, HashMap::new()),
            changed_at: Instant::now(),
            clipboard: Vec::new(),
            pasted: 0,
        };
        workspace.refresh();
        Ok(workspace)
    }

    // ---- Reading ----

    pub fn project(&self) -> &Arc<Project> {
        self.history.present()
    }

    pub fn document(&self) -> &Document {
        &self.history.present().document
    }

    /// The presets in use, with their edits.
    pub fn presets(&self) -> &rslicer_presets::Selection {
        &self.history.present().presets
    }

    pub fn undo_label(&self) -> Option<&str> {
        self.history.undo_labels().next()
    }

    pub fn redo_label(&self) -> Option<&str> {
        self.history.redo_labels().next()
    }

    pub fn is_modified(&self) -> bool {
        self.history.is_modified()
    }

    pub fn name(&self) -> String {
        match &self.file {
            Some(path) => path.file_stem().unwrap_or_default().to_string_lossy().into_owned(),
            None => "Untitled".into(),
        }
    }

    pub fn plate(&self) -> PlateId {
        self.plate
    }

    pub fn set_plate(&mut self, id: PlateId) {
        if self.plate != id && self.document().plate(id).is_some() {
            self.plate = id;
            self.selection = Selection::default();
        }
    }

    pub fn volume(&self) -> &BuildVolume {
        &self.derived.volume
    }

    /// Every setting, from all presets together.
    pub fn config(&self) -> &Arc<DynamicConfig> {
        &self.derived.config
    }

    /// Why the value of a setting cannot be used, if so.
    pub fn invalid(&self, id: OptionId) -> Option<&str> {
        self.derived.invalid.get(&id).map(String::as_str)
    }

    /// The printable space, in the coordinates of a plate. Their origin is not always a corner.
    pub fn bed(&self) -> Aabb {
        let bounds = self.volume().bounds();
        Aabb::new(bounds.min.as_vec3(), bounds.max.as_vec3())
    }

    fn grid(&self) -> PlateGrid {
        PlateGrid { bed: self.volume().size(), columns: COLUMNS }
    }

    /// Where the origin of a plate is in the viewport's world.
    pub fn plate_origin(&self, plate: PlateId) -> Vec3 {
        let index = self.document().plates.index_of(plate).unwrap_or(0);
        self.grid().origin(index).as_vec3()
    }

    /// The plate under a point of the world, and the point on it.
    pub fn plate_under(&self, at: Vec2) -> Option<(PlateId, DVec2)> {
        let outline = self.volume().outline.bounds();
        self.document().plates.iter().find_map(|plate| {
            let on_it = at.as_dvec2() - self.plate_origin(plate.id).truncate().as_dvec2();
            outline.contains(on_it).then_some((plate.id, on_it))
        })
    }

    /// From an object to the viewport's world.
    pub fn placement(&self, copy: &Instance) -> DAffine3 {
        // Parked copies are placed relative to the first plate.
        let origin = copy.plate.map_or(Vec3::ZERO, |plate| self.plate_origin(plate));
        DAffine3::from_translation(origin.as_dvec3()) * copy.transform
    }

    /// Bounds of a copy in the viewport's world.
    pub fn world_bounds(&self, copy: &Instance) -> Aabb {
        let offset = copy.plate.map_or(Vec3::ZERO, |plate| self.plate_origin(plate));
        match self.bounds.get(&copy.id) {
            Some((_, _, b)) if !b.is_empty() => Aabb::new(b.min + offset, b.max + offset),
            _ => Aabb::EMPTY,
        }
    }

    pub fn selection_bounds(&self) -> Aabb {
        let document = self.document();
        if let Some((_, part, copy)) = self.selected_part() {
            return boxed(part.mesh.extent(&(self.placement(copy) * part.transform)));
        }
        self.selected().fold(Aabb::EMPTY, |b, id| match document.instance(id) {
            Some((_, copy)) => b.union(self.world_bounds(copy)),
            None => b,
        })
    }

    /// The selected part, with its object and the copy that shows where it is.
    pub fn selected_part(&self) -> Option<(&Arc<Object>, &Arc<rslicer_model::Part>, &Arc<Instance>)> {
        let (object, part) = self.document().part(self.selection.part?)?;
        let here = object.instances.iter().find(|c| c.plate == Some(self.plate));
        Some((object, part, here.or(object.instances.first())?))
    }

    pub fn plate_bounds(&self, plate: PlateId) -> Aabb {
        let (origin, bed) = (self.plate_origin(plate), self.bed());
        Aabb::new(origin + bed.min, origin + bed.max.with_z(bed.min.z))
    }

    /// The plate and everything on it.
    pub fn filled_bounds(&self, plate: PlateId) -> Aabb {
        let things = self.document().on_plate(plate).map(|(_, copy)| self.world_bounds(copy));
        things.fold(self.plate_bounds(plate), Aabb::union)
    }

    pub fn selected(&self) -> impl Iterator<Item = InstanceId> + '_ {
        self.selection.copies.iter().copied()
    }

    /// Objects with a selected copy, in document order.
    pub fn selected_objects(&self) -> Vec<ObjectId> {
        let chosen = |o: &&Arc<Object>| o.instances.iter().any(|c| self.selection.copies.contains(&c.id));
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
        Editor { project: self.project(), variant: self.variant, catalogue: self.catalogue }
    }

    /// A setting of a preset in use as a number, or 0.
    pub fn number(&self, scope: Scope, slot: usize, key: &str) -> f64 {
        let Some(id) = OptionId::from_key(key) else { return 0.0 };
        let target = match scope {
            Scope::Print => Target::Print,
            Scope::Filament => Target::Filament(slot),
            Scope::Printer => Target::Printer,
        };
        catalogue::number(&catalogue::read(id.def(), self.editor().value(&target, id), self.variant))
            .unwrap_or(0.0)
    }

    pub fn result(&self, plate: PlateId) -> Option<&Outcome> {
        self.results.get(&plate)
    }

    /// See [`Document::fingerprint`]; current as of the last [`Workspace::tick`] or edit.
    pub fn fingerprint(&self, plate: PlateId) -> u64 {
        self.fingerprints.1.get(&plate).copied().unwrap_or_default()
    }

    /// The document changed since the plate was sliced.
    pub fn is_stale(&self, plate: PlateId) -> bool {
        self.results.get(&plate).is_some_and(|r| Some(&r.fingerprint) != self.fingerprints.1.get(&plate))
    }

    pub fn is_sliced(&self, plate: PlateId) -> bool {
        self.results.contains_key(&plate) && !self.is_stale(plate)
    }

    pub fn is_slicing(&self, plate: PlateId) -> bool {
        self.jobs.get(JobKey::Slice(plate.0)).is_some()
    }

    pub fn has_printable(&self, plate: PlateId) -> bool {
        self.document().on_plate(plate).any(|(_, c)| c.printable)
    }

    /// Problems of a plate: live checks first, then what slicing found.
    pub fn problems(&self, plate: PlateId) -> impl Iterator<Item = &Problem> {
        let sliced = self.results.get(&plate).filter(|_| !self.is_stale(plate));
        let found = self.problems.get(&plate).map(|(_, p)| p.as_slice()).unwrap_or_default();
        found.iter().chain(sliced.map(|r| r.sliced.problems.as_slice()).unwrap_or_default())
    }

    pub fn is_blocked(&self, plate: PlateId) -> bool {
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

    fn job(&self, plate: PlateId) -> SliceRequest {
        SliceRequest {
            project: self.project().clone(),
            plate,
            config: self.derived.config.clone(),
            volume: self.derived.volume.clone(),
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
        let project = self.project().clone();
        let document = &project.document;
        if document.plate(self.plate).is_none() {
            self.plate = document.plates[0].id;
        }
        if document.setup.version() != self.derived.version {
            self.derived = Derived::of(&project);
        }
        self.fingerprints =
            (revision, document.plates.iter().map(|p| (p.id, document.fingerprint(p.id))).collect());
        self.results.retain(|plate, _| document.plate(*plate).is_some());
        self.problems.retain(|plate, _| document.plate(*plate).is_some());
        self.changed_at = Instant::now();

        let mut old = std::mem::take(&mut self.bounds);
        for (object, copy) in document.instances() {
            let known = old
                .remove(&copy.id)
                .filter(|(o, transform, _)| Arc::ptr_eq(o, object) && *transform == copy.transform);
            let known = known
                .unwrap_or_else(|| (object.clone(), copy.transform, boxed(object.bounds(&copy.transform))));
            self.bounds.insert(copy.id, known);
        }
        self.selection.copies.retain(|id| document.instance(*id).is_some());
        self.selection.part = self.selection.part.filter(|id| document.part(*id).is_some());
        let variants = self.editor().variants(&Target::Print).len();
        if self.variant.index >= variants.max(1) {
            self.variant = Variant::default();
        }
    }

    fn finish(&mut self, done: Done) {
        match done {
            Done::Imported(Ok(objects), at) => {
                self.place(objects, at);
                // The usual view shows the whole plate, but not what towers over it.
                let filled = self.filled_bounds(self.plate);
                if filled.max.z > self.bed().size().max_element() * 0.35 {
                    self.requests.push(Request::Frame(filled));
                }
            }
            Done::Loaded(path, Ok(project)) => {
                self.prefs.add_recent(&path);
                self.begin(project, Some(path));
            }
            Done::Saved(path, state, Ok(())) => {
                self.history.mark_saved(state);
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
                        if let Some(copy) = d.instance_mut(*id) {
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
                        d.edit_instances(&[id], |object, copy| {
                            let center = object.bounds(&copy.transform).center();
                            copy.transform = edit::about(center, DMat3::from_quat(rotation)) * copy.transform;
                            object.rest(&mut copy.transform);
                        });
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
        self.note(NoteKind::Error, sentence(text), None);
    }

    // ---- Changing the document ----

    /// Every change goes through here, so every change can be undone. See [`History::edit`] for `tag`.
    pub fn edit<R>(&mut self, label: &str, tag: Option<u64>, change: impl FnOnce(&mut Document) -> R) -> R {
        self.edit_project(label, tag, |project| change(&mut project.document))
    }

    fn edit_project<R>(
        &mut self,
        label: &str,
        tag: Option<u64>,
        change: impl FnOnce(&mut Project) -> R,
    ) -> R {
        let result = self.history.edit(label, tag, change);
        self.refresh();
        result
    }

    /// Ends a run of edits with the same tag.
    pub fn seal(&mut self) {
        self.history.seal();
    }

    pub fn undo(&mut self) {
        if let Some(label) = self.undo_label().map(str::to_owned) {
            self.history.undo();
            self.refresh();
            self.note(NoteKind::Info, format!("Undid “{label}”"), None);
        }
    }

    pub fn redo(&mut self) {
        if let Some(label) = self.redo_label().map(str::to_owned) {
            self.history.redo();
            self.refresh();
            self.note(NoteKind::Info, format!("Redid “{label}”"), None);
        }
    }

    pub fn apply_fix(&mut self, problem: &Problem) {
        match problem.fix {
            Some(Fix::Arrange) => self.arrange(),
            Some(Fix::DropToPlate) => {
                if let Some(object) = problem.object {
                    self.select_object(object, false);
                }
                self.transform_selection("Drop to plate", None, true, |placed| placed.transform);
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

    pub fn slice(&mut self, plate: PlateId) {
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
        let job = self.job(plate);
        self.jobs.start(JobKey::Arrange, "Arranging", move |ctx| {
            Done::Arranged(plate, engine::place::arrange(&job, ctx))
        });
    }

    /// Copies of the same object may stand differently, so each is judged by itself.
    fn orient(&mut self) {
        let mut ids: Vec<_> = self.selected().collect();
        if ids.is_empty() {
            ids = self.document().on_plate(self.plate).map(|(_, copy)| copy.id).collect();
        }
        let job = self.job(self.plate);
        self.jobs.start(JobKey::Orient, "Orienting", move |ctx| {
            let copies = ids.iter().filter_map(|id| job.project.document.instance(*id));
            let turn = |(object, copy): (&Arc<Object>, &Arc<Instance>)| {
                let angle = job.number(Some(object), "support_threshold_angle");
                Ok((copy.id, engine::place::orient(object, copy, angle, ctx)?))
            };
            Done::Oriented(copies.map(turn).collect())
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
        let at = at.and_then(|world| self.plate_under(world));
        let (engine, owned) = (self.engine.clone(), path.to_owned());
        self.jobs.start(JobKey::Independent, format!("Opening {}", file_name(path)), move |ctx| {
            let objects = engine.import(&owned, ctx);
            // What the first frame and the first click need: hulls and picking trees.
            for part in objects.iter().flatten().flat_map(|o| &o.parts) {
                ctx.progress(0.8, "Preparing");
                part.mesh.hull();
                super::picking::warm(&part.mesh);
            }
            Done::Imported(objects, at)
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
        let (engine, project) = (self.engine.clone(), self.project().clone());
        let state = self.history.state();
        self.jobs.start(JobKey::Independent, format!("Saving {}", file_name(&path)), move |ctx| {
            let result = engine.save_project(&project, &path, ctx);
            Done::Saved(path, state, result)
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
        let volume = self.derived.volume.clone();
        let plate = self.edit(&format!("Add {} calibration", kind.label().to_lowercase()), None, |d| {
            let id = d.add_plate();
            if let Some(plate) = d.plates.get_mut(id) {
                plate.name = kind.label().into();
            }
            for object in objects {
                objects::put(d, object, id, None, &volume);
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
                let target = match scope {
                    Scope::Print => Target::Print,
                    Scope::Filament => Target::Filament(slot),
                    Scope::Printer => Target::Printer,
                };
                self.revert_target("Discard changes", &target);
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
        match presets::fresh(&self.catalog, &self.prefs) {
            Ok(project) => self.begin(project, None),
            Err(error) => self.fail(error.to_string()),
        }
    }

    /// Replaces the open project.
    fn begin(&mut self, project: Project, file: Option<PathBuf>) {
        self.plate = project.document.plates[0].id;
        self.history = History::new(project);
        self.results.clear();
        self.problems.clear();
        self.bounds.clear();
        self.fingerprints.0 = u64::MAX;
        self.selection = Selection::default();
        self.file = file;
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
            Undo => self.undo_label().is_some(),
            Redo => self.redo_label().is_some(),
            Copy | Duplicate | Delete | Deselect | DropToPlate | MirrorX | MirrorY | MirrorZ
            | ResetTransform | Move | Rotate | Scale | TogglePrintable => selected,
            Split => self.selected_objects().len() == 1,
            Merge => self.selected_objects().len() > 1,
            MakeIndependent => {
                self.selection.copies.len() == 1
                    && self
                        .selected()
                        .next()
                        .and_then(|id| self.document().instance(id))
                        .is_some_and(|(o, _)| o.instances.len() > 1)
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
            C::Copy => self.copy(),
            C::Paste => self.paste(),
            C::Duplicate => self.duplicate(),
            C::Delete => self.delete(),
            C::SelectAll => {
                let all: Vec<_> = self.document().on_plate(self.plate).map(|(_, c)| c.id).collect();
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
            C::DropToPlate => {
                self.transform_selection("Drop to plate", None, true, |placed| placed.transform)
            }
            C::MirrorX => self.mirror(DVec3::new(-1.0, 1.0, 1.0)),
            C::MirrorY => self.mirror(DVec3::new(1.0, -1.0, 1.0)),
            C::MirrorZ => self.mirror(DVec3::new(1.0, 1.0, -1.0)),
            C::ResetTransform => self.reset_transform(),
            C::Split => self.split(),
            C::Merge => self.merge(),
            C::MakeIndependent => self.make_independent(),
            C::TogglePrintable => {
                let ids: Vec<_> = self.selected().collect();
                let document = self.document();
                let on = !ids.iter().filter_map(|id| document.instance(*id)).all(|(_, c)| c.printable);
                self.edit(if on { "Print object" } else { "Skip object" }, None, |d| {
                    d.edit_instances(&ids, |_, copy| copy.printable = on);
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
                    if let Some(plate) = d.plates.get_mut(plate) {
                        plate.locked = !plate.locked;
                    }
                });
            }
            C::Slice => {
                self.slice(self.plate);
                self.show_toolpaths = true;
            }
            C::SliceAll => {
                let plates: Vec<_> = self.document().plates.iter().map(|p| p.id).collect();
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

    fn step_plate(&mut self, by: isize) {
        let plates = &self.document().plates;
        let index = self.document().plates.index_of(self.plate).unwrap_or(0) as isize + by;
        let id = plates[index.rem_euclid(plates.len() as isize) as usize].id;
        self.set_plate(id);
        self.requests.push(Request::Frame(self.plate_bounds(id)));
    }
}

impl Derived {
    fn of(project: &Project) -> Self {
        let config = project.presets.full_config();
        let invalid = validate(&config, false).into_iter().map(|i| (i.id, plainly(&i.reason))).collect();
        Self {
            version: project.document.setup.version(),
            volume: Arc::new(BuildVolume::of(&project.presets.printer)),
            config: Arc::new(config),
            invalid,
        }
    }
}

/// Errors of libraries are written to follow a colon.
pub(crate) fn sentence(text: impl Into<String>) -> String {
    let mut text = text.into();
    if let Some(first) = text.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    text
}

/// What is wrong with a value, for the row that shows it.
fn plainly(reason: &Reason) -> String {
    match reason {
        Reason::Value(value) if value.trim_matches(['0', '.', '%']).is_empty() => {
            "Must be more than 0".into()
        }
        Reason::Value(value) => format!("{value} does not work here"),
        Reason::OutOfRange { min: Some(min), max: Some(max), .. } => format!("Must be from {min} to {max}"),
        Reason::OutOfRange { min: Some(min), .. } => format!("Must be at least {min}"),
        Reason::OutOfRange { max: Some(max), .. } => format!("Must be at most {max}"),
        Reason::LineTooWide(_) => "Too wide for this nozzle".into(),
        other => sentence(other.to_string()),
    }
}

fn boxed(bounds: rslicer_geometry::Aabb<DVec3>) -> Aabb {
    if bounds.is_empty() { Aabb::EMPTY } else { Aabb::new(bounds.min.as_vec3(), bounds.max.as_vec3()) }
}

pub fn counted(count: usize, noun: &str) -> String {
    if count == 1 { format!("1 {noun}") } else { format!("{count} {noun}s") }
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
pub(crate) mod tests;
