//! Everything the interface needs from a slicing engine.
//!
//! [`EngineApi`] is the only door between the application and the engine. Its methods take immutable snapshots, never touch
//! the interface, and report through [`JobCtx`], so the caller runs the slow ones on workers. [`mock`] implements it with
//! generated toolpaths until the real engine takes over.

pub mod mock;
pub mod place;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rslicer_config::{DynamicConfig, Layers, Lookup, OptionId};
use rslicer_mesh::{Mesh, Monitor, shapes};
use rslicer_model::{BuildVolume, Object, ObjectId, PlateId};
use rslicer_render::Toolpath;

pub use crate::jobs::{Cancelled, JobCtx};
use crate::state::catalogue;
use crate::state::project::Project;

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
    #[error("{0}")]
    Other(String),
}

fn name(path: &Path) -> String {
    path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned()
}

pub trait EngineApi: Send + Sync {
    /// Shown permanently in the interface, for engines whose output must not be printed.
    fn notice(&self) -> Option<&'static str> {
        None
    }

    /// File extensions [`EngineApi::import`] reads, lower case.
    fn import_extensions(&self) -> &'static [&'static str];
    /// Reads models, as objects without copies.
    fn import(&self, path: &Path, ctx: &JobCtx) -> Result<Vec<Object>, EngineError>;

    /// Extension of project files, without the dot.
    fn project_extension(&self) -> &'static str;
    fn load_project(&self, path: &Path, ctx: &JobCtx) -> Result<Project, EngineError>;
    fn save_project(&self, project: &Project, path: &Path, ctx: &JobCtx) -> Result<(), EngineError>;

    /// What stands in the way of a good print. Called on a worker after every change, so it must take milliseconds.
    fn check(&self, job: &SliceRequest) -> Vec<Problem>;
    fn slice(&self, job: &SliceRequest, ctx: &JobCtx) -> Result<Sliced, EngineError>;

    /// Objects of a calibration print, with the settings they need.
    fn calibration(&self, kind: Calibration, job: &SliceRequest) -> Result<Vec<Object>, EngineError>;
}

/// One plate of one version of the project.
#[derive(Clone)]
pub struct SliceRequest {
    pub project: Arc<Project>,
    pub plate: PlateId,
    /// Every setting, from all presets together.
    pub config: Arc<DynamicConfig>,
    pub volume: Arc<BuildVolume>,
}

impl SliceRequest {
    /// The text of a setting for the first filament and nozzle; as `object` sees it, if given.
    pub fn text(&self, object: Option<&Object>, key: &str) -> String {
        let Some(id) = OptionId::from_key(key) else { return String::new() };
        let own: &dyn Lookup = match object {
            Some(object) => &object.settings,
            None => &*self.config,
        };
        let layers = [own, &*self.config];
        let layers = Layers(&layers);
        catalogue::read(id.def(), layers.value(id).unwrap_or_else(|| id.default_value()), Default::default())
    }

    pub fn number(&self, object: Option<&Object>, key: &str) -> f64 {
        catalogue::number(&self.text(object, key)).unwrap_or(0.0)
    }

    pub fn is_on(&self, object: Option<&Object>, key: &str) -> bool {
        catalogue::is_on(&self.text(object, key))
    }

    /// A setting of the filament in a slot.
    pub fn filament(&self, slot: usize, key: &str) -> f64 {
        let value = OptionId::from_key(key).and_then(|id| {
            let value = self.project.presets.filaments.get(slot)?.value(id)?;
            catalogue::number(&catalogue::read(id.def(), value, Default::default()))
        });
        value.unwrap_or(0.0)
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

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Calibration {
    Temperature,
    FlowRate,
    PressureAdvance,
    Retraction,
    MaxFlow,
    Tolerance,
}

impl Calibration {
    pub const ALL: [Calibration; 6] = [
        Self::Temperature,
        Self::FlowRate,
        Self::PressureAdvance,
        Self::Retraction,
        Self::MaxFlow,
        Self::Tolerance,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Temperature => "Temperature",
            Self::FlowRate => "Flow rate",
            Self::PressureAdvance => "Pressure advance",
            Self::Retraction => "Retraction",
            Self::MaxFlow => "Maximum flow",
            Self::Tolerance => "Tolerance",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Severity {
    /// Worth knowing.
    Note,
    Warning,
    /// The plate cannot be sliced.
    Error,
}

/// Something about a plate the user should know, where it is, and how to repair it.
#[derive(Clone, PartialEq, Debug)]
pub struct Problem {
    pub severity: Severity,
    pub text: String,
    /// The object *Show me* frames.
    pub object: Option<ObjectId>,
    /// The setting *Show me* opens.
    pub setting: Option<&'static str>,
    pub fix: Option<Fix>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Fix {
    Arrange,
    DropToPlate,
    /// Turn a print setting on, for one object or for the whole print.
    TurnOn(&'static str),
}

impl Fix {
    pub fn label(self) -> &'static str {
        match self {
            Self::Arrange => "Arrange",
            Self::DropToPlate => "Drop to plate",
            Self::TurnOn("enable_support") => "Turn on supports",
            Self::TurnOn(_) => "Turn on",
        }
    }
}

/// The result of slicing one plate.
pub struct Sliced {
    pub toolpath: Arc<Toolpath>,
    pub gcode: Arc<dyn Gcode>,
    /// Including heating and preparation.
    pub seconds: f32,
    /// One entry per filament slot in use.
    pub filaments: Vec<FilamentUse>,
    pub problems: Vec<Problem>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FilamentUse {
    pub slot: usize,
    pub grams: f32,
    pub meters: f32,
    pub cost: f32,
}

/// G-code that is written on demand, so that the text of a large print never sits in memory for the preview's sake.
pub trait Gcode: Send + Sync {
    fn line_count(&self) -> usize;
    /// The line that performs a move of the toolpath.
    fn line_of_move(&self, index: usize) -> usize;
    fn lines(&self, range: std::ops::Range<usize>) -> Vec<String>;
    fn write(&self, out: &mut dyn Write, ctx: &JobCtx) -> Result<(), GcodeError>;
}

#[derive(Debug, thiserror::Error)]
pub enum GcodeError {
    #[error(transparent)]
    Cancelled(#[from] Cancelled),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}
