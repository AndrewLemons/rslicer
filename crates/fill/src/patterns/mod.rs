//! The infill patterns. Each fills one area with lines.

use std::f64::consts::{FRAC_PI_2, FRAC_PI_3};
use std::sync::Arc;

use rslicer_config::enums::{AdaptiveInfillMode, InfillPattern, SurfaceCenter, SurfaceFillOrder};
use rslicer_config::region::SparseInfill;
use rslicer_geometry::{
    AreaOps, EPSILON, ExPolygon, ExPolygonRef, Keep, MultiPolygon, Pieces, Point, PointsExt, Rect,
    ThickPolyline, Workspace, mm_to_units_f64,
};
use rslicer_walls::arachne::{Arachne, Repeats};

use crate::connect::{Links, connect};
use crate::depth::{self, Field, Growth};
use crate::hatch::Hatch;
use crate::join::{join_close_ends, join_cut_strands, make_strands};
use crate::lightning::shorten_ends;
use crate::lines::Lines;
use crate::octree::Octree;
use crate::smooth::Smoothing;

mod adaptive;
mod bounce;
mod curves;
mod plane_paths;
mod rings;
mod straight;
mod strands;

/// An area to fill and how. Lengths in units, unless they say otherwise.
#[derive(Clone, Copy)]
pub(crate) struct Request<'a> {
    pub area: ExPolygonRef<'a>,
    pub pattern: InfillPattern,
    /// From 0 to 1, where lines touch.
    pub density: f64,
    /// Distance between two lines that touch.
    pub spacing: f64,
    /// Do not widen solid lines to fill the area evenly.
    pub keep_spacing: bool,
    /// Whether rings may vary in width, to fill the area evenly.
    pub vary_width: bool,
    /// Lines side by side that make up one.
    pub multiline: u32,
    pub anchor: f64,
    pub anchor_max: f64,
    /// Direction of the lines on the first of two alternating layers, in radians.
    pub angle: f64,
    /// Whether the settings give the angle for each layer.
    pub fixed_angle: bool,
    /// Whether not to turn the lines on every other layer.
    pub keep_direction: bool,
    /// The direction of a bridge, which comes before all of the above.
    pub bridge_angle: Option<f64>,
    /// Bounds of what the pattern goes through unbroken: the object, or a separate body.
    pub bounds: Rect,
    /// Counted from the bed, with a raft.
    pub layer: u32,
    /// Layers that the lines fill in height.
    pub thickness: u32,
    /// Top of the layer in mm.
    pub z: f64,
    pub layer_height: f64,
    /// Top of the layer above the bottom of the model, in mm.
    pub model_z: f64,
    /// For patterns that follow the surface of the model.
    pub octree: Option<&'a Octree>,
    /// The branches of lightning infill on this layer.
    pub branches: Option<&'a Lines>,
    /// For infill that gets sparser inside.
    pub depth: Option<&'a Field>,
    pub smoothing: Smoothing,
    pub order: SurfaceFillOrder,
    /// What a pattern with a center is centered on, if it is not sparse infill.
    pub surface_center: Option<SurfaceCenter>,
    /// Whether to end with the spiral in the middle, for flow calibration.
    pub spiral_last: bool,
    /// How far lines may be off a curve.
    pub resolution: f64,
    /// Diameter of the smallest nozzle.
    pub nozzle: f64,
    /// Between the ends of a loop.
    pub gap: f64,
    /// Settings of single patterns.
    pub config: &'a SparseInfill,
}

/// The lines of a filled area.
#[derive(Default)]
pub(crate) struct Filled {
    pub lines: Lines,
    /// Lines with a width of their own at every point.
    pub thick: Vec<ThickPolyline>,
}

impl Filled {
    pub fn clear(&mut self) {
        self.lines.clear();
        self.thick.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty() && self.thick.is_empty()
    }
}

/// Working memory for filling.
#[derive(Default)]
pub(crate) struct Scratch {
    pub hatch: Hatch,
    pub workspace: Workspace,
    pub pieces: Pieces,
    pub lines: Lines,
    pub spare: Lines,
    pub arachne: Arachne,
}

