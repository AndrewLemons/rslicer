use rayon::prelude::*;
use rslicer_geometry::glam::DAffine3;
use rslicer_geometry::{MultiPolygon, Ring, cross3, mm_to_units_f64};

use super::chain::Segment;
use super::layers::{Placed, vertex_key};
use super::{FillRule, GridVertex, Rings, Workspace, to_multi_polygon};
use crate::{Mesh, MeshError, Monitor};

/// The outline of everything facing up, and of everything facing down.
///
/// The same as [`slice_slabs`](super::slice_slabs) between planes above and below everything, except that outlines may be
/// off by 1 µm and that anything smaller is left out. It takes far less memory: 24 bytes for each triangle at worst, and
/// next to nothing for a mesh whose neighbouring triangles follow each other, as they usually do.
// Orca: TriangleMeshSlicer.cpp::project_mesh
pub fn project(mesh: &Mesh, transform: &DAffine3, monitor: Monitor) -> Result<[MultiPolygon; 2], MeshError> {
    let placed = Placed::without_vertices(mesh, transform);
    let at = |v: u32| GridVertex::new(transform.transform_point3(mesh.vertices()[v as usize].as_dvec3())).at;
    // Most edges are between two triangles that face the same way, and most of those are in the same block.
    let blocks: Vec<[Vec<Edge>; 2]> = (0..mesh.triangles().len().div_ceil(BLOCK))
        .into_par_iter()
        .map_init(
            || [Vec::new(), Vec::new()],
            |edges, block| {
                monitor.check()?;
                let first = block * BLOCK;
                for t in first..(first + BLOCK).min(mesh.triangles().len()) {
                    let [a, b, c] = placed.triangle(t as u32);
                    let facing = cross3(at(a), at(b), at(c));
                    // What faces down is seen from below, where it runs the other way.
                    match facing.signum() {
                        1 => edges[0].extend([(a, b), (b, c), (c, a)]),
                        -1 => edges[1].extend([(b, a), (c, b), (a, c)]),
                        _ => {}
                    }
                }
                Ok([0, 1].map(|side| {
                    edges[side].sort_unstable_by_key(order);
                    remove_pairs(&mut edges[side]);
                    let rest = edges[side].as_slice().to_vec();
                    edges[side].clear();
                    rest
                }))
            },
        )
        .collect::<Result<_, _>>()?;
    let mut sides = [Vec::new(), Vec::new()];
    for (side, all) in sides.iter_mut().enumerate() {
        all.reserve_exact(blocks.iter().map(|b| b[side].len()).sum());
    }
    for block in blocks {
        for (all, edges) in sides.iter_mut().zip(block) {
            all.extend(edges);
        }
    }
    let mut work = Workspace::new(&placed);
    let mut outline = |mut edges: Vec<Edge>| {
        monitor.check()?;
        edges.par_sort_unstable_by_key(order);
        remove_pairs(&mut edges);
        let segment = |&(a, b): &Edge| Segment {
            a: at(a),
            b: at(b),
            a_key: vertex_key(a),
            b_key: vertex_key(b),
            triangle: u32::MAX,
        };
        let segments: Vec<Segment> = edges.iter().map(segment).collect();
        drop(edges);
        if segments.is_empty() {
            return Ok(MultiPolygon::default());
        }
        monitor.check()?;
        work.chainer.run_outline(&segments, &mut work.loops);
        drop(segments);
        // A fold in a dense mesh runs in a fine zigzag that crosses itself, and others next to it, everywhere.
        let mut loops = Rings::default();
        let mut points = Vec::new();
        for ring in work.loops.iter() {
            Ring::new(ring).simplify_into(mm_to_units_f64(TOLERANCE), &mut points);
            if points.len() >= 3 {
                loops.push(points.iter().copied());
            }
            points.clear();
        }
        work.loops = Rings::default();
        monitor.check()?;
        work.clipper.union(FillRule::NonZero, loops.iter(), &mut work.regions);
        Ok(to_multi_polygon(&work.regions))
    };
    let [up, down] = sides;
    Ok([outline(up)?, outline(down)?])
}

/// In mm.
const TOLERANCE: f64 = 1e-3;
/// Triangles whose edges are paired at once, before those that remain are paired with all others.
const BLOCK: usize = 1 << 16;

/// From one vertex to another.
type Edge = (u32, u32);

/// Brings both directions of an edge together.
fn order(&(a, b): &Edge) -> (u32, u32, bool) {
    (a.min(b), a.max(b), a < b)
}

/// Removes as many edges in one direction as there are in the other. They must be sorted.
fn remove_pairs(edges: &mut Vec<Edge>) {
    let (mut kept, mut start) = (0, 0);
    while start < edges.len() {
        let (a, b) = edges[start];
        let there = edges[start..].iter().take_while(|&&e| e == (a, b)).count();
        let back = edges[start + there..].iter().take_while(|&&e| e == (b, a)).count();
        let end = start + there + back;
        // The rest is at the start or at the end of the run.
        let rest = if there >= back { start..start + there - back } else { start + 2 * there..end };
        edges.copy_within(rest.clone(), kept);
        kept += rest.len();
        start = end;
    }
    edges.truncate(kept);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opposite_edges_cancel() {
        let left = |edges: &[Edge]| {
            let mut edges = edges.to_vec();
            edges.sort_unstable_by_key(order);
            remove_pairs(&mut edges);
            edges
        };
        assert_eq!(left(&[(1, 2), (3, 2), (2, 1), (2, 3)]), []);
        assert_eq!(left(&[(1, 2), (2, 1), (1, 2), (5, 4)]), [(1, 2), (5, 4)]);
        assert_eq!(left(&[(2, 1), (1, 2), (2, 1), (2, 1)]), [(2, 1), (2, 1)]);
    }
}
