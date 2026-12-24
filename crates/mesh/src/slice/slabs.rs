use rayon::prelude::*;
use rslicer_clipper::FillRule;
use rslicer_geometry::glam::DAffine3;
use rslicer_geometry::{MultiPolygon, Point, cross3};
use rustc_hash::FxHashMap;

use super::chain::Segment;
use super::layers::{Groups, Placed, edge_key, vertex_key};
use super::{Workspace, to_multi_polygon};
use crate::{Mesh, MeshError, Monitor};

/// Parts of a surface seen from above and below, by layer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Slabs {
    /// `top[i]`: surface facing up between plane `i` and the one above it. The last one is unlimited upwards.
    pub top: Vec<MultiPolygon>,
    /// `bottom[i]`: surface facing down between plane `i` and the one below it. The first one is unlimited downwards.
    pub bottom: Vec<MultiPolygon>,
}

/// Projects the surface between slicing planes onto them: what faces up onto the plane below, what faces down onto the plane
/// above. `zs` must ascend.
///
/// This gives the top and bottom surfaces of the layers of [`slice`](super::slice()), without the mesh having to be closed,
/// and is meant for painted patches. Flat surfaces exactly on a plane belong to the slab above it, which matches how the plane
/// itself cuts the mesh.
// Orca: TriangleMeshSlicer.cpp::slice_mesh_slabs
pub fn slice_slabs(
    mesh: &Mesh,
    zs: &[f32],
    transform: &DAffine3,
    monitor: Monitor,
) -> Result<Slabs, MeshError> {
    debug_assert!(zs.is_sorted());
    if zs.is_empty() {
        return Ok(Slabs::default());
    }
    let placed = Placed::new(mesh, transform);
    // Slab `i` lies between planes `i - 1` and `i`.
    let bounds = |slab: usize| {
        let below = if slab == 0 { f32::NEG_INFINITY } else { zs[slab - 1] };
        (below, zs.get(slab).copied().unwrap_or(f32::INFINITY))
    };
    let slab_at = |z: f32| zs.partition_point(|&plane| plane <= z);
    let groups = Groups::new(&placed, zs.len() + 1, |low, high| slab_at(low)..slab_at(high) + 1);
    let results: Vec<Vec<[MultiPolygon; 2]>> = (0..groups.len())
        .into_par_iter()
        .with_max_len(1)
        .map_init(
            || (Outline::default(), Outline::default(), Workspace::new(&placed)),
            |(up, down, workspace), group| {
                let triangles: Vec<(u32, bool)> = groups
                    .triangles(group)
                    .filter_map(|t| {
                        let [a, b, c] = placed.triangle(t).map(|v| placed.vertices[v as usize].at);
                        let facing = cross3(a, b, c);
                        (facing != 0).then_some((t, facing > 0))
                    })
                    .collect();
                groups
                    .layers(group)
                    .map(|slab| {
                        monitor.check()?;
                        up.clear();
                        down.clear();
                        let bounds = bounds(slab);
                        for &(t, faces_up) in &triangles {
                            // Nothing is visible below the first plane from above, nor above the last from below.
                            if faces_up && slab > 0 {
                                up.add(&placed, t, bounds, false);
                            } else if !faces_up && slab < zs.len() {
                                down.add(&placed, t, bounds, true);
                            }
                        }
                        Ok([up.area(workspace), down.area(workspace)])
                    })
                    .collect()
            },
        )
        .collect::<Result<_, _>>()?;
    let (mut top, mut bottom) = (Vec::with_capacity(zs.len()), Vec::with_capacity(zs.len()));
    for (slab, [up, down]) in results.into_iter().flatten().enumerate() {
        if slab > 0 {
            top.push(up);
        }
        if slab < zs.len() {
            bottom.push(down);
        }
    }
    Ok(Slabs { top, bottom })
}