impl Scratch {
    /// One for each thread, see [`Arachne::sharing`].
    pub fn sharing(repeats: &Arc<Repeats>) -> Self {
        Self { arachne: Arachne::sharing(repeats), ..Self::default() }
    }
}

impl Request<'_> {
    // Orca: FillBase.hpp::FillParams::full_infill
    pub fn is_full(&self) -> bool {
        self.density > 0.9999
    }

    /// How the pattern grows inwards, given the frequency of its waves for a density.
    pub fn growth(&self, frequency: impl Fn(f64) -> f64) -> Growth {
        let interior = self.config.adaptive.interior_density.fraction().max(0.01);
        Growth {
            ratio: frequency(interior) / frequency(self.density),
            gradient: self.config.adaptive.gradient,
        }
    }

    pub fn links(&self) -> Links {
        Links { spacing: self.spacing, anchor: self.anchor, max: self.anchor_max, multiline: self.multiline }
    }

    pub fn center(&self) -> Point {
        self.bounds.center()
    }

    /// Distance between the lines of a pattern with lines in one direction.
    pub fn distance(&self) -> f64 {
        self.spacing * f64::from(self.multiline) / self.density
    }

    /// The layer among those that have lines of this thickness.
    pub fn thick_layer(&self) -> u32 {
        self.layer / self.thickness.max(1)
    }

    /// The direction of lines on this layer, in radians against the y axis of a pattern with upright lines.
    // Orca: FillBase.cpp::Fill::_infill_direction, _layer_angle
    pub fn direction(&self) -> f64 {
        use InfillPattern as P;
        let turns = !matches!(
            self.pattern,
            P::AlignedRectilinear
                | P::Grid
                | P::LateralLattice
                | P::Triangles
                | P::TriHexagon
                | P::Cubic
                | P::QuarterCubic
                | P::LateralHoneycomb
                | P::HilbertCurve
                | P::ArchimedeanChords
                | P::OctagramSpiral
        );
        let turn = match self.pattern {
            _ if self.keep_direction => 0.0,
            P::Honeycomb => FRAC_PI_3 * f64::from(self.thick_layer() % 3),
            _ if turns && !self.fixed_angle => FRAC_PI_2 * f64::from(self.thick_layer() % 2),
            _ => 0.0,
        };
        self.bridge_angle.unwrap_or(self.angle + turn) + FRAC_PI_2
    }

    /// Bounds in which the pattern covers the object, however it is turned.
    // Orca: FillBase.cpp::Fill::extended_object_bounding_box
    pub fn turned_bounds(&self) -> Rect {
        let half = 0.5 * self.bounds.size().x.max(self.bounds.size().y) as f64 * std::f64::consts::SQRT_2;
        Rect::from_points([self.center()]).inflated(half.round())
    }
}

/// The largest multiple of `step` from `origin` on that is not above `x`.
// Orca: Point.cpp::align_to_grid
pub(crate) fn align(x: i64, step: i64, origin: i64) -> i64 {
    origin + (x - origin).div_euclid(step) * step
}

