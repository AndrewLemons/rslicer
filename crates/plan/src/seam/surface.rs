//! What the surface of an object says about seams: how well each place can be seen, and paint.

use std::ops::ControlFlow;

use rayon::prelude::*;
use rslicer_config::Step;
use rslicer_config::enums::SeamPosition;
use rslicer_geometry::glam::{DAffine3, DVec2, DVec3, Vec3};
use rslicer_geometry::{Aabb, SegmentTree, TriangleTree};
use rslicer_mesh::{
    Mesh, MeshError, Monitor, Paint, SliceParams, State, coarsened, collapse_short_edges, sample_surface,
};
use rslicer_print::{Job, SliceError, ZoneTrouble};

use super::samples::Samples;

/// The states of seam paint.
const ENFORCED: State = 1;
const BLOCKED: State = 2;

// Orca: SeamPlacer.hpp
const SAMPLES: usize = 30_000;
const TRIANGLES: usize = 16_000;
/// Rays from each sample are this number squared.
const RAY_ROWS: usize = 5;
/// Rays start this far above the surface, in mm.
const LIFT: f64 = 0.01;

/// The shape of an object, for the seams on it. Transforms lead to the coordinates of its toolpaths, with heights
/// from the bottom of the object.
#[derive(Clone, Debug, Default)]
pub struct Surface<'a> {
    pub parts: Vec<SurfacePart<'a>>,
    /// Those that come first win.
    pub zones: Vec<Zone<'a>>,
}

#[derive(Clone, Debug)]
pub struct SurfacePart<'a> {
    pub mesh: &'a Mesh,
    pub transform: DAffine3,
    /// Taken away from the object.
    pub is_hole: bool,
    /// State 1 attracts seams, and state 2 repels them.
    pub paint: &'a Paint,
}

/// A body that says where seams go on the walls it crosses.
#[derive(Clone, Debug)]
pub struct Zone<'a> {
    /// To tell users about it.
    pub name: &'a str,
    pub mesh: &'a Mesh,
    pub transform: DAffine3,
    pub kind: ZoneKind,
}

/// Left and right are seen from outside of the object.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZoneKind {
    /// The seam is in the middle of the wall within the zone.
    Center,
    /// The seam is where the wall enters the zone, going counterclockwise.
    Left,
    /// The seam is where the wall leaves the zone.
    Right,
    Enforced,
    Blocked,
    /// Paint does not count.
    Neutral,
}

impl ZoneKind {
    pub(super) fn is_strong(self) -> bool {
        matches!(self, Self::Center | Self::Left | Self::Right)
    }
}

pub(super) fn mesh_error(error: MeshError) -> SliceError {
    match error {
        MeshError::Canceled => SliceError::Canceled,
        error => SliceError::Step { step: Step::Gcode, layer: None, reason: error.to_string() },
    }
}

/// How well places on the surface can be seen from outside. Depends on nothing but the shape of the object and on where
/// seams are wanted, so it can be found while the object is sliced.
#[derive(Debug)]
pub struct Visibility {
    position: SeamPosition,
    /// From 0 for hidden to 1, or 2 for those that look to the front if seams go to the back. None if it does not matter.
    samples: Option<Samples>,
}

impl Visibility {
    pub fn new(job: &Job, surface: &Surface<'_>, position: SeamPosition) -> Result<Self, SliceError> {
        let samples = match position {
            SeamPosition::Aligned | SeamPosition::Nearest => Some(look(job, surface, false)?),
            SeamPosition::AlignedBack => Some(look(job, surface, true)?),
            _ => None,
        };
        Ok(Self { position, samples })
    }

    /// Whether it was made for seams in this position.
    pub fn is_for(&self, position: SeamPosition) -> bool {
        self.position == position
    }

    /// `None` if it does not matter.
    pub(super) fn at(&self, p: Vec3) -> Option<f32> {
        self.samples.as_ref().map(|samples| samples.mean_at(p))
    }
}

