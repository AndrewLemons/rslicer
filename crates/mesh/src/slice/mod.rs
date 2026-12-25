//! Cutting a mesh into layers.
//!
//! Layers are processed in small consecutive groups, each on one thread: collect the triangles that reach into the group,
//! intersect them with its planes, chain the segments into loops, and turn the loops into polygons. Only the polygons outlive
//! the group, so memory use does not grow with the number of segments.
//!
//! # Exactness
//!
//! Vertices on a slicing plane count as above it. With that, every triangle that is cut contributes exactly one segment, and
//! the segments of a closed mesh always form closed loops, whatever lies on the plane. It also means that a plane through a
//! flat top face still cuts the solid below it, while a plane through a flat bottom face misses the solid above it.
//!
//! Segment ends are identified by the mesh edge or vertex they lie on, never by position, so rounding cannot break a loop.

mod chain;
mod layers;
mod outline;
mod slabs;

use rayon::prelude::*;
use rslicer_clipper::{Clipper, FillRule, Join, Regions, Rings};
use rslicer_geometry::glam::{DAffine3, DVec3, Vec3};
use rslicer_geometry::{MultiPolygon, Point, Ring, mm_to_units_f64};

pub use outline::project;
pub use slabs::{Slabs, slice_slabs};

use crate::{Mesh, MeshError, Monitor};
use chain::Chainer;
use layers::{Groups, Placed, Scratch};

/// Offsets for closing gaps use the reference's default corners.
pub(crate) const CORNERS: Join = Join::Miter { limit: 3.0 };

/// What the loops found on a plane mean.
// Orca: TriangleMeshSlicer.hpp::MeshSlicingParams::SlicingMode
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SliceMode {
    /// Solid is where the winding number is not zero.
    #[default]
    Regular,
    /// Solid is what an odd number of loops surround. For meshes with nested shells that all face outwards.
    EvenOdd,
    /// Every loop is solid, which closes all holes.
    CloseHoles,
    /// Only the biggest outline counts, without holes. For spiral vases.
    LargestContour,
}

#[derive(Clone, Copy, Debug)]
pub struct SliceParams {
    /// Applied to the mesh first.
    pub transform: DAffine3,
    pub mode: SliceMode,
    /// Another mode for that many layers at the start.
    pub first_layers: Option<(usize, SliceMode)>,
    /// Gaps narrower than twice this are closed, in mm.
    pub closing_radius: f64,
    /// Grows the result, or shrinks it when negative, in mm.
    pub offset: f64,
    /// Drops points that deviate less than this from the outline, in mm.
    pub resolution: f64,
}

impl Default for SliceParams {
    fn default() -> Self {
        Self {
            transform: DAffine3::IDENTITY,
            mode: SliceMode::default(),
            first_layers: None,
            closing_radius: 0.0,
            offset: 0.0,
            resolution: 0.0,
        }
    }
}

/// Where a slicing plane cuts one triangle. The outside is to the right of the direction from `a` to `b`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SliceSegment {
    pub a: Point,
    pub b: Point,
    pub triangle: u32,
}

/// Edges of a layer that may cross each other, at some 1000 bytes each. A lattice of 250 by 250 bars that were not merged
/// has as many; a body on its own has none.
pub const MAX_CROSSINGS: usize = 1 << 18;

/// Slices a mesh at each of the ascending heights `zs`, giving the solid area of each layer.
// Orca: TriangleMeshSlicer.cpp::slice_mesh_ex
pub fn slice(
    mesh: &Mesh,
    zs: &[f32],
    params: &SliceParams,
    monitor: Monitor,
) -> Result<Vec<MultiPolygon>, MeshError> {
    for_each_layer(mesh, zs, &params.transform, monitor, |layer, segments, scratch| {
        let mode = match params.first_layers {
            Some((count, mode)) if layer < count => mode,
            _ => params.mode,
        };
        scratch.chainer.run(segments, &mut scratch.loops);
        if scratch.clipper.crosses_more_than(MAX_CROSSINGS, scratch.loops.iter()) {
            return Err(MeshError::TooManyCrossings);
        }
        Ok(make_area(scratch, mode, params))
    })?
    .into_iter()
    .collect()
}

/// The closed loops on each layer, before any interpretation. Loops around solid run counter-clockwise.
// Orca: TriangleMeshSlicer.cpp::slice_mesh
pub fn slice_loops(
    mesh: &Mesh,
    zs: &[f32],
    transform: &DAffine3,
    monitor: Monitor,
) -> Result<Vec<Rings>, MeshError> {
    for_each_layer(mesh, zs, transform, monitor, |_, segments, scratch| {
        let mut loops = Rings::default();
        scratch.chainer.run(segments, &mut loops);
        loops
    })
}

/// Hands the cut through each layer to `visit` triangle by triangle, in ascending order of triangles, and collects what it
/// returns. Calls for different layers happen in parallel.
///
/// This is how painted regions are sliced: look up each segment's triangle to tell its colour.
pub fn slice_segments<T: Send>(
    mesh: &Mesh,
    zs: &[f32],
    transform: &DAffine3,
    monitor: Monitor,
    visit: impl Fn(usize, &[SliceSegment]) -> T + Sync,
) -> Result<Vec<T>, MeshError> {
    for_each_layer(mesh, zs, transform, monitor, |layer, segments, scratch| {
        scratch.plain.clear();
        scratch.plain.extend(segments.iter().map(|s| SliceSegment { a: s.a, b: s.b, triangle: s.triangle }));
        visit(layer, &scratch.plain)
    })
}

