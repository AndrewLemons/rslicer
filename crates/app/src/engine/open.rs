//! Files: models, projects and G-code.

use std::collections::BTreeMap;
use std::io;
use std::path::Path;
use std::sync::Arc;

use rslicer_config::color::Lab;
use rslicer_config::{Lookup, keys};
use rslicer_formats::presets::Carried;
use rslicer_formats::threemf::{self, Export, Foreign, Package, Program};
use rslicer_formats::{
    Contents, Format, FormatError, Options, Palette, Problem, Scene, StepOptions, change_filaments, read,
};
use rslicer_gcode::GcodeFile;
use rslicer_mesh::Monitor;
use rslicer_model::{BuildVolume, Color, Document, EmbeddedPreset, Object, PresetKind};
use rslicer_orca::describe::Described;
use rslicer_presets::{Kind, LibraryId};

use super::gcode::Viewed;
use super::{EngineError, JobCtx, Sliced, slice};
use crate::state::project::FILAMENT_COLORS;
use crate::state::resolved::Resolved;

/// Endings of files with G-code, which is shown and cannot be changed.
pub const GCODE: [&str; 5] = ["gcode", "gco", "g", "ngc", "nc"];
/// Patches of colour smaller than this, in mm, are not followed.
const DETAIL: f64 = 0.2;
/// How many filaments a model with many colours is painted with at first.
pub const FEW_COLORS: usize = 4;

/// What was in a file.
pub enum Opened {
    Models(Models),
    /// To replace the one that is open. Its presets are still to be found; see [`rslicer_formats::threemf`].
    Project(Box<threemf::Project>),
    Gcode(Box<View>),
}

/// Objects to add to a plate.
pub struct Models {
    pub objects: Vec<Object>,
    pub colors: Option<Coloring>,
    /// What is not as it is in the file.
    pub problems: Vec<Problem>,
}

/// Models with more than one colour, before each colour has a filament.
pub struct Coloring {
    scene: Arc<Scene>,
    pub colors: Vec<Tint>,
    painted: Painted,
}

/// One colour of a model.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Tint {
    pub color: [u8; 3],
    /// Its number in the file, counted from zero.
    number: usize,
    /// The file has only the number. The colour is there to tell it from the others.
    is_made_up: bool,
}

impl Tint {
    /// The filament for exactly this colour, if there is one. Without a colour, it is the one with the same number.
    pub fn exact(&self, filaments: &[[u8; 3]]) -> Option<usize> {
        if self.is_made_up {
            return (self.number < filaments.len()).then_some(self.number);
        }
        filaments.iter().position(|color| *color == self.color)
    }
}

/// What says where the colours are.
enum Painted {
    /// The filament numbers in the objects.
    Numbers,
    Surfaces(Palette),
}

/// G-code of unknown origin, with what it says about the printer it is for.
pub struct View {
    pub sliced: Sliced,
    pub volume: Option<BuildVolume>,
    pub colors: Vec<[u8; 3]>,
    /// The file it is one of several plates of.
    pub package: Option<Sheaf>,
}

/// A file with the G-code of plates.
#[derive(Clone)]
pub struct Sheaf {
    package: Arc<Package>,
    /// Numbers of the plates with G-code, counted from one.
    pub plates: Arc<[usize]>,
    pub plate: usize,
}

pub fn is_gcode(path: &Path) -> bool {
    let extension = path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    GCODE.contains(&extension.as_str())
}

/// Endings of files with outlines, which become solid.
pub const DRAWINGS: [&str; 2] = ["svg", "svgz"];

/// Endings of files that can be opened.
pub fn extensions() -> Vec<&'static str> {
    Format::EXTENSIONS.iter().map(|(extension, _)| *extension).collect()
}

/// Fails once the job was cancelled.
struct Stoppable<'a, R> {
    source: R,
    ctx: &'a JobCtx,
}

impl<R: io::Read> io::Read for Stoppable<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.ctx.check().map_err(io::Error::other)?;
        self.source.read(buffer)
    }
}

