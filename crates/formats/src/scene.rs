//! What files with models contain, before it becomes part of a project.

use std::fmt;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use image::RgbaImage;
use rayon::prelude::*;
use rslicer_config::names::clean_name;
use rslicer_geometry::glam::{DAffine3, Vec2, Vec3};
use rslicer_mesh::{Mesh, MeshBuilder};
use rslicer_model::{Color, Object, Origin, Part, SharedMesh};
use rustc_hash::{FxBuildHasher, FxHashMap};

use crate::error::{FormatError, Result};

/// Objects from a file. They are not on a plate yet; those of formats that place things have instances without one.
#[derive(Clone, Debug, Default)]
pub struct Scene {
    pub objects: Vec<Object>,
    /// The looks of parts that have colours. [`Scene::palette`] turns them into filaments.
    pub surfaces: Vec<Surface>,
    /// What is not as it is in the file, or as it should be for a print. Users have to be told.
    pub problems: Vec<Problem>,
}

/// How many details of a problem are kept.
pub(crate) const DETAILS: usize = 100;

pub(crate) const IMAGES_MISSING: &str = "Images are missing, damaged or too large, so colors are lost";

/// Something that users should know about a [`Scene`].
#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    pub kind: ProblemKind,
    /// The name of the part. Empty if it is about the whole file.
    pub part: String,
    /// A sentence in plain words, without the name of the part.
    pub text: String,
    /// The same more exactly, for people who know the format. Can be empty.
    pub details: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ProblemKind {
    /// Something in the file is missing from the scene.
    Missing,
    /// The shape can be wrong.
    Doubtful,
    /// The mesh has gaps. [`rslicer_model::edit::repair`] can close them.
    Open,
    /// The shape is right, but coarser than asked for.
    Coarse,
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.part.is_empty() { f.write_str(&self.text) } else { write!(f, "{}: {}", self.part, self.text) }
    }
}

/// Collects what is missing, with the same about several things in one problem.
#[derive(Default)]
pub(crate) struct Notes(pub Vec<Problem>);

impl Notes {
    /// `text` is a sentence for everyone, `detail` says what exactly it is about.
    pub fn missing(&mut self, text: &str, detail: impl Into<String>) {
        let index = self.0.iter().position(|problem| problem.text == text).unwrap_or_else(|| {
            self.0.push(Problem {
                kind: ProblemKind::Missing,
                part: String::new(),
                text: text.to_owned(),
                details: Vec::new(),
            });
            self.0.len() - 1
        });
        let (details, detail) = (&mut self.0[index].details, clean_name(&detail.into()));
        if details.len() < DETAILS && !detail.is_empty() {
            details.push(detail);
        }
    }
}

/// The colours of a part.
#[derive(Clone, Debug, Default)]
pub struct Surface {
    /// Index of the object in the scene, and of the part in the object.
    pub object: usize,
    pub part: usize,
    pub looks: Arc<Looks>,
}

/// The colours of the triangles of a mesh.
#[derive(Clone, Debug, Default)]
pub struct Looks {
    pub materials: Vec<Material>,
    /// The material of each triangle. Empty if all have the first one.
    pub material_of: Vec<u32>,
    /// Where the corners of each triangle are in the images, from the top left corner at (0, 0) to (1, 1). Images repeat
    /// outside of that. Empty if there are no images.
    pub uvs: Vec<[Vec2; 3]>,
    /// The colours of the corners of each triangle, from 0 to 1. They take the place of materials unless empty.
    pub corner_colors: Vec<[Vec3; 3]>,
}

/// Solids as they are arranged in an assembly, for formats that have such a tree. [`Scene::of_tree`] makes an object of it.
#[derive(Clone, Debug)]
pub struct Group {
    pub name: String,
    /// To the group around it.
    pub transform: DAffine3,
    pub bodies: Vec<Body>,
    pub groups: Vec<Group>,
}

/// A solid in a [`Group`]. Clones share the mesh.
#[derive(Clone, Debug)]
pub struct Body {
    /// Can be empty, which gives it the name of the group.
    pub name: String,
    pub mesh: SharedMesh,
    pub looks: Arc<Looks>,
}

impl Default for Group {
    fn default() -> Self {
        Self { name: String::new(), transform: DAffine3::IDENTITY, bodies: Vec::new(), groups: Vec::new() }
    }
}

impl Body {
    pub fn new(name: impl Into<String>, mesh: impl Into<SharedMesh>) -> Self {
        Self { name: name.into(), mesh: mesh.into(), looks: Arc::default() }
    }

