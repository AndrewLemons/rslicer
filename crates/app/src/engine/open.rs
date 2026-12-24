//! Files: models, projects and G-code.

use std::path::Path;

use rslicer_formats::threemf::{Export, Program};
use rslicer_formats::{Contents, Format, FormatError, Options, read};
use rslicer_gcode::GcodeFile;
use rslicer_mesh::Monitor;
use rslicer_model::{BuildVolume, Color, Object};

use super::gcode::Viewed;
use super::{EngineError, JobCtx, Sliced, slice};
use crate::state::project::Project;

/// Endings of files with G-code, which is shown and cannot be changed.
pub const GCODE: [&str; 5] = ["gcode", "gco", "g", "ngc", "nc"];

/// What was in a file.
pub enum Opened {
    Models(Vec<Object>),
    /// To replace the one that is open. Its settings are still in one piece; see [`rslicer_formats::threemf`].
    Project(Box<rslicer_formats::threemf::Project>),
    Gcode(Box<View>),
}

/// G-code of unknown origin, with what it says about the printer it is for.
pub struct View {
    pub sliced: Sliced,
    pub volume: Option<BuildVolume>,
    pub colors: Vec<[u8; 3]>,
}

pub fn is_gcode(path: &Path) -> bool {
    let extension = path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    GCODE.contains(&extension.as_str())
}

/// Endings of files that can be opened. STEP waits for a crate that reads it.
pub fn extensions() -> Vec<&'static str> {
    Format::EXTENSIONS.iter().filter(|(_, format)| *format != Format::Step).map(|(e, _)| *e).collect()
}

/// Projects of other programs, which have no plates, are taken as models. With `only_models` all are.
pub(super) fn open(path: &Path, only_models: bool, ctx: &JobCtx) -> Result<Opened, EngineError> {
    if is_gcode(path) {
        return view(path, ctx).map(|v| Opened::Gcode(Box::new(v)));
    }
    let cancelled = || ctx.check().is_err();
    let progress = |done: f32| ctx.progress(done * 0.8, "Reading");
    let monitor = Monitor { cancelled: Some(&cancelled), progress: Some(&progress) };
    let contents =
        read(path, Options { monitor, ..Options::default() }).map_err(|e| failed(path, e, false))?;
    match contents {
        Contents::Project(project) if project.program.has_plates() && !only_models => {
            Ok(Opened::Project(project))
        }
        Contents::Project(project) => {
            let mut objects = Vec::new();
            for object in project.document.objects.iter() {
                let mut object = (**object).clone();
                // Settings and painting refer to another printer and its filaments. Placement stays relative.
                if !matches!(project.program, Program::Orca(_) | Program::Bambu(_)) {
                    object.settings = Default::default();
                }
                objects.push(object);
            }
            Ok(Opened::Models(objects))
        }
        Contents::Scene(scene) => Ok(Opened::Models(scene.objects)),
    }
}

fn view(path: &Path, ctx: &JobCtx) -> Result<View, EngineError> {
    ctx.progress(0.1, "Reading");
    let file = GcodeFile::open(path).map_err(|source| EngineError::Read { path: path.into(), source })?;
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
        let colors = s.get_or_default(keys::FILAMENT_COLOUR);
        let parse = |text: &std::sync::Arc<str>| {
            let Color([r, g, b, _]) = Color::parse(text).unwrap_or(Color::rgb(128, 128, 128));
            [r, g, b]
        };
        colors.iter().map(parse).collect::<Vec<_>>()
    });
    Ok(View { sliced, volume, colors: colors.collect() })
}

/// Writes a project so that a failure leaves the old file as it was.
pub(super) fn save(project: &Project, path: &Path, ctx: &JobCtx) -> Result<(), EngineError> {
    let config = project.presets.full_config();
    let cancelled = || ctx.check().is_err();
    let progress = |done: f32| ctx.progress(done, "Writing");
    let mut export = Export::new(&project.document, Some(&config));
    export.monitor = Monitor { cancelled: Some(&cancelled), progress: Some(&progress) };
    export.save(path).map_err(|e| failed(path, e, true))
}

fn failed(path: &Path, error: FormatError, writing: bool) -> EngineError {
    let path = path.to_owned();
    match error {
        FormatError::Cancelled => super::Cancelled.into(),
        FormatError::Io(source) if writing => EngineError::Write { path, source },
        FormatError::Io(source) => EngineError::Read { path, source },
        error => EngineError::Format { path, reason: error.to_string() },
    }
}
