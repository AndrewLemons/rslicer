//! Reads model files.

use std::path::Path;

use anyhow::{Context, Result, anyhow};
use rslicer_formats::threemf::{Package, Project};
use rslicer_formats::{Contents, Format, FormatError, Options, Problem, ProblemKind, Scene, StepOptions};
use rslicer_model::{Color, edit};
use serde_json::{Value, json};

use crate::{guard, hinted, warn};

/// How to read models.
#[derive(clap::Args)]
pub struct Reading {
    /// How far the triangles of STEP files may be from the exact shape, in mm.
    #[arg(long, value_name = "MM", default_value_t = StepOptions::default().deflection, value_parser = positive)]
    step_deflection: f64,
    /// How much neighbouring triangles of STEP files may turn, in radians.
    #[arg(long, value_name = "RADIANS", default_value_t = StepOptions::default().angle, value_parser = positive)]
    step_angle: f64,
    /// Make a part of each solid in STEP files, instead of each product.
    #[arg(long)]
    step_split: bool,
    /// Close gaps in models. Has no effect on projects.
    #[arg(long)]
    repair: bool,
}

fn positive(text: &str) -> Result<f64, String> {
    text.parse().ok().filter(|n: &f64| *n > 0.0 && n.is_finite()).ok_or("expected a number above 0".into())
}

/// Objects that are not on plates yet.
pub struct Models {
    pub scene: Scene,
    /// The colours that the filaments of the objects stand for, if the file says so instead of having surfaces.
    pub numbered: Vec<Color>,
}

impl From<Project> for Models {
    fn from(project: Project) -> Self {
        let objects = project.document.objects.iter().map(|object| (**object).clone()).collect();
        let scene = Scene { objects, problems: project.problems, ..Scene::default() };
        Self { scene, numbered: project.colors }
    }
}

/// What a file holds.
pub enum Model {
    /// A project with plates, on which its objects have their places.
    Project(Box<Project>),
    /// Everything else. See [`tell`] for its problems.
    Objects(Models),
}

const GCODE_HINT: &str = "it is ready to print. `rslicer gcode info` shows what is in it";

pub fn is_gcode(path: &Path) -> bool {
    let known = ["gcode", "gco", "g", "ngc", "nc"];
    path.extension().is_some_and(|e| known.iter().any(|known| e.eq_ignore_ascii_case(known)))
}

pub fn read(path: &Path, reading: &Reading) -> Result<Model> {
    let step = StepOptions {
        deflection: reading.step_deflection,
        angle: reading.step_angle,
        split: reading.step_split,
    };
    let options = Options { step, monitor: guard::monitor(), ..Options::default() };
    let contents = match rslicer_formats::read(path, options) {
        Err(error @ FormatError::Unsupported(_)) if Format::of(path).is_none() => {
            let hint = if is_gcode(path) {
                GCODE_HINT.to_owned()
            } else {
                let known: Vec<_> =
                    Format::EXTENSIONS.iter().map(|(extension, _)| format!(".{extension}")).collect();
                format!("these can be read: {}", known.join(", "))
            };
            return Err(hinted(anyhow::Error::from(error).context(path.display().to_string()), hint));
        }
        contents => contents.with_context(|| path.display().to_string())?,
    };
    if let Contents::Project(project) = &contents
        && project.document.objects.is_empty()
        && !Package::open(path)?.gcode_plates().is_empty()
    {
        let error = anyhow!("{}: the file holds finished G-code and no models", path.display());
        return Err(hinted(error, GCODE_HINT));
    }
    Ok(match contents {
        Contents::Project(project) if project.program.has_plates() => Model::Project(project),
        Contents::Project(project) => Model::Objects((*project).into()),
        Contents::Scene(mut scene) => {
            if reading.repair && scene.problems.iter().any(|p| p.kind == ProblemKind::Open) {
                for object in &mut scene.objects {
                    let repaired = edit::repair(object, guard::monitor());
                    if let Some((closed, _)) =
                        repaired.with_context(|| format!("cannot repair {}", object.name))?
                    {
                        *object = closed;
                    }
                }
                scene.find_gaps();
            }
            Model::Objects(Models { scene, numbered: Vec::new() })
        }
    })
}

/// How many details are printed for each problem.
const DETAILS: usize = 3;

/// Prints what is wrong with a file.
pub fn tell(path: &Path, problems: &[Problem]) {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    for problem in problems {
        warn(&format!("{name}: {problem}"));
        for detail in problem.details.iter().take(DETAILS) {
            eprintln!("    {}", crate::visible(&detail.to_string()));
        }
        if problem.details.len() > DETAILS {
            eprintln!("    and more like these");
        }
    }
    if problems.iter().any(|p| p.kind == ProblemKind::Open) {
        eprintln!("    --repair closes gaps");
    }
}

pub fn describe(problem: &Problem) -> Value {
    json!({
        "kind": format!("{:?}", problem.kind).to_lowercase(),
        "part": problem.part,
        "text": problem.text,
        "details": problem.details,
    })
}