    /// Gives the whole solid a colour.
    pub fn with_color(self, color: Color) -> Self {
        let material = Material { name: String::new(), color, image: None };
        Self { looks: Arc::new(Looks { materials: vec![material], ..Looks::default() }), ..self }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Material {
    pub name: String,
    pub color: Color,
    pub image: Option<Arc<RgbaImage>>,
}

/// Collects triangles that have looks as well as corners. Formats keep corners apart that look different, though they are at
/// the same place; here they are joined again.
#[derive(Default)]
pub(crate) struct Solid {
    pub corners: Vec<[Vec3; 3]>,
    pub materials: Vec<Material>,
    pub material_of: Vec<u32>,
    pub uvs: Vec<[Vec2; 3]>,
    pub corner_colors: Vec<[Vec3; 3]>,
}

impl Solid {
    /// Joins corners at the same place, leaves out triangles that are only a line, and turns the outside out.
    pub fn build(self) -> Result<(Mesh, Looks)> {
        let Self { corners, materials, mut material_of, mut uvs, mut corner_colors } = self;
        let (vertices, mut triangles) = weld(&corners)?;
        drop(corners);
        let is_good = |t: &[u32; 3]| t[0] != t[1] && t[1] != t[2] && t[2] != t[0];
        if !triangles.iter().all(is_good) {
            keep(&mut material_of, &triangles, is_good);
            keep(&mut uvs, &triangles, is_good);
            keep(&mut corner_colors, &triangles, is_good);
            triangles.retain(is_good);
        }
        if triangles.is_empty() {
            return Err(FormatError::Empty);
        }
        let mut mesh = Mesh::new(vertices, triangles)?;
        if mesh.volume() < 0.0 {
            mesh = mesh.flipped();
            // Must turn corners the way that the mesh does.
            uvs.iter_mut().for_each(|t| t.swap(1, 2));
            corner_colors.iter_mut().for_each(|t| t.swap(1, 2));
        }
        Ok((mesh, Looks { materials, material_of, uvs, corner_colors }))
    }
}

fn keep<T>(items: &mut Vec<T>, triangles: &[[u32; 3]], is_good: impl Fn(&[u32; 3]) -> bool) {
    let mut good = triangles.iter().map(is_good);
    items.retain(|_| good.next().unwrap_or(false));
}

impl Looks {
    /// Whether there are any colours but white.
    pub fn is_plain(&self) -> bool {
        self.corner_colors.is_empty()
            && self.materials.iter().all(|m| m.image.is_none() && m.color == Color::rgb(255, 255, 255))
    }
}

impl Scene {
    /// Makes an object with a part for each solid, all in their places. `name` is the name of the file.
    pub fn of_tree(name: &str, root: &Group) -> Result<Self> {
        let mut scene = Self::default();
        let mut parts = Vec::new();
        let mut open = vec![(root, root.transform, root.name.as_str())];
        while let Some((group, transform, group_name)) = open.pop() {
            for body in &group.bodies {
                let own_name = if body.name.is_empty() { group_name } else { &body.name };
                let mut part = Part::new(
                    clean_name(if own_name.is_empty() { name } else { own_name }),
                    body.mesh.clone(),
                )
                .with_transform(transform);
                part.origin = origin(0, parts.len());
                if !body.looks.is_plain() {
                    scene.surfaces.push(Surface { object: 0, part: parts.len(), looks: body.looks.clone() });
                }
                parts.push(part);
            }
            let inner = group.groups.iter().rev().map(|inner| {
                (
                    inner,
                    transform * inner.transform,
                    if inner.name.is_empty() { group_name } else { &inner.name },
                )
            });
            open.extend(inner);
        }
        if parts.is_empty() {
            return Err(FormatError::Empty);
        }
        let object = Object::new(clean_name(name), parts);
        if !object.bounds(&DAffine3::IDENTITY).size().is_finite() {
            return Err(FormatError::damaged("", "solids are infinitely far away"));
        }
        scene.objects.push(object);
        Ok(scene)
    }

    /// Notes the parts that are not closed, which happens in files of every format. To be called again after a repair.
    pub fn find_gaps(&mut self) {
        self.problems.retain(|problem| problem.kind != ProblemKind::Open);
        let solids = self.objects.iter().flat_map(|object| object.solids());
        let open: Vec<(&str, usize)> = solids
            .map(|part| (part.name.as_str(), part.mesh.stats().open_edges))
            .filter(|(_, open)| *open > 0)
            .collect();
        let detail = |(name, open): &(&str, usize)| {
            let edges = if *open == 1 { "edge has" } else { "edges have" };
            format!("{name}: {open} {edges} a triangle on one side only")
        };
        let problem = |part: &str, start: &str, open: &[(&str, usize)]| Problem {
            kind: ProblemKind::Open,
            part: part.to_owned(),
            text: format!("{start} gaps, so walls can be missing from the print. A repair can close them"),
            details: open.iter().take(DETAILS).map(detail).collect(),
        };
        let problems: Vec<Problem> = match open.len() {
            0..=3 => open.iter().map(|one| problem(one.0, "the surface has", &[*one])).collect(),
            count => vec![problem("", &format!("the surfaces of {count} parts have"), &open)],
        };
        self.problems.extend(problems);
    }

    pub(crate) fn of_solid(solid: Solid, name: &str) -> Result<Self> {
        let (mesh, looks) = solid.build()?;
        let body = Body { looks: Arc::new(looks), ..Body::new("", mesh) };
        Self::of_tree(name, &Group { bodies: vec![body], ..Group::default() })
    }

    /// Notes the file that everything comes from.
    pub(crate) fn set_file(&mut self, path: &Path) {
        let file: Arc<Path> = Arc::from(path);
        for object in &mut self.objects {
            object.file = Some(file.clone());
            for part in 0..object.parts.len() {
                object.parts.at_mut(part).origin.file = Some(file.clone());
            }
        }
    }
}

/// Where a part is in its file.
pub(crate) fn origin(object: usize, part: usize) -> Origin {
    Origin { object: Some(object as u32), part: Some(part as u32), ..Origin::default() }
}

/// Finds corners at the same place. Vertices are in order of first use, whatever the number of threads.
pub(crate) fn weld(corners: &[[Vec3; 3]]) -> Result<(Vec<Vec3>, Vec<[u32; 3]>)> {
    const SHARDS: usize = 64;
    const CHUNK: usize = 1 << 16;
    if corners.len() < CHUNK {
        let mut builder = MeshBuilder::with_capacity(corners.len());
        corners.iter().for_each(|t| builder.triangle(*t));
        return Ok(builder.build()?.into_parts());
    }
    let corners = corners.as_flattened();
    if corners.len() >= u32::MAX as usize {
        return Err(FormatError::TooLarge("the mesh".into()));
    }
    // Adding zero turns -0 into 0.
    let key = |corner: usize| (corners[corner] + Vec3::ZERO).to_array().map(f32::to_bits);
    let shard = |key: [u32; 3]| {
        let mixed =
            key.iter().fold(0u64, |h, k| (h.rotate_left(21) ^ *k as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15));
        (mixed >> 58) as usize
    };
    let chunks: Vec<Vec<Vec<u32>>> = (0..corners.len())
        .into_par_iter()
        .step_by(CHUNK)
        .map(|start| {
            let mut shards = vec![Vec::new(); SHARDS];
            for corner in start..corners.len().min(start + CHUNK) {
                shards[shard(key(corner))].push(corner as u32);
            }
            shards
        })
        .collect();
    // For each corner the first one at the same place.
    let first: Vec<AtomicU32> = (0..corners.len()).into_par_iter().map(|_| AtomicU32::new(0)).collect();
    (0..SHARDS).into_par_iter().for_each(|shard| {
        let count: usize = chunks.iter().map(|chunk| chunk[shard].len()).sum();
        let mut known = FxHashMap::with_capacity_and_hasher(count / 5, FxBuildHasher);
        for corner in chunks.iter().flat_map(|chunk| &chunk[shard]) {
            first[*corner as usize].store(*known.entry(key(*corner as usize)).or_insert(*corner), Relaxed);
        }
    });
    drop(chunks);
    let is_first = |corner: usize| first[corner].load(Relaxed) as usize == corner;
    let pieces: Vec<Vec<u32>> = (0..corners.len())
        .into_par_iter()
        .step_by(CHUNK)
        .map(|start| {
            let piece = start..corners.len().min(start + CHUNK);
            piece.filter(|corner| is_first(*corner)).map(|corner| corner as u32).collect()
        })
        .collect();
    let firsts = pieces.concat();
    let vertices = firsts.par_iter().map(|corner| corners[*corner as usize] + Vec3::ZERO).collect();
    let numbers: Vec<AtomicU32> = (0..corners.len()).into_par_iter().map(|_| AtomicU32::new(0)).collect();
    firsts.par_iter().enumerate().for_each(|(i, corner)| numbers[*corner as usize].store(i as u32, Relaxed));
    let number = |corner: usize| numbers[first[corner].load(Relaxed) as usize].load(Relaxed);
    let triangles =
        (0..corners.len() / 3).into_par_iter().map(|t| [0, 1, 2].map(|i| number(3 * t + i))).collect();
    Ok((vertices, triangles))
}

#[cfg(test)]
mod tests {
    use rslicer_mesh::shapes;

    use super::*;

    #[test]
    fn welding_in_parallel_gives_the_same_as_one_by_one() {
        let sphere = shapes::sphere(10.0, 600);
        let corners: Vec<_> = (0..sphere.triangles().len()).map(|t| sphere.corners(t)).collect();
        assert!(corners.len() > 1 << 16);
        let (vertices, triangles) = weld(&corners).unwrap();
        assert_eq!(Mesh::new(vertices, triangles).unwrap(), Mesh::from_soup(&corners).unwrap());
    }
}