// Orca: SeamPlacer.cpp::compute_global_occlusion
fn look(job: &Job, surface: &Surface<'_>, prefers_back: bool) -> Result<Samples, SliceError> {
    // Runs beside the steps of the object, which cannot end before it does.
    let is_canceled = || job.check().is_err();
    let monitor = Monitor { canceled: Some(&is_canceled), progress: None };
    let merged = |holes: bool| -> Result<Mesh, MeshError> {
        let parts = surface.parts.iter().filter(|p| p.is_hole == holes);
        // Before anything is copied, since the mesh can take hundreds of megabytes.
        let parts = parts.map(|p| {
            monitor.check()?;
            coarsened(p.mesh).transformed(&p.transform)
        });
        let mut parts = parts.collect::<Result<Vec<_>, _>>()?;
        // One part is the usual case, and needs no second copy.
        let mesh = if parts.len() == 1 { parts.swap_remove(0) } else { Mesh::merged(&parts)? };
        drop(parts);
        collapse_short_edges(&mesh, TRIANGLES, monitor)
    };
    let (solid, holes) = (merged(false).map_err(mesh_error)?, merged(true).map_err(mesh_error)?);
    job.check()?;
    let first_hole = solid.triangles().len();
    let mesh = Mesh::merged([&solid, &holes]).map_err(mesh_error)?;
    let samples = sample_surface(&mesh, SAMPLES);
    let tree = TriangleTree::new(mesh.view());
    let directions = hemisphere();
    let step = 1.0 / directions.len() as f32;
    let values = (0..samples.positions.len()).into_par_iter().map(|i| {
        if i % 256 == 0 {
            job.check()?;
        }
        let normal = samples.normals[i];
        let front = if prefers_back { ((1.2 - normal.y) * 0.5).clamp(0.0, 1.0) } else { 0.0 };
        let is_on_hole = samples.triangles[i] as usize >= first_hole;
        let (at, normal) = (samples.positions[i].as_dvec3(), normal.as_dvec3());
        let ray = Ray { mesh: &mesh, tree: &tree, first_hole, is_on_hole };
        let hits = directions.iter().filter(|d| ray.is_blocked(at, normal, **d)).count();
        Ok(1.0 + front - hits as f32 * step)
    });
    let values = values.collect::<Result<Vec<f32>, SliceError>>()?;
    // So large that nine out of ten times there are at least four samples within it.
    let density = SAMPLES as f32 / samples.total_area;
    let area = 4.0 / (-0.9f32.ln() * density);
    let radius = (area / std::f32::consts::PI).sqrt();
    Ok(Samples::new(&samples.positions, &samples.normals, &values, radius))
}

/// Directions spread evenly over the half sphere above the XY plane.
// Orca: SeamPlacer.cpp::sample_hemisphere_uniform
fn hemisphere() -> Vec<DVec3> {
    let at = |i: usize| (i as f64 + 0.5) / RAY_ROWS as f64;
    let direction = |i: usize, j: usize| {
        let (angle, y) = (std::f64::consts::TAU * at(i), at(j));
        let radius = 2.0 * (y - y * y).sqrt();
        DVec3::new(angle.cos() * radius, angle.sin() * radius, (1.0 - 2.0 * y).abs())
    };
    (0..RAY_ROWS).flat_map(|i| (0..RAY_ROWS).map(move |j| direction(i, j))).collect()
}

struct Ray<'a> {
    mesh: &'a Mesh,
    tree: &'a TriangleTree,
    /// Triangles from here on belong to what is taken away.
    first_hole: usize,
    is_on_hole: bool,
}

impl Ray<'_> {
    /// Whether the object is in the way of a ray whose direction is relative to the normal of the surface.
    // Orca: SeamPlacer.cpp::raycast_visibility
    fn is_blocked(&self, at: DVec3, normal: DVec3, direction: DVec3) -> bool {
        let side = if normal.x.abs() > 0.99 { DVec3::Y } else { DVec3::X };
        let y = normal.cross(side).normalize_or_zero();
        let x = y.cross(normal);
        let direction = x * direction.x + y * direction.y + normal * direction.z;
        let faces = |triangle: usize| self.mesh.normal(triangle).as_dvec3().dot(direction);
        let view = self.mesh.view();
        if self.first_hole == self.mesh.triangles().len() {
            let hit = self.tree.cast_ray(view, at + normal * LIFT, direction);
            return hit.is_some_and(|h| faces(h.triangle) <= 0.0);
        }
        // The surface of a hole is seen from its inside.
        let (origin, direction) =
            if self.is_on_hole { (at - normal * LIFT, -direction) } else { (at + normal * LIFT, direction) };
        let faces = |triangle: usize| self.mesh.normal(triangle).as_dvec3().dot(direction);
        let hits = self.tree.cast_ray_all(view, origin, direction);
        // How often the ray enters and leaves adds up to nothing if it starts outside of the solid.
        let sum: i32 = hits
            .iter()
            .map(|h| {
                let way = faces(h.triangle);
                let way = i32::from(way > 0.0) - i32::from(way < 0.0);
                if h.triangle >= self.first_hole { -way } else { way }
            })
            .sum();
        !hits.is_empty() && sum == 0
    }
}

