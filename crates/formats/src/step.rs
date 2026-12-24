//! Makes a scene of what `rslicer-step` reads.

use std::collections::BTreeMap;
use std::sync::Arc;

use rslicer_config::names::clean_name;
use rslicer_mesh::{Mesh, Monitor};
use rslicer_model::Color;
use rslicer_step::{Model, Node, Quality, Step, StepError, What};

use crate::error::{FormatError, Result};
use crate::scene::{Body, DETAILS, Group, Looks, Material, Problem, ProblemKind, Scene};

/// How to turn a STEP file into triangles. The defaults are those of the reference.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StepOptions {
    /// How far triangles may be from the exact shape, in mm. The reference offers 0.001 to 0.1.
    pub deflection: f64,
    /// How much neighbouring triangles may turn, in radians. The reference offers 0.01 to 1.
    pub angle: f64,
    /// Makes a part of each solid instead of each product.
    pub split: bool,
}

impl Default for StepOptions {
    // Orca: AppConfig.cpp::set_defaults
    fn default() -> Self {
        let Quality { deflection, angle } = Quality::default();
        Self { deflection, angle, split: false }
    }
}

// Orca: STEP.cpp::Step::mesh
pub(crate) fn read(data: &[u8], name: &str, options: &StepOptions, monitor: Monitor) -> Result<Scene> {
    let quality = Quality { deflection: options.deflection, angle: options.angle };
    let model = Step::open(data, monitor)?.mesh(&quality, monitor)?;
    let problems = problems(&model);
    if model.parts.iter().all(|part| part.bodies.is_empty()) {
        // Says why instead of only that there is nothing.
        if let Some(problem) = problems.first() {
            let details = problem.details.first().map(|d| format!(" ({d})")).unwrap_or_default();
            return Err(FormatError::damaged("", format!("{problem}{details}")));
        }
    }
    let mut scene = Scene::of_tree(name, &tree(&model, options.split)?)?;
    scene.problems = problems;
    Ok(scene)
}

/// One problem in plain words for all of the same kind in a part.
fn problems(model: &Model) -> Vec<Problem> {
    let mut groups: BTreeMap<(Option<u32>, Kind), Vec<&rslicer_step::Problem>> = BTreeMap::new();
    // Gaps are found in files of all formats alike.
    for problem in model.problems.iter().filter(|problem| problem.what != What::Open) {
        groups.entry((problem.part, Kind::of(&problem.what))).or_default().push(problem);
    }
    let problems = groups.into_iter().map(|((part, kind), all)| Problem {
        kind: kind.severity(),
        part: part
            .and_then(|part| model.parts.get(part as usize))
            .map_or(String::new(), |p| clean_name(&p.name)),
        text: kind.text(&all),
        details: all.iter().take(DETAILS).map(ToString::to_string).collect(),
    });
    problems.collect()
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Lost,
    Unsupported,
    Elsewhere,
    Unread,
    Crossed,
    OffSurface,
    Closed,
    Coarse,
}

impl Kind {
    fn of(what: &What) -> Self {
        match what {
            What::Unsupported(_) => Self::Unsupported,
            What::Elsewhere(_) => Self::Elsewhere,
            What::Unread(_) => Self::Unread,
            What::Crossed => Self::Crossed,
            What::OffSurface(_) => Self::OffSurface,
            What::Closed => Self::Closed,
            What::Coarse => Self::Coarse,
            _ => Self::Lost,
        }
    }

    fn severity(self) -> ProblemKind {
        match self {
            Self::Lost | Self::Unsupported | Self::Elsewhere | Self::Unread => ProblemKind::Missing,
            Self::Crossed | Self::OffSurface | Self::Closed => ProblemKind::Doubtful,
            Self::Coarse => ProblemKind::Coarse,
        }
    }

