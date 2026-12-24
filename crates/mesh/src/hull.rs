use manifold_rust::manifold::Manifold;
use rayon::prelude::*;
use rslicer_geometry::Aabb;
use rslicer_geometry::glam::{DVec3, Vec3};

use crate::Mesh;
use crate::boolean::from_kernel;
use crate::topology::{NONE, Topology};

/// The convex hull of a set of points, or an empty mesh when they all lie in a plane.
// Orca: TriangleMesh.cpp::its_convex_hull
pub fn convex_hull(points: impl IntoIterator<Item = DVec3>) -> Mesh {
    let points: Vec<_> = points
        .into_iter()
        .filter(|p| p.is_finite())
        .map(|p| manifold_rust::linalg::Vec3::new(p.x, p.y, p.z))
        .collect();
    let hull = from_kernel(&Manifold::hull(&points));
    // Flat input gives a sheet with two sides.
    let size = hull.bounds().size().as_dvec3().max_element();
    if hull.is_empty() || hull.volume() <= 1e-9 * size.powi(3) { Mesh::default() } else { hull }
}

impl Mesh {
    /// The convex hull. That of a mesh with more than 100 000 vertices leaves out vertices that would stick out by
    /// no more than 1/50 000 of the size of the mesh, 2 µm for 100 mm. On a large round body every vertex is on the
    /// hull, and an exact one takes gigabytes.
    pub fn convex_hull(&self) -> Mesh {
        if self.vertices().len() <= EXACT_HULL { self.exact_hull() } else { reduced_hull(self.vertices()) }
    }

    fn exact_hull(&self) -> Mesh {
        convex_hull(self.vertices().iter().copied().map(Vec3::as_dvec3))
    }
}

/// Vertices of a mesh that is small enough for its exact hull.
const EXACT_HULL: usize = 100_000;
/// What a reduced hull may be off by, as a part of the longest side of the bounds.
const TOLERANCE: f64 = 2e-5;
/// Cells along each side of a cube around the mesh. Each gives at most one of the points to start with.
const CELLS: usize = 128;
/// Rounds before the tolerance is doubled in each. Never seen to be needed, but bounds the time.
const ROUNDS: usize = 16;

/// Hulls of some points only, with the farthest point beyond each face added, until none is out by more than the
/// tolerance.
fn reduced_hull(points: &[Vec3]) -> Mesh {
    let bounds: Aabb<Vec3> = points.iter().copied().collect();
    let (center, half) = (bounds.center().as_dvec3(), bounds.size().as_dvec3() * 0.5);
    if half.min_element() <= 0.0 || !half.is_finite() {
        return Mesh::default();
    }
    let all: Vec<u32> = (0..points.len() as u32).collect();
    // Stretching to a cube does not change what is on the hull, and gives flat bodies cells on all sides.
    let cell = |i: u32| Cell::of((points[i as usize].as_dvec3() - center) / half);
    let (mut chosen, _) = farthest(&all, 6 * CELLS * CELLS, |i| {
        let cell = cell(i);
        Some((cell.index, cell.reach))
    });
    // Bounds stay exact as long as the mesh is not turned.
    for axis in 0..3 {
        let order = |a: &u32, b: &u32| points[*a as usize][axis].total_cmp(&points[*b as usize][axis]);
        chosen.extend(all.par_iter().copied().min_by(order));
        chosen.extend(all.par_iter().copied().max_by(order));
    }
    let mut tolerance = TOLERANCE * 2.0 * half.max_element();
    // What is within the tolerance once stays so, since the hull only grows.
    let mut rest = all;
    let mut round = 0;
    loop {
        chosen.sort_unstable();
        chosen.dedup();
        let hull = convex_hull(chosen.iter().map(|&i| points[i as usize].as_dvec3()));
        if hull.is_empty() {
            // Flat, as points in all directions from the middle tell.
            return hull;
        }
        let finder = Finder::new(&hull, half);
        if round >= ROUNDS {
            tolerance *= 2.0;
        }
        let beyond = |i: u32| {
            let (face, excess) = finder.excess(points[i as usize].as_dvec3());
            (excess > tolerance).then_some((face, excess))
        };
        let (farthest, outside) = farthest(&rest, hull.triangles().len(), beyond);
        tracing::debug!(round, points = chosen.len(), outside = outside.len(), "hull of some points");
        if outside.is_empty() {
            return hull;
        }
        rest = outside;
        // The last few at once rather than in many rounds.
        chosen.extend(if rest.len() < chosen.len() / 10 { &rest } else { &farthest });
        round += 1;
    }
}