/// Projects of other programs, which have no plates, are taken as models. With `only_models` all are.
pub(super) fn open(
    path: &Path,
    only_models: bool,
    step: StepOptions,
    ctx: &JobCtx,
) -> Result<Opened, EngineError> {
    if is_gcode(path) {
        ctx.progress(0.1, "Reading");
        let file = GcodeFile::open_through(path, |file| Stoppable { source: file, ctx });
        ctx.check()?;
        let file = file.map_err(|source| EngineError::Read { path: path.into(), source })?;
        return view(file, None, ctx).map(|v| Opened::Gcode(Box::new(v)));
    }
    let cancelled = || ctx.check().is_err();
    let progress = |done: f32| ctx.progress(done * 0.8, "Reading");
    let monitor = Monitor { cancelled: Some(&cancelled), progress: Some(&progress) };
    if Format::of(path) == Some(Format::ThreeMf) {
        let failed = |error| failed(path, error, false);
        let package = Package::open(path).map_err(failed)?;
        let name = path.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
        let is_for_printers = name.ends_with(".gcode.3mf") && !only_models;
        if is_for_printers && let Some(sheaf) = Sheaf::of(&package) {
            return sheaf.view(ctx).map(|v| Opened::Gcode(Box::new(v)));
        }
        let project = package.project(threemf::Options { bed: None, monitor }).map_err(failed)?;
        // Files without models are for printers whatever their name.
        if project.document.objects.is_empty()
            && let Some(sheaf) = Sheaf::of(&package)
        {
            return sheaf.view(ctx).map(|v| Opened::Gcode(Box::new(v)));
        }
        let has_settings = project.presets.is_some() || !project.config.is_empty();
        // Without settings it is meant to be printed with those in use, and nothing says where its objects should be.
        // Orca: Plater.cpp::Plater::priv::load_files
        if has_settings && project.program.has_plates() && !only_models {
            return Ok(Opened::Project(Box::new(project)));
        }
        return Ok(Opened::Models(models_of(project)));
    }
    let contents = read(path, Options { monitor, step, ..Options::default() });
    match contents.map_err(|e| failed(path, e, false))? {
        Contents::Project(project) => Ok(Opened::Models(models_of(*project))),
        Contents::Scene(Scene { objects, surfaces, problems }) if surfaces.is_empty() => {
            Ok(Opened::Models(Models { objects, colors: None, problems }))
        }
        Contents::Scene(mut scene) => {
            let problems = std::mem::take(&mut scene.problems);
            let objects = scene.objects.clone();
            ctx.progress(0.7, "Finding its colors");
            let coloring =
                Coloring::find(Arc::new(scene), FEW_COLORS, ctx).map_err(|e| failed(path, e, false))?;
            Ok(Opened::Models(Models { problems, ..coloring.settle(objects) }))
        }
    }
}

/// The models of a project, without what refers to another printer.
fn models_of(project: threemf::Project) -> Models {
    let threemf::Project { document, config, program, mut colors, problems, .. } = project;
    let is_ours = matches!(program, Program::Orca(_) | Program::Bambu(_));
    let mut objects = Vec::new();
    let mut used = std::collections::BTreeSet::new();
    for object in document.objects.iter() {
        let mut object = (**object).clone();
        let slot = object.filament();
        if !is_ours {
            object.settings = Default::default();
            object.set_filament(slot);
        }
        for part in object.parts.iter().filter(|p| p.is_solid()) {
            used.insert(object.filament_of(part));
            used.extend(part.paint.color.states().filter(|s| *s > 0).map(|s| s as usize - 1));
        }
        objects.push(object);
    }
    if is_ours {
        let count = used.last().map_or(0, |last| last + 1);
        let known = config.get(keys::PROJECT_FILAMENT_COLORS).unwrap_or_default();
        colors = known.iter().take(count).map_while(|color| Color::parse(color)).collect();
    }
    let tints = used.iter().map(|&number| {
        let color = colors.get(number).map(|Color([r, g, b, _])| [*r, *g, *b]);
        Tint {
            color: color.unwrap_or(FILAMENT_COLORS[number % FILAMENT_COLORS.len()]),
            number,
            is_made_up: color.is_none(),
        }
    });
    let coloring = Coloring {
        colors: tints.collect(),
        scene: Arc::new(Scene { objects: objects.clone(), ..Scene::default() }),
        painted: Painted::Numbers,
    };
    Models { problems, ..coloring.settle(objects) }
}