/// Working memory of one thread.
pub(crate) struct Workspace<'m> {
    chainer: Chainer<'m>,
    loops: Rings,
    clipper: Clipper,
    regions: Regions,
    spare: Regions,
    plain: Vec<SliceSegment>,
}

impl<'m> Workspace<'m> {
    fn new(placed: &'m Placed<'m>) -> Self {
        Self {
            chainer: Chainer::new(placed),
            loops: Rings::default(),
            clipper: Clipper::new(),
            regions: Regions::default(),
            spare: Regions::default(),
            plain: Vec::new(),
        }
    }
}

fn for_each_layer<T: Send>(
    mesh: &Mesh,
    zs: &[f32],
    transform: &DAffine3,
    monitor: Monitor,
    work: impl Fn(usize, &[chain::Segment], &mut Workspace) -> T + Sync,
) -> Result<Vec<T>, MeshError> {
    debug_assert!(zs.is_sorted());
    let placed = Placed::new(mesh, transform);
    let up_to = |z: f32| zs.partition_point(|&plane| plane <= z);
    let groups = Groups::new(&placed, zs.len(), |low, high| up_to(low)..up_to(high));
    let results: Vec<Vec<T>> = (0..groups.len())
        .into_par_iter()
        .with_max_len(1)
        .map_init(
            || (Scratch::default(), Workspace::new(&placed)),
            |(scratch, workspace), group| {
                monitor.check()?;
                let layers = groups.layers(group);
                scratch.cut(&placed, groups.triangles(group), &zs[layers.clone()]);
                Ok(layers
                    .clone()
                    .map(|layer| work(layer, &scratch.segments[layer - layers.start], workspace))
                    .collect())
            },
        )
        .collect::<Result<_, _>>()?;
    Ok(results.into_iter().flatten().collect())
}

/// Turns the loops of a layer into its solid area.
// Orca: TriangleMeshSlicer.cpp::make_expolygons
fn make_area(work: &mut Workspace, mode: SliceMode, params: &SliceParams) -> MultiPolygon {
    let Workspace { loops, clipper, regions, spare, .. } = work;
    if loops.is_empty() {
        return MultiPolygon::default();
    }
    match mode {
        SliceMode::Regular => clipper.union(FillRule::NonZero, loops.iter(), regions),
        SliceMode::EvenOdd => clipper.union(FillRule::EvenOdd, loops.iter(), regions),
        SliceMode::CloseHoles | SliceMode::LargestContour => {
            let mut turned = Rings::default();
            for ring in loops.iter() {
                if Ring::new(ring).is_ccw() {
                    turned.push(ring.iter().copied());
                } else {
                    turned.push(ring.iter().rev().copied());
                }
            }
            clipper.union(FillRule::NonZero, turned.iter(), regions);
        }
    }
    let grow = params.closing_radius.max(params.offset);
    let shrink = params.offset - grow;
    for distance in [grow, shrink] {
        if distance != 0.0 {
            clipper.offset(regions.rings().iter(), mm_to_units_f64(distance), CORNERS, spare);
            std::mem::swap(regions, spare);
        }
    }
    if params.resolution > 0.0 {
        let tolerance = mm_to_units_f64(params.resolution);
        let mut simple = Rings::default();
        let mut points = Vec::new();
        for ring in regions.rings().iter() {
            points.clear();
            Ring::new(ring).simplify_into(tolerance, &mut points);
            simple.push(points.iter().copied());
        }
        clipper.union(FillRule::NonZero, simple.iter(), regions);
    }
    if mode == SliceMode::LargestContour {
        let outlines = regions.iter().map(|region| Ring::new(region.outer()));
        let largest = outlines.reduce(|a, b| if b.twice_area() > a.twice_area() { b } else { a });
        let mut area = MultiPolygon::default();
        area.push_rings(largest);
        area.shrink_to_fit();
        return area;
    }
    to_multi_polygon(regions)
}

pub(crate) fn to_multi_polygon(regions: &Regions) -> MultiPolygon {
    let mut area = MultiPolygon::default();
    for region in regions.iter() {
        area.push_rings(region.rings().map(Ring::new));
    }
    area.shrink_to_fit();
    area
}

/// A mesh vertex with its horizontal position on the grid, where all slicing happens. Heights stay as they are, since the
/// planes are given in millimetres too.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct GridVertex {
    pub at: Point,
    pub z: f32,
}

impl GridVertex {
    pub fn new(p: DVec3) -> Self {
        Self { at: Point::from_mm(p.truncate()), z: p.z as f32 }
    }

    /// Where the edge to `other` crosses a plane that separates the two. The same for both directions.
    #[inline]
    pub fn crossing(self, other: Self, z: f32) -> Point {
        let (low, high) = if self.z < other.z { (self, other) } else { (other, self) };
        let t = (z as f64 - low.z as f64) / (high.z as f64 - low.z as f64);
        Point::from_f64(low.at.as_f64().lerp(high.at.as_f64(), t))
    }
}

pub(crate) fn place(vertices: &[Vec3], transform: &DAffine3) -> Vec<GridVertex> {
    vertices
        .par_iter()
        .with_min_len(1 << 14)
        .map(|v| GridVertex::new(transform.transform_point3(v.as_dvec3())))
        .collect()
}