/// Fills an area, and appends the lines to `out`. Returns the spacing used, which can differ for solid areas.
// Orca: FillBase.cpp::Fill::new_from_type, Fill::fill_surface
pub(crate) fn fill(request: &Request<'_>, scratch: &mut Scratch, filled: &mut Filled) -> f64 {
    use InfillPattern as P;
    if let Some(field) = request.depth.filter(|field| field.mode == AdaptiveInfillMode::SteppedShells) {
        return stepped_shells(request, field, scratch, filled);
    }
    let strands = request.multiline > 1 && !request.is_full();
    let out = &mut filled.lines;
    match request.pattern {
        P::Monotonic => return straight::by_lines(request, straight::Style::Monotonic, scratch, out),
        P::MonotonicLine => return straight::by_lines(request, straight::Style::MonotonicLine, scratch, out),
        P::ZigZag => return steady(request, 0.0, scratch, out),
        P::CrossZag | P::LockedZag => {
            // Even and odd layers shift to opposite sides.
            let shift = mm_to_units_f64(request.config.shift_step) * f64::from(request.layer / 2);
            return steady(
                request,
                if request.layer.is_multiple_of(2) { -shift } else { shift },
                scratch,
                out,
            );
        }
        P::Rectilinear | P::AlignedRectilinear if !strands => {
            return straight::by_lines(request, straight::Style::Zigzag, scratch, out);
        }
        P::Rectilinear | P::AlignedRectilinear => {
            straight::by_sweeps(request, 1.0, &[(0.0, 0.0)], scratch, out)
        }
        P::Grid | P::Triangles | P::TriHexagon | P::Cubic if strands => strands::fill(request, scratch, out),
        P::Grid => straight::grid(request, scratch, out),
        P::Triangles => straight::triangles(request, scratch, out),
        P::TriHexagon => straight::tri_hexagon(request, scratch, out),
        P::Cubic => straight::cubic(request, scratch, out),
        P::QuarterCubic => straight::quarter_cubic(request, scratch, out),
        P::LateralLattice => straight::lateral_lattice(request, scratch, out),
        P::LateralHoneycomb => straight::lateral_honeycomb(request, scratch, out),
        P::Concentric => rings::concentric(request, scratch, out, &mut filled.thick),
        P::SpiralInset => rings::spiral(request, scratch, &mut filled.thick),
        P::HilbertCurve | P::ArchimedeanChords | P::OctagramSpiral => {
            plane_paths::fill(request, scratch, out)
        }
        P::Honeycomb => curves::honeycomb(request, scratch, out),
        P::Honeycomb3d => curves::honeycomb_3d(request, scratch, out),
        P::CrossHatch => curves::cross_hatch(request, scratch, out),
        P::Gyroid => curves::gyroid(request, scratch, out),
        P::TpmsD => curves::diamond(request, scratch, out),
        P::TpmsFk => curves::fischer_koch(request, scratch, out),
        P::AdaptiveCubic | P::SupportCubic => adaptive::fill(request, scratch, out),
        P::Lightning => lightning(request, scratch, out),
        P::Line => return curves::line(request, scratch, out),
    }
    request.spacing
}

/// Fills an area that is too narrow for the pattern.
pub(crate) fn fill_narrow(request: &Request<'_>, scratch: &mut Scratch, filled: &mut Filled) {
    rings::narrow(request, scratch, &mut filled.thick);
}

/// Zigzags that lie on top of each other on all layers, or `shift` apart.
fn steady(request: &Request<'_>, shift: f64, scratch: &mut Scratch, out: &mut Lines) -> f64 {
    let style = straight::Style::Steady { shift };
    if !request.config.symmetric_y {
        return straight::by_lines(request, style, scratch, out);
    }
    let (mut area, x) = (request.area.to_owned(), request.center().x);
    mirror(&mut area, x);
    let first = out.len();
    let spacing = straight::by_lines(&Request { area: area.as_ref(), ..*request }, style, scratch, out);
    out.points_from_mut(first).mirror_x(x);
    spacing
}

fn mirror(area: &mut ExPolygon, x: i32) {
    area.points_mut().mirror_x(x);
    area.fix_orientation();
}

/// Fills the area in rings that get sparser inwards.
// Orca: AdaptiveInfillField.cpp::fill_adaptive_infill_shells
fn stepped_shells(request: &Request<'_>, field: &Field, scratch: &mut Scratch, filled: &mut Filled) -> f64 {
    let z = request.z - 0.5 * request.layer_height;
    for (scale, shell) in depth::shells(field, &room(request), z, request.growth(|density| density)) {
        // The lines along the borders of two rings must not touch, so each ring is filled like an area of its own.
        for part in shell.iter().filter(|part| !part.offset(-0.5 * request.spacing).is_empty()) {
            fill(
                &Request { area: part, density: request.density * scale, depth: None, ..*request },
                scratch,
                filled,
            );
        }
    }
    request.spacing
}

