//! Everything the interface needs from a slicing engine.
//!
//! [`Engine`] is the only door between the application and the crates that slice and read files. Its methods take immutable
//! snapshots, never touch the interface, and report through [`JobCtx`], so the caller runs the slow ones on workers.

mod calibration;
pub mod check;
mod gcode;
mod layering;
mod numerals;
pub mod open;
pub mod parcel;
pub mod place;
pub mod slice;
mod toolpath;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use rslicer_config::enums::PrintSequence;
use rslicer_config::{DynamicConfig, Layers, Lookup, OptionId, keys};
use rslicer_engine::memory::{self, Budget, OutOfMemory, Watch};
use rslicer_engine::{Keep, Session};
use rslicer_formats::StepOptions;
use rslicer_mesh::{Mesh, Monitor, shapes};
use rslicer_model::{BuildVolume, Document, Object, ObjectId, PlateId};
pub use rslicer_model::{Calibration, Trial};
use rslicer_presets::LibraryId;
use rslicer_render::{Feature, Kind, Toolpath};

pub use self::calibration::{Calibrated, Wish, about, is_bowden, step_of, value_text};
pub use self::gcode::{Gcode, LayerText, Scripting};
pub use self::layering::layering;
pub use self::open::{Coloring, Models, Opened, Tint, View};
pub use crate::jobs::{Cancelled, JobCtx};
use crate::state::catalogue::{self, Scope, catalogue};
use crate::state::resolved::Resolved;
use crate::state::workspace::lower_first;

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error(transparent)]
    Cancelled(#[from] Cancelled),
    #[error("Could not read {}: {source}", name(path))]
    Read { path: PathBuf, source: std::io::Error },
    #[error("Could not write {}: {source}", name(path))]
    Write { path: PathBuf, source: std::io::Error },
    #[error("{} is not a file rslicer can open: {reason}", name(path))]
    Format { path: PathBuf, reason: String },
    #[error("{0} A simpler model or a smaller file needs less.")]
    Memory(OutOfMemory),
    #[error("{0}")]
    Other(String),
}

impl EngineError {
    /// What could not be done with which file, and why.
    pub fn of_file(&self) -> Option<(&'static str, &Path, String)> {
        Some(match self {
            Self::Read { path, source } => ("open", path, source.to_string()),
            Self::Write { path, source } => ("save", path, source.to_string()),
            Self::Format { path, reason } => ("open", path, reason.clone()),
            _ => return None,
        })
    }
}

fn name(path: &Path) -> String {
    path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned()
}

/// Bytes that writing a file may take. Files are written piece by piece.
const FOR_WRITING: u64 = 2_000_000_000;

/// Extension of project files, without the dot.
pub const PROJECT: &str = "3mf";

/// Slices plates one after the other and keeps the results of the last one, so that slicing after a change only redoes what
/// the change affects.
pub struct Engine {
    session: Mutex<Session>,
    /// `None` to ask the system before each job.
    budget: Option<Budget>,
}

impl Default for Engine {
    fn default() -> Self {
        Self { session: Mutex::new(Session::new(Keep::Latest)), budget: None }
    }
}

impl Engine {
    /// Lets jobs use a certain amount of memory instead of a share of what the computer has.
    #[cfg(test)]
    pub(crate) fn with_budget(budget: Budget) -> Self {
        let session = Session::new(Keep::Latest).with_budget(budget);
        Self { session: Mutex::new(session), budget: Some(budget) }
    }

    /// Stops work that needs more memory than the computer can spare. Not for [`slice`](Self::slice), which sees to it.
    pub fn guarded<R>(
        &self,
        ctx: &JobCtx,
        work: impl FnOnce(&JobCtx) -> Result<R, EngineError>,
    ) -> Result<R, EngineError> {
        self.within(self.budget(), ctx, work)
    }