/// Where the edge of paint passes through a layer.
#[derive(Clone, Copy, Debug)]
pub(super) struct Crossing {
    pub at: DVec2,
    /// Toward the paint.
    pub inward: DVec2,
}

/// Paint of one kind.
pub(super) struct Painted {
    mesh: Mesh,
    tree: TriangleTree,
    /// By layer.
    contour: Vec<Vec<Crossing>>,
}

impl Painted {
    fn new(surface: &Surface<'_>, state: State, heights: &[f32]) -> Result<Option<Self>, MeshError> {
        let mut patches = vec![];
        let mut contour = vec![vec![]; heights.len()];
        for part in &surface.parts {
            if !part.paint.states().any(|s| s == state) {
                continue;
            }
            let patch = part.paint.facets(part.mesh).joined_patch(state).mesh.transformed(&part.transform)?;
            add_contour(&patch, heights, &mut contour);
            patches.push(patch);
        }
        if patches.is_empty() {
            return Ok(None);
        }
        let mesh = Mesh::merged(&patches)?;
        let tree = TriangleTree::new(mesh.view());
        Ok(Some(Self { mesh, tree, contour }))
    }

    /// Whether there is paint within `radius` mm.
    pub fn is_near(&self, p: DVec3, radius: f64) -> bool {
        self.tree.nearest_within(self.mesh.view(), p, radius).is_some()
    }

    pub fn contour(&self, layer: usize) -> &[Crossing] {
        &self.contour[layer]
    }

    fn touches(&self, bounds: &Aabb<Vec3>) -> bool {
        self.tree.visit_in_box(self.mesh.view(), bounds, |_| ControlFlow::Break(())).is_break()
    }
}

/// Finds where the edges that only one triangle has pass through layers.
// Orca: SeamPlacer.cpp::append_painted_contour, PaintedContour::crossings
fn add_contour(patch: &Mesh, heights: &[f32], contour: &mut [Vec<Crossing>]) {
    let sides = patch.triangles().iter().enumerate().flat_map(|(t, corners)| {
        (0..3).map(move |i| {
            let (a, b) = (corners[i], corners[(i + 1) % 3]);
            (a.min(b), a.max(b), t, i)
        })
    });
    let mut sides: Vec<_> = sides.collect();
    sides.sort_unstable();
    for group in sides.chunk_by(|a, b| (a.0, a.1) == (b.0, b.1)) {
        let &[(_, _, t, i)] = group else { continue };
        let corners = patch.corners(t).map(|c| c.as_dvec3());
        let (a, b) = (corners[i], corners[(i + 1) % 3]);
        let normal = (corners[1] - corners[0]).cross(corners[2] - corners[0]);
        let inward = normal.cross(b - a).normalize_or_zero();
        if inward == DVec3::ZERO {
            continue;
        }
        // A corner at the height of a layer counts once.
        let layer_above = |z: f64| heights.partition_point(|&h| f64::from(h) <= z);
        for layer in layer_above(a.z.min(b.z))..layer_above(a.z.max(b.z)) {
            let t = (f64::from(heights[layer]) - a.z) / (b.z - a.z);
            contour[layer].push(Crossing { at: a.lerp(b, t).truncate(), inward: inward.truncate() });
        }
    }
}

/// What became of a zone on the walls that asked it.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct ZoneUse {
    pub asked: bool,
    pub reached: bool,
    pub all_around: bool,
    pub blocks_all: bool,
    pub many_places: bool,
}

impl ZoneUse {
    pub fn add(&mut self, other: Self) {
        self.asked |= other.asked;
        self.reached |= other.reached;
        self.all_around |= other.all_around;
        self.blocks_all |= other.blocks_all;
        self.many_places |= other.many_places;
    }

    // Orca: SeamPlacer.cpp::SeamPlacer::init
    pub fn troubles(self) -> impl Iterator<Item = ZoneTrouble> {
        let all = [
            (self.asked && !self.reached, ZoneTrouble::Unreached),
            (self.all_around, ZoneTrouble::AllAround),
            (self.blocks_all, ZoneTrouble::BlocksAll),
            (self.many_places, ZoneTrouble::ManyPlaces),
        ];
        all.into_iter().filter(|t| t.0).map(|t| t.1)
    }
}

/// All paint and zones of an object.
pub(super) struct Guides {
    pub enforced: Option<Painted>,
    pub blocked: Option<Painted>,
    /// Everything else, if there are places that attract seams.
    not_enforced: Option<(Mesh, TriangleTree)>,
    pub zones: Vec<(ZoneKind, Vec<SegmentTree>)>,
}