/// The outline of everything facing up, and of everything facing down.
// Orca: TriangleMeshSlicer.cpp::project_mesh
pub fn project(mesh: &Mesh, transform: &DAffine3, monitor: Monitor) -> Result<[MultiPolygon; 2], MeshError> {
    let slabs = slice_slabs(mesh, &[f32::MIN, f32::MAX], transform, monitor)?;
    let [top, bottom] = [slabs.top.into_iter().next(), slabs.bottom.into_iter().nth(1)];
    Ok([top.unwrap_or_default(), bottom.unwrap_or_default()])
}

/// The boundary of a set of projected polygons that share edges.
#[derive(Default)]
struct Outline {
    edges: Vec<Segment>,
    /// Edges still waiting for the same edge in the opposite direction, by their ends.
    unmatched: FxHashMap<(u64, u64), u32>,
    /// For the rare case of several copies of the same directed edge.
    previous: Vec<u32>,
}

const NONE: u32 = u32::MAX;

impl Outline {
    fn clear(&mut self) {
        self.edges.clear();
        self.unmatched.clear();
        self.previous.clear();
    }

    /// Adds the part of a triangle in `low <= z < high`.
    fn add(&mut self, placed: &Placed, triangle: u32, (low, high): (f32, f32), reverse: bool) {
        let ids = placed.triangle(triangle);
        let corners = ids.map(|v| placed.vertices[v as usize]);
        if corners.iter().all(|c| c.z < low) || corners.iter().all(|c| c.z >= high) {
            return;
        }
        // Keys as in slicing, but crossings with the two planes must differ: the order of the ends tells which it is.
        let crossing = |i: usize, j: usize, plane: f32, upper: bool| {
            let top = if corners[i].z > corners[j].z { i } else { j };
            if corners[top].z == plane {
                (corners[top].at, vertex_key(ids[top]))
            } else {
                let key = edge_key(ids[i], ids[j]);
                (corners[i].crossing(corners[j], plane), if upper { key.rotate_left(32) } else { key })
            }
        };
        let mut points = [(Point::default(), 0u64); 7];
        let mut count = 0;
        let mut push = |p: (Point, u64)| {
            if count == 0 || points[count - 1].1 != p.1 {
                points[count] = p;
                count += 1;
            }
        };
        for i in 0..3 {
            let j = (i + 1) % 3;
            let (from, to) = (corners[i].z, corners[j].z);
            if from >= low && from < high {
                push((corners[i].at, vertex_key(ids[i])));
            }
            let cuts_low = (from >= low) != (to >= low);
            let cuts_high = (from >= high) != (to >= high);
            if from < to {
                if cuts_low {
                    push(crossing(i, j, low, false));
                }
                if cuts_high {
                    push(crossing(i, j, high, true));
                }
            } else {
                if cuts_high {
                    push(crossing(i, j, high, true));
                }
                if cuts_low {
                    push(crossing(i, j, low, false));
                }
            }
        }
        if count > 1 && points[0].1 == points[count - 1].1 {
            count -= 1;
        }
        if count < 3 {
            return;
        }
        for i in 0..count {
            let (mut a, mut b) = (points[i], points[(i + 1) % count]);
            if reverse {
                std::mem::swap(&mut a, &mut b);
            }
            self.add_edge(Segment { a: a.0, b: b.0, a_key: a.1, b_key: b.1, triangle });
        }
    }

    fn add_edge(&mut self, edge: Segment) {
        if let Some(twin) = self.unmatched.get_mut(&(edge.b_key, edge.a_key))
            && *twin != NONE
        {
            let index = *twin as usize;
            *twin = self.previous[index];
            // Marks the pair as gone.
            self.edges[index].a_key = self.edges[index].b_key;
            return;
        }
        let slot = self.unmatched.entry((edge.a_key, edge.b_key)).or_insert(NONE);
        self.previous.push(*slot);
        *slot = self.edges.len() as u32;
        self.edges.push(edge);
    }

    fn area(&mut self, work: &mut Workspace) -> MultiPolygon {
        self.edges.retain(|e| e.a_key != e.b_key);
        if self.edges.is_empty() {
            return MultiPolygon::default();
        }
        work.chainer.run_outline(&self.edges, &mut work.loops);
        work.clipper.union(FillRule::NonZero, work.loops.iter(), &mut work.regions);
        to_multi_polygon(&work.regions)
    }
}