    /// The same for writing what the user has. What is there already, or grows beside it, is no reason to refuse that: it only
    /// has to stop if it takes much itself.
    pub fn guarded_writing<R>(
        &self,
        ctx: &JobCtx,
        work: impl FnOnce(&JobCtx) -> Result<R, EngineError>,
    ) -> Result<R, EngineError> {
        let there = self.budget().bytes().max(memory::used().unwrap_or(0));
        self.within(Budget::new(there.saturating_add(FOR_WRITING)), ctx, work)
    }

    fn budget(&self) -> Budget {
        self.budget.unwrap_or_else(Budget::of_machine)
    }

    fn within<R>(
        &self,
        budget: Budget,
        ctx: &JobCtx,
        work: impl FnOnce(&JobCtx) -> Result<R, EngineError>,
    ) -> Result<R, EngineError> {
        let (part, stop) = ctx.stoppable();
        let watch = Watch::new(budget, stop);
        // There may be too little from the start.
        let result = part.check().map_err(EngineError::from).and_then(|()| work(&part));
        result.map_err(|error| match watch.exceeded() {
            Some(reason) if ctx.check().is_ok() => EngineError::Memory(reason),
            _ => error,
        })
    }

    /// Reads a file, best within [`guarded`](Self::guarded). `only_models` leaves out plates and settings of projects.
    pub fn open(
        &self,
        path: &Path,
        only_models: bool,
        step: StepOptions,
        ctx: &JobCtx,
    ) -> Result<Opened, EngineError> {
        open::open(path, only_models, step, ctx)
    }

    /// `presets` are those of the document, and `addresses` where libraries can be had.
    pub fn save(
        &self,
        document: &Document,
        presets: &Resolved,
        addresses: &BTreeMap<LibraryId, String>,
        path: &Path,
        ctx: &JobCtx,
    ) -> Result<(), EngineError> {
        self.guarded_writing(ctx, |ctx| open::save(document, presets, addresses, path, ctx))
    }

    /// What stands in the way of a good print. Takes milliseconds, so that it can follow every change.
    pub fn check(&self, job: &SliceRequest) -> Vec<Problem> {
        check::check(job)
    }

    pub fn slice(&self, job: &SliceRequest, ctx: &JobCtx) -> Result<Sliced, EngineError> {
        slice::slice(self, job, ctx)
    }

    pub fn calibration(&self, kind: Calibration, wish: Wish, job: &SliceRequest) -> Calibrated {
        calibration::plate(kind, wish, job)
    }

    /// Frees what is kept for slicing again. Does nothing while a plate is being sliced.
    pub fn forget(&self) {
        if let Ok(session) = self.session.try_lock() {
            session.clear();
        }
    }
}

/// One plate of one version of the project.
#[derive(Clone)]
pub struct SliceRequest {
    pub document: Arc<Document>,
    pub plate: PlateId,
    /// Every setting, from all presets together, with those of the plate on top.
    pub config: Arc<DynamicConfig>,
    pub volume: Arc<BuildVolume>,
    pub presets: Arc<Resolved>,
}

impl SliceRequest {
    pub fn new(document: Arc<Document>, plate: PlateId, presets: Arc<Resolved>) -> Self {
        let mut config = DynamicConfig::clone(&presets.config);
        if let Some(plate) = document.plate(plate) {
            config.apply(&plate.settings);
        }
        Self { document, plate, config: Arc::new(config), volume: presets.volume.clone(), presets }
    }

    /// The text of a setting for the first filament and nozzle; as `object` sees it, if given.
    pub fn text(&self, object: Option<&Object>, id: impl Into<OptionId>) -> String {
        let id = id.into();
        let own: &dyn Lookup = match object {
            Some(object) => &object.settings,
            None => &*self.config,
        };
        let layers = [own, &*self.config];
        let layers = Layers(&layers);
        let variant = Scope::of(id).map(|scope| self.presets.variant(scope, 0, 0)).unwrap_or_default();
        catalogue::read(id.def(), layers.value(id).unwrap_or_else(|| id.default_value()), variant)
    }