impl Guides {
    // Orca: SeamPlacer.cpp::gather_enforcers_blockers
    pub fn new(job: &Job, surface: &Surface<'_>, heights: &[f32]) -> Result<Self, SliceError> {
        let painted = |state| Painted::new(surface, state, heights).map_err(mesh_error);
        let (enforced, blocked) = (painted(ENFORCED)?, painted(BLOCKED)?);
        let mut not_enforced = None;
        if enforced.is_some() {
            let mut rest = vec![];
            for part in &surface.parts {
                let facets = part.paint.facets(part.mesh);
                for state in [0, BLOCKED] {
                    rest.push(
                        facets.joined_patch(state).mesh.transformed(&part.transform).map_err(mesh_error)?,
                    );
                }
            }
            let mesh = Mesh::merged(&rest).map_err(mesh_error)?;
            let tree = TriangleTree::new(mesh.view());
            not_enforced = (!mesh.is_empty()).then_some((mesh, tree));
        }
        let slice = |zone: &Zone<'_>| {
            job.check()?;
            let params = SliceParams { transform: zone.transform, ..SliceParams::default() };
            let monitor = rslicer_mesh::Monitor::NONE;
            let layers = rslicer_mesh::slice(zone.mesh, heights, &params, monitor).map_err(mesh_error)?;
            Ok((zone.kind, layers.iter().map(|l| SegmentTree::from_rings(l.rings())).collect()))
        };
        let zones = surface.zones.iter().map(slice).collect::<Result<_, SliceError>>()?;
        Ok(Self { enforced, blocked, not_enforced, zones })
    }

    /// Whether all of a loop attracts seams, so that no place on it does more than others.
    // Orca: SeamPlacer.cpp::fully_enforced_loop
    pub fn is_fully_enforced(&self, points: &[DVec2], z: f64, reach: f64) -> bool {
        const MARGIN: f64 = 1e-3;
        const MAX_DEPTH: u32 = 8;
        let Some(paint) = self.enforced.as_ref().filter(|_| points.len() >= 3) else { return false };
        let Some((mesh, tree)) = &self.not_enforced else { return true };
        if reach <= MARGIN {
            return false;
        }
        let (min, max) = points.iter().fold((points[0], points[0]), |(a, b), p| (a.min(*p), b.max(*p)));
        let bounds = Aabb::new(
            min.extend(z).as_vec3() - Vec3::splat(reach as f32),
            max.extend(z).as_vec3() + Vec3::splat(reach as f32),
        );
        if tree.visit_in_box(mesh.view(), &bounds, |_| ControlFlow::Break(())).is_break() {
            return false;
        }
        debug_assert!(paint.touches(&bounds));
        // Paint this close to the middle of a line is near all of it.
        fn is_covered(paint: &Painted, a: DVec3, b: DVec3, reach: f64, depth: u32) -> bool {
            let middle = a.midpoint(b);
            let radius = reach - 0.5 * a.distance(b) - MARGIN;
            radius > 0.0 && paint.is_near(middle, radius)
                || depth < MAX_DEPTH
                    && is_covered(paint, a, middle, reach, depth + 1)
                    && is_covered(paint, middle, b, reach, depth + 1)
        }
        let next = points.iter().cycle().skip(1);
        points.iter().zip(next).all(|(a, b)| is_covered(paint, a.extend(z), b.extend(z), reach, 0))
    }
}

#[cfg(test)]
mod tests {
    use rslicer_mesh::shapes;

    use super::*;

    #[test]
    fn hollows_are_hard_to_see() {
        let none = Paint::default();
        let part = |mesh, at: DVec3, is_hole| SurfacePart {
            mesh,
            transform: DAffine3::from_translation(at),
            is_hole,
            paint: &none,
        };
        let (block, slot) = (shapes::cuboid(20.0, 20.0, 20.0), shapes::cuboid(4.0, 10.0, 30.0));
        let block = part(&block, DVec3::ZERO, false);
        let slot = part(&slot, DVec3::new(8.0, -2.0, -5.0), true);
        let surface = Surface { parts: vec![block, slot], zones: vec![] };
        let bounds = surface.parts[0].mesh.bounds();
        let visibility = Visibility::new(&Job::default(), &surface, SeamPosition::Aligned).unwrap();
        let corner = visibility.at(bounds.min + Vec3::new(0.0, 0.0, 10.0)).unwrap();
        let bottom = visibility.at(bounds.min + Vec3::new(10.0, 8.0, 10.0)).unwrap();
        assert!(corner > 0.95 && bottom < 0.8, "{corner} {bottom}");
    }
}
