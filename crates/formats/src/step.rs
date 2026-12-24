//! Makes a tree of solids of what `rslicer-step` reads.

use std::sync::Arc;

use rslicer_mesh::{Mesh, Monitor};
use rslicer_model::Color;
use rslicer_step::{Model, Node, Quality, Step, StepError};

use crate::error::{FormatError, Result};
use crate::scene::{Body, Group, Looks, Material};

/// For [`Options::step`](crate::Options::step): reads a STEP file as finely as the reference does unless told otherwise, with
/// one body for each product. Problems are only logged. Use `rslicer_step` and [`step_tree`] for a choice, and to show them.
// Orca: STEP.cpp::Step::mesh
pub fn read_step(data: &[u8], monitor: Monitor) -> Result<Group> {
    let model = Step::open(data, monitor)?.mesh(&Quality::default(), monitor)?;
    step_tree(&model, false)
}

/// Arranges the solids of a STEP file. Those of one product become one body unless they are `split`.
pub fn step_tree(model: &Model, split: bool) -> Result<Group> {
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