    pub fn number(&self, object: Option<&Object>, id: impl Into<OptionId>) -> f64 {
        catalogue::number(&self.text(object, id)).unwrap_or(0.0)
    }

    pub fn is_on(&self, object: Option<&Object>, id: impl Into<OptionId>) -> bool {
        catalogue::is_on(&self.text(object, id))
    }

    /// Whether objects are printed one after the other, each from the plate up.
    pub fn is_by_object(&self) -> bool {
        let copies = self.document.on_plate(self.plate).filter(|(_, copy)| copy.printable);
        self.config.get_or_default(keys::SEQUENCE_MODE) == PrintSequence::ByObject && copies.count() > 1
    }

    /// Whether the plate is a test print. These hang over on purpose, and supports would spoil them.
    pub fn is_trial(&self) -> bool {
        self.document.plate(self.plate).is_some_and(|plate| plate.trial.is_some())
    }

    /// A setting of the filament in a slot.
    pub fn filament(&self, slot: usize, id: OptionId) -> f64 {
        self.presets.filament_text(slot, id).and_then(|text| catalogue::number(&text)).unwrap_or(0.0)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub enum Shape {
    Cube,
    Cylinder,
    Sphere,
    Cone,
    Torus,
    Disc,
}

impl Shape {
    pub const ALL: [Shape; 6] =
        [Self::Cube, Self::Cylinder, Self::Sphere, Self::Cone, Self::Torus, Self::Disc];

    pub fn label(self) -> &'static str {
        match self {
            Self::Cube => "Cube",
            Self::Cylinder => "Cylinder",
            Self::Sphere => "Sphere",
            Self::Cone => "Cone",
            Self::Torus => "Torus",
            Self::Disc => "Disc",
        }
    }

    pub fn mesh(self) -> Mesh {
        const SIDES: usize = 96;
        match self {
            Self::Cube => shapes::cuboid(20.0, 20.0, 20.0),
            Self::Cylinder => shapes::cylinder(10.0, 20.0, SIDES),
            Self::Sphere => shapes::sphere(10.0, SIDES),
            Self::Cone => shapes::cone(10.0, 20.0, SIDES),
            Self::Torus => shapes::torus(12.0, 4.0, SIDES, SIDES / 2),
            Self::Disc => shapes::cylinder(15.0, 0.4, SIDES),
        }
    }
}

/// Runs mesh operations with the cancellation of a job.
pub fn with_monitor<R>(ctx: &JobCtx, run: impl FnOnce(Monitor) -> R) -> R {
    let cancelled = || ctx.check().is_err();
    run(Monitor { cancelled: Some(&cancelled), progress: None })
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Severity {
    /// Worth knowing.
    Note,
    Warning,
    /// The plate cannot be sliced.
    Error,
}

/// What is wrong. Problems of one kind are told together and repaired at once.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ProblemKind {
    Empty,
    Gaps,
    TooTall,
    Blocked,
    BelowPlate,
    TooLarge,
    OffPlate,
    Floating,
    /// Where the carriage would have to leave the bed.
    NearEdge,
    Overhang,
    /// With this other object.
    Overlap(ObjectId),
    /// Too thick for the nozzle or for the lines.
    ThickLayers,
    ThickFirstLayer,
    /// Told together only where the words are the same.
    Other,
}

/// Something about a plate the user should know, where it is, and how to repair it.
#[derive(Clone, PartialEq, Debug)]
pub struct Problem {
    pub kind: ProblemKind,
    pub severity: Severity,
    pub text: String,
    /// The object *Show me* frames.
    pub object: Option<ObjectId>,
    /// The setting *Show me* opens.
    pub setting: Option<OptionId>,
    pub fix: Option<Fix>,
    /// An error that does not keep the slicer from its work: the user can go on at their own risk.
    pub is_passable: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Fix {
    Arrange,
    DropToPlate,
    Repair,
    /// Turn a print setting on, for some objects or for the whole print.
    TurnOn(OptionId),
    /// Back to the value of the preset.
    Reset(OptionId),
}

impl Fix {
    /// Beside the words of the problem, which name what it is about.
    pub fn verb(self) -> String {
        match self {
            Self::TurnOn(_) => "Turn on".into(),
            Self::Reset(_) => "Reset".into(),
            other => other.label(),
        }
    }

