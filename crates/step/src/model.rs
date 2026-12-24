//! Files as a whole.

use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, PoisonError};

use rayon::prelude::*;
use rslicer_geometry::glam::DAffine3;
use rslicer_mesh::{Mesh, Monitor};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::body::{self, Meshed};
use crate::brep::Reader;
use crate::budget::Budget;
use crate::decode::Decoder;
use crate::divide::Quality;
use crate::error::{Problem, StepError, What};
use crate::looks;
use crate::p21::{File, Id, Kind};
use crate::tessellated::Triangles;
use crate::tree::{self, Place, Shape, Tree};

/// Red, green and blue.
pub type Color = [u8; 3];

/// A file that has been read as far as its structure. [`Step::mesh`] can be called again for another quality.
pub struct Step<'a> {
    file: File<'a>,
    tree: Tree,
    colors: FxHashMap<Id, Color>,
}

/// The triangles of a file.
#[derive(Debug)]
pub struct Model {
    pub parts: Vec<Part>,
    /// Where the parts are. A part can be in many places.
    pub roots: Vec<Node>,
    /// Everything that could not be read, or only roughly.
    pub problems: Vec<Problem>,
}

/// A product, in mm.
#[derive(Debug)]
pub struct Part {
    pub name: String,
    pub bodies: Vec<Body>,
}

#[derive(Clone, Debug)]
pub struct Body {
    pub mesh: Arc<Mesh>,
    /// Surfaces that are not part of a solid can be open.
    pub is_solid: bool,
    /// Nothing for faces that do not have one.
    pub colors: Vec<Option<Color>>,
    /// The colour of each triangle. Empty if all have the first one.
    pub color_of: Vec<u32>,
}

/// A place in an assembly.
#[derive(Clone, Debug)]
pub struct Node {
    pub name: String,
    /// To the node around it.
    pub transform: DAffine3,
    /// Index in [`Model::parts`].
    pub part: Option<u32>,
    pub nodes: Vec<Node>,
}

impl<'a> Step<'a> {
    /// Finds out what is in a file.
    pub fn open(data: &'a [u8], monitor: Monitor) -> Result<Self, StepError> {
        let file = File::open(data, &|| Ok(monitor.check()?))?;
        tracing::debug!(instances = file.len(), damaged = file.damaged, "opened");
        let budget = Budget::default();
        let mut tree = tree::read(&file, &budget.share())?;
        let elsewhere = other_files(&file);
        if tree.items.is_empty() && !elsewhere.is_empty() {
            let mut names: Vec<String> = elsewhere.into_iter().map(|(_, name)| name).take(5).collect();
            names.dedup();
            return Err(StepError::Elsewhere(names.join(", ")));
        }
        tree.problems.extend(elsewhere.into_iter().map(|(id, name)| What::Elsewhere(name).at(id)));
        if tree.items.is_empty() && tree.problems.is_empty() {
            return Err(StepError::Empty);
        }
        let colors = looks::read(&file);
        Ok(Self { file, tree, colors })
    }

    /// Turns all shapes into triangles.
    pub fn mesh(&self, quality: &Quality, monitor: Monitor) -> Result<Model, StepError> {
        if !(quality.deflection > 0.0 && quality.angle > 0.0) || !quality.deflection.is_finite() {
            return Err(StepError::BadQuality);
        }
        let quality = Quality { angle: quality.angle.min(1.5), ..*quality };
        let budget = Budget::default();
        let all: Vec<(usize, Shape)> = self
            .tree
            .items
            .iter()
            .enumerate()
            .flat_map(|(index, item)| item.shapes.iter().map(move |shape| (index, *shape)))
            .collect();
        let done = AtomicUsize::new(0);
        let seen = Mutex::new(FxHashSet::default());
        let meshed: Vec<(usize, Shape, Meshed)> = all
            .par_iter()
            .map(|(item, shape)| {
                monitor.check()?;
                let meshed = self.shape(*shape, quality, &budget, &seen, monitor)?;
                if let Some(progress) = monitor.progress {
                    progress((done.fetch_add(1, Relaxed) + 1) as f32 / all.len() as f32);
                }
                Ok((*item, *shape, meshed))
            })
            .collect::<Result<_, StepError>>()?;
        budget.finish()?;

        let named = self.tree.items.iter().map(|item| Part { name: item.name.clone(), bodies: Vec::new() });
        let mut parts: Vec<Part> = named.collect();
        let mut problems = self.tree.problems.clone();
        for (item, shape, meshed) in meshed {
            let Meshed { mesh, face_of, problems: more } = meshed;
            problems.extend(more.into_iter().map(|p| Problem { part: Some(item as u32), ..p }));
            let Some(mesh) = mesh else { continue };
            let (colors, color_of) = self.colors(shape, &face_of);
            let is_solid = is_solid(shape.kind);
            parts[item].bodies.push(Body { mesh, is_solid, colors, color_of });
        }
        problems.extend(self.unread(&seen.into_inner().unwrap_or_else(PoisonError::into_inner)));
        for problem in &problems {
            tracing::warn!("{problem}");
        }
        let roots = self.tree.roots.iter().map(node).collect();
        Ok(Model { parts, roots, problems })
    }