    fn text(self, all: &[&rslicer_step::Problem]) -> String {
        let count = |one: &str, many: &str| match all.len() {
            1 => format!("1 {one}"),
            n => format!("{n} {many}"),
        };
        match self {
            Self::Lost => {
                format!(
                    "{} could not be read, so something is missing",
                    count("face or shape", "faces or shapes")
                )
            }
            Self::Unsupported => {
                let shapes = count("shape is of a kind", "shapes are of kinds");
                format!("{shapes} that cannot be read yet, so something is missing")
            }
            Self::Elsewhere => {
                let mut names: Vec<&str> = all
                    .iter()
                    .filter_map(
                        |p| if let What::Elsewhere(name) = &p.what { Some(name.as_str()) } else { None },
                    )
                    .collect();
                names.sort_unstable();
                names.dedup();
                let more = if names.len() > 5 { " and others" } else { "" };
                names.truncate(5);
                format!(
                    "some parts are in other files, which have to be opened too: {}{more}",
                    names.join(", ")
                )
            }
            Self::Unread => {
                let count: usize = all.iter().map(|p| if let What::Unread(n) = p.what { n } else { 0 }).sum();
                let faces = if count == 1 { "1 face does".into() } else { format!("{count} faces do") };
                format!("{faces} not belong to any solid that could be read, and had to be left out")
            }
            Self::Crossed => {
                let faces = count(
                    "face has an outline that crosses itself",
                    "faces have outlines that cross themselves",
                );
                format!("{faces}, so the shape can be wrong there")
            }
            Self::OffSurface => {
                let off = all.iter().map(|p| if let What::OffSurface(mm) = p.what { mm } else { 0.0 });
                let faces = count("face does", "faces do");
                format!(
                    "{faces} not fit its edges in the file, by up to {:.2} mm, so the shape can be off by as much",
                    off.fold(0.0, f64::max)
                )
            }
            Self::Closed => "the solid had gaps, which were closed, so the shape can be wrong there".into(),
            Self::Coarse => {
                format!("{} too large to be as fine as asked for", count("face is", "faces are"))
            }
        }
    }
}

/// Arranges the solids of a STEP file. Those of one product become one body unless they are `split`.
fn tree(model: &Model, split: bool) -> Result<Group> {
    let parts = model.parts.iter().map(|part| {
        if !split {
            return Ok(merged(&part.bodies)?.into_iter().collect());
        }
        let (mut solids, mut shells) = (0, 0);
        let bodies = part.bodies.iter().map(|body| {
            let (kind, count) = if body.is_solid { ("SOLID", &mut solids) } else { ("SHELL", &mut shells) };
            *count += 1;
            let name = format!("{}-{kind}-{count}", part.name);
            Body { name, mesh: body.mesh.clone().into(), looks: Arc::new(looks(&[body])) }
        });
        Ok(bodies.collect())
    });
    let parts: Vec<Vec<Body>> = parts.collect::<Result<_>>()?;
    Ok(Group { groups: model.roots.iter().map(|node| group(node, &parts)).collect(), ..Group::default() })
}

fn group(node: &Node, parts: &[Vec<Body>]) -> Group {
    Group {
        name: node.name.clone(),
        transform: node.transform,
        bodies: node.part.map_or(Vec::new(), |part| parts[part as usize].clone()),
        groups: node.nodes.iter().map(|node| group(node, parts)).collect(),
    }
}

fn merged(bodies: &[rslicer_step::Body]) -> Result<Option<Body>> {
    let mesh = match bodies {
        [] => return Ok(None),
        [body] => body.mesh.clone(),
        _ => Arc::new(Mesh::merged(bodies.iter().map(|body| &*body.mesh))?),
    };
    let looks = looks(&bodies.iter().collect::<Vec<_>>());
    Ok(Some(Body { name: String::new(), mesh: mesh.into(), looks: Arc::new(looks) }))
}

/// Colours of the triangles of bodies one after another.
fn looks(bodies: &[&rslicer_step::Body]) -> Looks {
    let mut colors: Vec<Color> = Vec::new();
    let mut material_of = Vec::new();
    for body in bodies {
        let own = body.colors.iter().map(|color| {
            let [r, g, b] = color.unwrap_or([255; 3]);
            let color = Color::rgb(r, g, b);
            colors.iter().position(|c| *c == color).unwrap_or_else(|| {
                colors.push(color);
                colors.len() - 1
            }) as u32
        });
        let own: Vec<u32> = own.collect();
        let count = material_of.len() + body.mesh.triangles().len();
        material_of.extend(body.color_of.iter().map(|color| own[*color as usize]));
        material_of.resize(count, own.first().copied().unwrap_or_default());
    }
    if colors.len() < 2 {
        material_of = Vec::new();
    }
    let materials = colors.into_iter().map(|color| Material { name: String::new(), color, image: None });
    Looks { materials: materials.collect(), material_of, ..Looks::default() }
}

impl From<StepError> for FormatError {
    fn from(error: StepError) -> Self {
        match error {
            StepError::Empty => Self::Empty,
            StepError::Cancelled => Self::Cancelled,
            StepError::Mesh(error) => Self::from(error),
            StepError::TooLarge(what) => Self::TooLarge(what.into()),
            error @ StepError::Elsewhere(_) => Self::Unsupported(error.to_string()),
            error => Self::damaged("", error.to_string()),
        }
    }
}
