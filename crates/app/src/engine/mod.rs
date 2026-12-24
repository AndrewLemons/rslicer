//! Everything the interface needs from a slicing engine.
//!
//! [`EngineApi`] is the only door between the application and the engine. Its methods take immutable snapshots, never touch
//! the interface, and report through [`JobCtx`], so the caller runs the slow ones on workers. [`mock`] implements it with
//! generated toolpaths until the real engine takes over.

pub mod library;
pub mod mesh;
pub mod mock;
pub mod settings;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rslicer_render::Toolpath;

pub use library::{Library, Preset, PrinterModel, Vendor};
pub use mesh::Mesh;
pub use settings::{Catalogue, Level, Scope, Setting, ValueKind, Values};

pub use crate::jobs::{Cancelled, JobCtx};
pub use crate::state::document::PartRole;
use crate::state::document::{Document, Id, Object, Transform};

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

    /// Setting definitions. Called once, on a worker.
    fn catalogue(&self) -> Result<Catalogue, EngineError>;
    /// Printers and built-in presets. Called once, on a worker.
    fn library(&self) -> Result<Library, EngineError>;

    /// File extensions [`EngineApi::import`] reads, lower case.
    fn import_extensions(&self) -> &'static [&'static str];
    /// Reads models. Each result is one object; meshes arrive with their picking tree built.
    fn import(&self, path: &Path, ctx: &JobCtx) -> Result<Vec<ImportedObject>, EngineError>;
    fn shape(&self, shape: Shape) -> Arc<Mesh>;

    /// Extension of project files, without the dot.
    fn project_extension(&self) -> &'static str;
    fn load_project(&self, path: &Path, ctx: &JobCtx) -> Result<Document, EngineError>;
    fn save_project(&self, document: &Document, path: &Path, ctx: &JobCtx) -> Result<(), EngineError>;

    /// What stands in the way of a good print. Called on a worker after every change, so it must take milliseconds.
    fn check(&self, job: &SliceRequest) -> Vec<Problem>;
    fn slice(&self, job: &SliceRequest, ctx: &JobCtx) -> Result<Sliced, EngineError>;

    /// New transforms for the copies on one plate; copies that do not fit are left out.
    fn arrange(&self, job: &SliceRequest, ctx: &JobCtx) -> Result<Vec<(Id, Transform)>, EngineError>;
    /// The rotation that prints best.
    fn orient(&self, object: &Object, ctx: &JobCtx) -> Result<glam::Quat, EngineError>;
    /// Objects of a calibration print, with the settings they need.
    fn calibration(&self, kind: Calibration, job: &SliceRequest) -> Result<Vec<ImportedObject>, EngineError>;
}

/// One plate of one version of the document.
#[derive(Clone)]
pub struct SliceRequest {
    pub document: Arc<Document>,
    pub plate: Id,
    pub library: Arc<Library>,
    pub catalogue: Arc<Catalogue>,
}

impl SliceRequest {
    /// A print-wide or filament setting as a number.
    pub fn number(&self, scope: Scope, key: &str) -> f64 {
        let value = self.document.value(&self.library, &self.catalogue, scope, 0, key);
        settings::number(&value).unwrap_or(0.0)
    }

    pub fn is_on(&self, key: &str) -> bool {
        settings::is_on(&self.document.value(&self.library, &self.catalogue, Scope::Print, 0, key))
    }

    /// A setting as `object` sees it.
    pub fn object_number(&self, object: &Object, key: &str) -> f64 {
        object.changes.get(key).and_then(settings::number).unwrap_or_else(|| self.number(Scope::Print, key))
    }

    pub fn object_is_on(&self, object: &Object, key: &str) -> bool {
        object.changes.get(key).map_or_else(|| self.is_on(key), settings::is_on)
    }
}

pub struct ImportedObject {
    pub name: String,
    pub parts: Vec<(String, Arc<Mesh>)>,
    pub changes: Values,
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
    pub object: Option<Id>,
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
