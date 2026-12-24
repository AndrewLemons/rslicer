use std::ops::Range;

use rayon::prelude::*;
use rslicer_geometry::TransformExt;
use rslicer_geometry::glam::{DAffine3, DVec3};

use super::chain::Segment;
use super::{GridVertex, place};
use crate::Mesh;

/// Identifies a point on the surface: a vertex, or the crossing of an edge with the current plane.
#[inline]
pub(super) fn vertex_key(v: u32) -> u64 {
    (v as u64) << 32 | v as u64
}

#[inline]
pub(super) fn edge_key(a: u32, b: u32) -> u64 {
    (a.min(b) as u64) << 32 | a.max(b) as u64
}

/// A mesh in the position it is sliced in.
pub(super) struct Placed<'m> {
    pub mesh: &'m Mesh,
    pub transform: DAffine3,
    pub vertices: Vec<GridVertex>,
    /// The transform turns the mesh inside out, so triangles must be read backwards.
    pub mirrored: bool,
}

impl<'m> Placed<'m> {
    pub fn new(mesh: &'m Mesh, transform: &DAffine3) -> Self {
        Self {
            mesh,
            transform: *transform,
            vertices: place(mesh.vertices(), transform),
            mirrored: transform.is_mirrored(),
        }
    }

    /// Without the memory for positions, for those who find them when they need them. Heights are not known then.
    pub fn without_vertices(mesh: &'m Mesh, transform: &DAffine3) -> Self {
        Self { mesh, transform: *transform, vertices: Vec::new(), mirrored: transform.is_mirrored() }
    }

    #[inline]
    pub fn triangle(&self, t: u32) -> [u32; 3] {
        let [a, b, c] = self.mesh.triangles()[t as usize];
        if self.mirrored { [a, c, b] } else { [a, b, c] }
    }

    #[inline]
    fn heights(&self, t: [u32; 3]) -> (f32, f32) {
        let [a, b, c] = t.map(|v| self.vertices[v as usize].z);
        (a.min(b).min(c), a.max(b).max(c))
    }

    /// Whether two triangles that share an edge lie in one plane and face the same way.
    // Orca: TriangleMeshSlicer.cpp::coplanar_edges
    pub fn coplanar(&self, first: u32, second: u32) -> bool {
        /// One grid step, in mm.
        const TOLERANCE: f64 = 1e-5;
        let corners = |t: u32| {
            self.mesh.triangles()[t as usize]
                .map(|v| self.transform.transform_point3(self.mesh.vertices()[v as usize].as_dvec3()))
        };
        let (a, b) = (corners(first), corners(second));
        let normal = |t: [DVec3; 3]| (t[1] - t[0]).cross(t[2] - t[0]).normalize_or_zero();
        let (na, nb) = (normal(a), normal(b));
        na.dot(nb) > 0.0
            && b.iter().all(|&p| na.dot(p - a[0]).abs() <= TOLERANCE)
            && a.iter().all(|&p| nb.dot(p - b[0]).abs() <= TOLERANCE)
    }
}

/// Consecutive layers, and the triangles that reach into each group of them.
pub(super) struct Groups {
    layer_count: usize,
    size: usize,
    /// One list per block of triangles, so that blocks can be sorted in parallel and still give the same order.
    blocks: Vec<Block>,
}

struct Block {
    /// Start of each group's triangles.
    starts: Vec<u32>,
    triangles: Vec<u32>,
}

const BLOCK: usize = 1 << 16;
const MAX_GROUP: usize = 16;