    pub fn label(self) -> String {
        match self {
            Self::Arrange => "Arrange".into(),
            Self::DropToPlate => "Drop to plate".into(),
            Self::Repair => "Repair".into(),
            Self::TurnOn(id) if id == keys::SUPPORT_ENABLED.id => "Turn on supports".into(),
            Self::TurnOn(_) => "Turn on".into(),
            Self::Reset(id) => {
                let title = catalogue().find(id).map_or(id.name(), |setting| setting.title.as_str());
                format!("Reset {}", lower_first(title))
            }
        }
    }
}

/// The result of slicing one plate.
pub struct Sliced {
    pub toolpath: Arc<Toolpath>,
    pub gcode: Arc<Gcode>,
    /// Including heating and preparation.
    pub seconds: f32,
    /// Seconds for changing filaments, with everything that is needed for it: flushing, the prime tower and the way there.
    pub changing: f32,
    /// The part of `changing` that is not lines, by what the moves do. These moves are in the times of the toolpath too.
    pub changing_moves: [f32; Kind::ALL.len()],
    /// Seconds of the sparse infill of each layer: what tells how much less of it would save.
    pub infill: Vec<f32>,
    /// How often the printer changes filaments.
    pub changes: u32,
    /// One entry per filament slot in use.
    pub filaments: Vec<FilamentUse>,
    pub problems: Vec<Problem>,
    /// Slots whose filament gets soft at the temperature of the bed. No problem of the plate, since it is so with the
    /// settings of most makers: heat that builds up in a closed printer can clog the nozzle.
    pub softened: Vec<usize>,
}

impl Sliced {
    /// Seconds that no move accounts for: heating, probing and other waits.
    pub fn waiting(&self) -> f32 {
        let path = &self.toolpath;
        let lines: f32 = Feature::ALL.iter().map(|f| path.usage(*f).seconds).sum();
        let kinds: f32 = Kind::ALL.iter().skip(1).map(|k| path.kind_seconds(*k)).sum();
        (self.seconds - lines - kinds).max(0.0)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FilamentUse {
    pub slot: usize,
    pub grams: f32,
    pub meters: f32,
    pub cost: f32,
    /// Part of `grams` that does not end up in the objects: prime tower and flushing.
    pub wasted_grams: f32,
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::state::project::tests::{add_cube, project, resolved};

    pub(crate) fn job(document: Document) -> SliceRequest {
        let presets = resolved(&document);
        SliceRequest::new(Arc::new(document.clone()), document.plates[0].id, presets)
    }

    #[test]
    fn settings_of_objects_win() {
        let mut p = project();
        let object = p.objects[0].id;
        p.object_mut(object).unwrap().settings.set(keys::WALL_LOOPS, 7);
        let job = job(p);
        assert_eq!(job.number(Some(&job.document.objects[0]), keys::WALL_LOOPS), 7.0);
        assert_eq!(job.number(None, keys::WALL_LOOPS), 2.0);
        assert_eq!(job.number(None, keys::NOZZLE_DIAMETER), 0.4);
    }

    #[test]
    fn slices_and_shows_the_commands_behind_each_move() {
        let engine = Engine::default();
        let sliced = engine.slice(&job(project()), &JobCtx::detached()).unwrap();
        let path = &sliced.toolpath;
        assert_eq!(path.layers().len(), 100);
        assert!((path.bounds().max.z - 20.0).abs() < 0.01, "{:?}", path.bounds());
        assert!(sliced.seconds > 300.0 && sliced.filaments[0].grams > 1.0);
        // Heating, and little else: the rest is in the legend line by line.
        let waiting = sliced.waiting();
        let moving: f32 = Feature::ALL.iter().map(|f| path.usage(*f).seconds).sum::<f32>()
            + Kind::ALL.iter().skip(1).map(|k| path.kind_seconds(*k)).sum::<f32>();
        assert!(
            (moving + waiting - sliced.seconds).abs() < 1.0,
            "the legend adds up to the time of the print"
        );
        assert!((100.0..400.0).contains(&waiting), "{waiting} of {}", sliced.seconds);
        let text = sliced.gcode.layer(50);
        let moves = path.layer_moves(50);
        let mut extrusions = 0;
        for i in 0..moves.len() {
            let (m, _) = path.get(moves.start + i).unwrap();
            if m.kind == rslicer_render::Kind::Extrude {
                let line = text.line(text.line_of_move(i));
                assert!(line.starts_with('G') && line.contains('E'), "{line}");
                extrusions += 1;
            }
        }
        assert!(extrusions > 20);
    }

    /// Slicing has enough here, only the preview does not.
    #[test]
    fn a_preview_without_memory_leaves_nothing_behind() {
        let mut p = project();
        for i in 0..4 {
            add_cube(&mut p, "More", glam::DVec3::new(50.0 + 40.0 * f64::from(i), 60.0, 0.0));
        }
        let engine = Engine { budget: Some(Budget::new(1)), ..Engine::default() };
        let job = job(p);
        let result = engine.slice(&job, &JobCtx::detached());
        assert!(matches!(result, Err(EngineError::Memory(_))), "{:?}", result.err());
        let engine = Engine { budget: None, ..engine };
        assert!(engine.slice(&job, &JobCtx::detached()).is_ok());
    }

    #[test]
    fn cancelling_is_not_taken_for_a_lack_of_memory() {
        let engine = Engine::with_budget(Budget::new(1));
        let wait = |ctx: &JobCtx| -> Result<(), EngineError> {
            loop {
                ctx.check()?;
                std::thread::yield_now();
            }
        };
        assert!(matches!(engine.guarded(&JobCtx::detached(), wait), Err(EngineError::Memory(_))));
        let (cancelled, cancel) = JobCtx::detached().stoppable();
        cancel();
        assert!(matches!(engine.guarded(&cancelled, wait), Err(EngineError::Cancelled(_))));
    }

    #[test]
    fn files_come_back_as_they_were() {
        let folder = tempfile::tempdir().unwrap();
        let ctx = JobCtx::detached();
        let engine = Engine::default();
        let mut p = project();
        add_cube(&mut p, "Second", glam::DVec3::new(50.0, 60.0, 0.0));
        let path = folder.path().join("two.3mf");
        engine.save(&p, &resolved(&p), &BTreeMap::new(), &path, &ctx).unwrap();
        let Opened::Project(read) = engine.open(&path, false, StepOptions::default(), &ctx).unwrap() else {
            panic!("a project")
        };
        assert_eq!(read.document.objects.len(), 2);
        assert_eq!(read.document.instances().count(), 2);
        let Opened::Models(Models { objects: models, .. }) =
            engine.open(&path, true, StepOptions::default(), &ctx).unwrap()
        else {
            panic!("models")
        };
        assert_eq!(models.len(), 2);

        let sliced = engine.slice(&job(p), &ctx).unwrap();
        let file = sliced.gcode.save("", &folder.path().join("two.gcode"), &Scripting::Skip, &ctx).unwrap();
        let Opened::Gcode(view) = engine.open(&file, false, StepOptions::default(), &ctx).unwrap() else {
            panic!("G-code")
        };
        assert_eq!(view.sliced.toolpath.layers().len(), sliced.toolpath.layers().len());
        assert!((view.sliced.seconds / sliced.seconds - 1.0).abs() < 0.02);
        assert_eq!(view.colors.len(), 1);
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 2, "no leftovers");
    }
}