impl Coloring {
    /// Finds colours for models whose surfaces have any, `most` at the most.
    fn find(scene: Arc<Scene>, most: usize, ctx: &JobCtx) -> Result<Self, FormatError> {
        let cancelled = || ctx.check().is_err();
        let monitor = Monitor { cancelled: Some(&cancelled), progress: None };
        let palette = scene.palette(most, DETAIL, monitor)?;
        let tints = palette.colors.iter().enumerate();
        let colors = tints
            .map(|(number, c)| Tint { color: [c.0[0], c.0[1], c.0[2]], number, is_made_up: false })
            .collect();
        Ok(Self { scene, colors, painted: Painted::Surfaces(palette) })
    }

    /// A single colour is no reason to ask anything.
    fn settle(self, mut objects: Vec<Object>) -> Models {
        if self.colors.len() > 1 {
            return Models { objects, colors: Some(self), problems: Vec::new() };
        }
        for object in &mut objects {
            object.set_filament(0);
            object.parts.edit_where(|p| p.filament().is_some(), |p| p.set_filament(None));
            object.parts.edit_where(|p| !p.paint.color.is_empty(), |p| p.paint.color = Default::default());
        }
        Models { objects, colors: None, problems: Vec::new() }
    }

    /// Whether there can be more or fewer colours.
    pub fn can_vary(&self) -> bool {
        matches!(self.painted, Painted::Surfaces(_))
    }

    /// The same models with another number of colours.
    pub fn with_colors(&self, most: usize, ctx: &JobCtx) -> Result<Self, EngineError> {
        Self::find(self.scene.clone(), most, ctx).map_err(|e| failed(Path::new("the model"), e, false))
    }

    /// The most similar of some filaments for each colour.
    pub fn nearest(&self, filaments: &[[u8; 3]]) -> Vec<usize> {
        let nearest = |tint: &Tint| {
            if tint.is_made_up {
                return tint.exact(filaments).unwrap_or(0);
            }
            let color = Lab::new(tint.color);
            let distances = filaments.iter().map(|f| color.distance(&Lab::new(*f))).enumerate();
            distances.min_by(|a, b| a.1.total_cmp(&b.1)).map_or(0, |(slot, _)| slot)
        };
        self.colors.iter().map(nearest).collect()
    }

    /// The objects with a filament slot for each colour.
    pub fn apply(&self, slots: &[usize]) -> Vec<Object> {
        let mut scene = Scene::clone(&self.scene);
        if let Painted::Surfaces(palette) = &self.painted {
            palette.apply(&mut scene, slots);
            return scene.objects;
        }
        let map: BTreeMap<usize, usize> =
            self.colors.iter().map(|t| t.number).zip(slots.iter().copied()).collect();
        let slot = |number: usize| map.get(&number).copied().unwrap_or(0);
        for object in &mut scene.objects {
            // So that those without a filament follow the first one.
            object.set_filament(object.filament());
            change_filaments(object, slot);
        }
        scene.objects
    }
}

impl Sheaf {
    fn of(package: &Package) -> Option<Self> {
        let mut plates: Vec<usize> = match package.sliced() {
            Ok(sliced) => sliced.iter().map(|s| s.plate).collect(),
            Err(error) => {
                tracing::warn!(%error, "the plates of the file are not described");
                Vec::new()
            }
        };
        if plates.is_empty() {
            plates = (1..=99).collect();
        }
        plates.retain(|plate| package.gcode(*plate).is_some());
        let plate = *plates.first()?;
        Some(Self { package: Arc::new(package.clone()), plates: plates.into(), plate })
    }