impl Groups {
    /// `reach` gives the layers that a triangle between two heights takes part in.
    pub fn new(placed: &Placed, layer_count: usize, reach: impl Fn(f32, f32) -> Range<usize> + Sync) -> Self {
        let size = (layer_count / (4 * rayon::current_num_threads())).clamp(1, MAX_GROUP);
        let count = layer_count.div_ceil(size);
        let blocks = placed
            .mesh
            .triangles()
            .par_chunks(BLOCK)
            .enumerate()
            .map(|(block, triangles)| {
                let ranges: Vec<Range<u32>> = triangles
                    .iter()
                    .map(|&t| {
                        let (low, high) = placed.heights(t);
                        let Range { start, end } = reach(low, high);
                        if start >= end { 0..0 } else { (start / size) as u32..((end - 1) / size + 1) as u32 }
                    })
                    .collect();
                let mut starts = vec![0u32; count + 1];
                for group in ranges.iter().cloned().flatten() {
                    starts[group as usize + 1] += 1;
                }
                for i in 0..count {
                    starts[i + 1] += starts[i];
                }
                let mut next = starts.clone();
                let mut sorted = vec![0; starts[count] as usize];
                for (i, range) in ranges.into_iter().enumerate() {
                    for group in range {
                        let slot = &mut next[group as usize];
                        sorted[*slot as usize] = (block * BLOCK + i) as u32;
                        *slot += 1;
                    }
                }
                Block { starts, triangles: sorted }
            })
            .collect();
        Self { layer_count, size, blocks }
    }

    pub fn len(&self) -> usize {
        self.layer_count.div_ceil(self.size)
    }

    pub fn layers(&self, group: usize) -> Range<usize> {
        group * self.size..((group + 1) * self.size).min(self.layer_count)
    }

    /// In ascending order.
    pub fn triangles(&self, group: usize) -> impl Iterator<Item = u32> + '_ {
        self.blocks
            .iter()
            .flat_map(move |b| &b.triangles[b.starts[group] as usize..b.starts[group + 1] as usize])
            .copied()
    }
}

/// The segments of the layers in one group.
#[derive(Default)]
pub(super) struct Scratch {
    pub segments: Vec<Vec<Segment>>,
}

impl Scratch {
    /// Cuts triangles by each of the given planes.
    // Orca: TriangleMeshSlicer.cpp::slice_facet_at_zs
    pub fn cut(&mut self, placed: &Placed, triangles: impl Iterator<Item = u32>, zs: &[f32]) {
        self.segments.resize_with(zs.len().max(self.segments.len()), Vec::new);
        self.segments.iter_mut().for_each(Vec::clear);
        for t in triangles {
            let corners = placed.triangle(t);
            let (low, high) = placed.heights(corners);
            let first = zs.partition_point(|&z| z <= low);
            for (layer, &z) in zs.iter().enumerate().skip(first).take_while(|(_, z)| **z <= high) {
                if let Some(segment) = cut(corners, corners.map(|v| placed.vertices[v as usize]), z, t) {
                    self.segments[layer].push(segment);
                }
            }
        }
    }
}

/// The part of a plane inside a triangle that has corners both below the plane and not below it.
// Orca: TriangleMeshSlicer.cpp::slice_facet
#[inline]
fn cut(ids: [u32; 3], corners: [GridVertex; 3], z: f32, triangle: u32) -> Option<Segment> {
    let above = corners.map(|c| c.z >= z);
    // Seen from outside, a counter-clockwise outline enters through the edge that goes down.
    let i = (0..3).find(|&i| above[i] && !above[(i + 1) % 3])?;
    let falling = (i, (i + 1) % 3);
    let rising = if above[(i + 2) % 3] { (falling.1, (i + 2) % 3) } else { ((i + 2) % 3, i) };
    let end = |(from, to): (usize, usize)| {
        let high = if above[from] { from } else { to };
        if corners[high].z == z {
            (corners[high].at, vertex_key(ids[high]))
        } else {
            (corners[from].crossing(corners[to], z), edge_key(ids[from], ids[to]))
        }
    };
    let ((a, a_key), (b, b_key)) = (end(falling), end(rising));
    // Only a corner touches the plane from below.
    (a_key != b_key).then_some(Segment { a, b, a_key, b_key, triangle })
}