/// The point with the largest value of each group that has any, and all points that have a value. `value` gives the group
/// and the value of a point.
fn farthest(
    points: &[u32],
    groups: usize,
    value: impl Fn(u32) -> Option<(u32, f64)> + Sync,
) -> (Vec<u32>, Vec<u32>) {
    let size = points.len().div_ceil(rayon::current_num_threads()).max(1 << 16);
    let better = |a: (f64, u32), b: (f64, u32)| if b.0 > a.0 || (b.0 == a.0 && b.1 < a.1) { b } else { a };
    let blocks: Vec<_> = points
        .par_chunks(size)
        .map(|points| {
            let mut best = vec![(f64::NEG_INFINITY, NONE); groups];
            let mut found = Vec::new();
            for &i in points {
                if let Some((group, value)) = value(i) {
                    let slot = &mut best[group as usize];
                    *slot = better(*slot, (value, i));
                    found.push(i);
                }
            }
            (best, found)
        })
        .collect();
    let best = |group| blocks.iter().map(|b| b.0[group]).fold((f64::NEG_INFINITY, NONE), better).1;
    let best = (0..groups).map(best).filter(|&i| i != NONE).collect();
    (best, blocks.iter().flat_map(|b| &b.1).copied().collect())
}

/// Where a point is on a cube around the origin, seen from there.
struct Cell {
    index: u32,
    /// How far out the point is in the direction of the middle of the cell.
    reach: f64,
}

impl Cell {
    fn of(p: DVec3) -> Self {
        let side = p.abs();
        let axis = if side.x >= side.y && side.x >= side.z { 0 } else { 1 + usize::from(side.z > side.y) };
        let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
        let depth = side[axis].max(f64::MIN_POSITIVE);
        let place = |k: usize| (((p[k] / depth + 1.0) * 0.5 * CELLS as f64) as usize).min(CELLS - 1);
        let middle = |i: usize| (i as f64 + 0.5) / CELLS as f64 * 2.0 - 1.0;
        let (i, j) = (place(u), place(v));
        let face = 2 * axis + usize::from(p[axis] < 0.0);
        let along = DVec3::new(side[axis], p[u], p[v]);
        let direction = DVec3::new(1.0, middle(i), middle(j)).normalize();
        Self { index: ((face * CELLS + i) * CELLS + j) as u32, reach: along.dot(direction) }
    }
}

/// Finds the face of a hull in the direction of a point.
struct Finder {
    /// From the middle.
    corners: Vec<[DVec3; 3]>,
    neighbors: Vec<[u32; 3]>,
    middle: DVec3,
    /// Of the cube that the cells are on.
    half: DVec3,
    /// A face near each cell to start from.
    starts: Vec<u32>,
}

impl Finder {
    fn new(hull: &Mesh, half: DVec3) -> Self {
        // The middle of the bounds may be outside.
        let sum: DVec3 = hull.vertices().iter().map(|v| v.as_dvec3()).sum();
        let middle = sum / hull.vertices().len() as f64;
        let corners: Vec<_> =
            (0..hull.triangles().len()).map(|t| hull.corners(t).map(|p| p.as_dvec3() - middle)).collect();
        let mut starts = vec![0; 6 * CELLS * CELLS];
        for (t, c) in (0u32..).zip(&corners) {
            starts[Cell::of((c[0] + c[1] + c[2]) / half).index as usize] = t;
        }
        Self { corners, neighbors: Topology::new(hull).neighbors().to_vec(), middle, half, starts }
    }

    /// The face in front of a point seen from the middle, and how far the point is beyond it. It is no farther than that
    /// from the hull.
    fn excess(&self, point: DVec3) -> (u32, f64) {
        const STEPS: usize = 10_000;
        let p = point - self.middle;
        // Without it, rounding sends a point at a corner round and round.
        let slack = -1e-12 * self.half.length().powi(2) * p.length();
        let mut face = self.starts[Cell::of(p / self.half).index as usize] as usize;
        for _ in 0..STEPS {
            let c = self.corners[face];
            // Goes through a side as long as the point is on the other side of it. That ends, since a hull seen from
            // inside is a regular triangulation.
            let crossed = (0..3)
                .map(|i| (i, c[i].cross(c[(i + 1) % 3]).dot(p)))
                .filter(|s| s.1 < slack)
                .min_by(|a, b| a.1.total_cmp(&b.1));
            match crossed {
                Some((side, _)) if self.neighbors[face][side] != NONE => {
                    face = self.neighbors[face][side] as usize;
                }
                _ => {
                    let normal = (c[1] - c[0]).cross(c[2] - c[0]);
                    let along = normal.dot(p);
                    let excess =
                        if along > 0.0 { p.length() * (1.0 - normal.dot(c[0]) / along) } else { 0.0 };
                    return (face as u32, excess);
                }
            }
        }
        // Rounding between nearly flat faces. Counts as sticking out, which is always safe.
        (face as u32, p.length())
    }
}