    fn shape(
        &self,
        shape: Shape,
        quality: Quality,
        budget: &Budget,
        seen: &Mutex<FxHashSet<Id>>,
        monitor: Monitor,
    ) -> Result<Meshed, StepError> {
        let [length, angle] = shape.units;
        if tree::is_tessellated(shape.kind) {
            let mut triangles = Triangles::default();
            triangles.add(&self.file, shape.id, length, budget)?;
            return body::of_triangles(triangles, shape.id, is_solid(shape.kind), monitor);
        }
        let share = budget.share();
        let mut reader = Reader::new(Decoder { file: &self.file, length, angle, share: &share });
        let ids = if shape.kind == Kind::GeometricSet {
            let ids = self.file.args(shape.id).and_then(|args| args.get(1).references());
            let is_surface = |id: &Id| self.file.kind(*id).is_ok_and(tree::is_surface);
            ids.map(|ids| ids.into_iter().filter(is_surface).collect())
        } else {
            Ok(vec![shape.id])
        };
        let mut problems = Vec::new();
        budget.work(1)?;
        match ids {
            Ok(ids) => problems.extend(ids.into_iter().filter_map(|id| reader.add(id).err())),
            Err(problem) => problems.push(problem),
        }
        let mut brep = reader.finish();
        brep.problems.extend(problems);
        seen.lock().unwrap_or_else(PoisonError::into_inner).extend(std::mem::take(&mut brep.seen));
        body::mesh(brep, shape.id, is_solid(shape.kind), quality, budget, monitor)
    }

    /// Whatever the reason, no face may go missing without a word.
    fn unread(&self, seen: &FxHashSet<Id>) -> Option<Problem> {
        let faces = [Kind::AdvancedFace, Kind::FaceSurface].into_iter().flat_map(|k| self.file.of_kind(k));
        let mut lost = faces.filter(|id| !seen.contains(id));
        let first = lost.next()?;
        Some(What::Unread(1 + lost.count()).at(first))
    }

    /// Colours of faces come before those of the body, and these before that of the whole representation.
    fn colors(&self, shape: Shape, face_of: &[Id]) -> (Vec<Option<Color>>, Vec<u32>) {
        let own = self.colors.get(&shape.id).or(self.colors.get(&shape.of)).copied();
        let mut colors: Vec<Option<Color>> = Vec::new();
        let mut color_of = Vec::with_capacity(face_of.len());
        for faces in face_of.chunk_by(|a, b| a == b) {
            let color = self.colors.get(&faces[0]).copied().or(own);
            let index = colors.iter().position(|c| *c == color).unwrap_or_else(|| {
                colors.push(color);
                colors.len() - 1
            });
            color_of.resize(color_of.len() + faces.len(), index as u32);
        }
        if colors.len() < 2 {
            color_of = Vec::new();
        }
        (colors, color_of)
    }
}

/// Files that are also STEP files.
fn other_files(file: &File) -> Vec<(Id, String)> {
    let named =
        file.of_kind(Kind::DocumentFile).filter_map(|id| Some((id, file.args(id).ok()?.get(0).text())));
    let is_step = |name: &str| {
        let name = name.to_lowercase();
        [".step", ".stp", ".p21"].iter().any(|end| name.ends_with(end))
    };
    named.filter(|(_, name)| is_step(name)).collect()
}

fn is_solid(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::ManifoldSolidBrep
            | Kind::BrepWithVoids
            | Kind::FacetedBrep
            | Kind::Complex
            | Kind::TessellatedSolid
    )
}

fn node(place: &Place) -> Node {
    Node {
        name: place.name.clone(),
        transform: place.transform,
        part: place.item,
        nodes: place.inner.iter().map(node).collect(),
    }
}