    pub fn with_plate(self, plate: usize) -> Self {
        Self { plate, ..self }
    }

    pub fn view(self, ctx: &JobCtx) -> Result<View, EngineError> {
        ctx.progress(0.1, "Reading");
        if self.package.gcode(self.plate).is_none() {
            return Err(EngineError::Other(format!("There is no G-code for plate {}", self.plate)));
        }
        let missing = || io::Error::from(io::ErrorKind::NotFound);
        let open = || self.package.gcode(self.plate).ok_or_else(missing);
        let file = GcodeFile::from_stream(|| Ok(Stoppable { source: open()?, ctx }));
        ctx.check()?;
        let file =
            file.map_err(|e| EngineError::Other(format!("The G-code in this file cannot be shown: {e}")))?;
        view(file, Some(self), ctx)
    }
}

fn view(file: GcodeFile, package: Option<Sheaf>, ctx: &JobCtx) -> Result<View, EngineError> {
    ctx.check()?;
    let settings = file.probe.config.clone();
    ctx.progress(0.5, "Estimating the time");
    let viewed = Viewed::new(file);
    ctx.check()?;
    ctx.progress(0.7, "Preview");
    let sliced = slice::view(viewed, ctx)?;
    let volume = settings.as_ref().map(BuildVolume::of).filter(|v| v.size().min_element() > 0.0);
    let colors = settings.iter().flat_map(|s| {
        use rslicer_config::{Lookup, keys};
        let colors = s.get_or_default(keys::PROJECT_FILAMENT_COLORS);
        let parse = |text: &std::sync::Arc<str>| {
            let Color([r, g, b, _]) = Color::parse(text).unwrap_or(Color::rgb(128, 128, 128));
            [r, g, b]
        };
        colors.iter().map(parse).collect::<Vec<_>>()
    });
    Ok(View { sliced, volume, colors: colors.collect(), package })
}

/// What other programs want to know about the presets. Files have it so that OrcaSlicer opens them with the right ones, and
/// printers of Bambu Lab so that they recognize themselves and their spools.
pub(super) fn described(document: &Document, presets: &Resolved) -> Described {
    let (Some(setup), Some(composition)) = (&document.setup, &presets.composition) else {
        return Described::default();
    };
    rslicer_orca::describe::describe(&presets.libraries, setup, composition).unwrap_or_else(|error| {
        tracing::warn!(%error, "other programs will not know the presets of this project");
        Described::default()
    })
}

/// Writes a project so that a failure leaves the old file as it was.
pub(super) fn save(
    document: &Document,
    presets: &Resolved,
    addresses: &BTreeMap<LibraryId, String>,
    path: &Path,
    ctx: &JobCtx,
) -> Result<(), EngineError> {
    let cancelled = || ctx.check().is_err();
    let progress = |done: f32| ctx.progress(done, "Writing");
    let carried = Carried::of(document, &presets.libraries, addresses);
    let mut export = Export::new(document, Some(&presets.config));
    export.presets = carried.as_ref();
    let Described { options, presets } = described(document, presets);
    let kind = |kind| match kind {
        Kind::Printer => PresetKind::Printer,
        Kind::Process => PresetKind::Process,
        Kind::Filament => PresetKind::Filament,
    };
    let embedded = |(one, json): (Kind, String)| EmbeddedPreset { kind: kind(one), json: json.into() };
    export.foreign = Foreign { options, presets: presets.into_iter().map(embedded).collect() };
    export.monitor = Monitor { cancelled: Some(&cancelled), progress: Some(&progress) };
    export.save(path).map_err(|e| failed(path, e, true))
}

pub(crate) fn failed(path: &Path, error: FormatError, writing: bool) -> EngineError {
    let path = path.to_owned();
    match error {
        FormatError::Cancelled => super::Cancelled.into(),
        FormatError::Io(source) if writing => EngineError::Write { path, source },
        FormatError::Io(source) => EngineError::Read { path, source },
        error => EngineError::Format { path, reason: error.to_string() },
    }
}