/// Cuts the branches of the whole layer to the area.
// Orca: FillLightning.cpp::Filler::_fill_surface_single
fn lightning(request: &Request<'_>, scratch: &mut Scratch, out: &mut Lines) {
    let Some(branches) = request.branches else { return };
    let room = room(request);
    let Scratch { pieces, lines, spare, .. } = scratch;
    spare.clear();
    shorten_ends(branches, 0.5 * request.spacing, spare);
    lines.clear();
    spare.clip(&mut room.path_clipper(), Keep::Inside, pieces, lines);
    // Branches are longer than the lines of other patterns, so rounding must not move them into the next ones, nor out
    // of their strands.
    let width = request.spacing * f64::from(request.multiline);
    let apart = if request.multiline > 1 { width } else { width / request.density };
    Smoothing { max_reach: 0.5 * apart, ..request.smoothing }.apply(lines);
    make_strands(lines, request.multiline, request.spacing);
    finish(request, &room, 0.0, scratch, out);
}

/// The skin and the core of an area, which overlap to lock into each other.
// Orca: FillRectilinear.cpp::FillLockedZag::fill_surface_locked_zag
pub(crate) fn skin_and_core(request: &Request<'_>) -> [MultiPolygon; 2] {
    let inside = request.area.offset(-mm_to_units_f64(request.config.skin.depth));
    let core = inside.offset(mm_to_units_f64(request.config.skin.lock_depth)).intersection(&request.area);
    [request.area.difference(&inside), core]
}

/// The part of the area where the middle of a line may be, or all of it if that is nothing.
fn room(request: &Request<'_>) -> MultiPolygon {
    let mut room = request.area.offset(-0.5 * request.spacing);
    if room.is_empty() {
        room = request.area.merged();
    }
    start_after_lowest_corner(&mut room);
    room
}

/// Lets each ring start after its lowest corner, or after the last of them.
///
/// Where links along the walls are equally long, the order along the ring decides which lines a pattern joins. That
/// should not depend on how the area was made.
// Orca: Clipper2 returns its rings like this.
fn start_after_lowest_corner(area: &mut MultiPolygon) {
    let sizes: Vec<usize> = area.rings().map(|ring| ring.len()).collect();
    let mut rest = area.points_mut();
    for size in sizes {
        let (ring, others) = rest.split_at_mut(size);
        rest = others;
        let Some(low) = ring.iter().map(|p| p.y).min() else { continue };
        let last = (0..size).find(|&i| ring[i].y == low && ring[(i + 1) % size].y != low).unwrap_or(0);
        ring.rotate_left((last + 1) % size);
    }
}

/// Cuts lines to `room` and links them along its outline. Lines and room may have been turned by `rotation` before.
fn finish(
    request: &Request<'_>,
    room: &MultiPolygon,
    min_length: f64,
    scratch: &mut Scratch,
    out: &mut Lines,
) {
    let Scratch { pieces, lines, spare, .. } = scratch;
    spare.clear();
    lines.clip(&mut room.path_clipper(), Keep::Inside, pieces, spare);
    if request.multiline > 1
        && matches!(request.pattern, InfillPattern::LateralLattice | InfillPattern::LateralHoneycomb)
    {
        straight::remove_doubled(spare, request.spacing);
    }
    join_cut_strands(spare, request.multiline);
    if matches!(request.pattern, InfillPattern::Gyroid | InfillPattern::TpmsD | InfillPattern::TpmsFk) {
        // Closed lines were cut where they start.
        join_close_ends(spare, f64::from(EPSILON), true);
    }
    if min_length > 0.0 {
        spare.retain(|line| line.length() >= min_length);
    }
    if !spare.is_empty() {
        connect(spare, room, request.links(), out);
    }
}

#[cfg(test)]
mod tests {
    use rslicer_geometry::{Point, Polygon, Rect};

    use super::*;

    #[test]
    fn rings_start_after_their_lowest_corner() {
        let square =
            |size: i32| Polygon::from(Rect::new(Point::new(-size, -size), Point::new(size, size))).merged();
        let mut area = square(100_000).difference(&square(50_000));
        for turns in 0..4 {
            area.points_mut()[..4].rotate_left(turns);
            start_after_lowest_corner(&mut area);
            let starts: Vec<Point> = area.rings().map(|ring| ring[0]).collect();
            assert_eq!(starts, [Point::new(100_000, 100_000), Point::new(-50_000, 50_000)]);
        }
    }
}
