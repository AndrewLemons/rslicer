//! Patterns of straight lines across the whole area.
// Orca: FillRectilinear.cpp

use std::f64::consts::{FRAC_1_SQRT_2, FRAC_PI_2, FRAC_PI_3};

use rslicer_geometry::{EPSILON, Point, PointGrid, PointsExt, Rotation};

use super::{Request, Scratch, align, finish, make_strands, mm_to_units_f64, room};
use crate::hatch::{Outlines, separate_lines};
use crate::lines::Lines;
use crate::scan::Scan;

/// How lines are joined at their ends.
#[derive(Clone, Copy)]
pub(super) enum Style {
    /// Always to the nearest.
    Zigzag,
    /// The same way on every layer, so that lines form walls.
    Steady {
        /// Moves the lines aside, in units.
        shift: f64,
    },
    /// Strictly from one side to the other.
    Monotonic,
    /// Likewise, but every line on its own.
    MonotonicLine,
}

/// Fills an area with a zigzag of parallel lines, and returns their spacing.
// Orca: FillRectilinear.cpp::fill_surface_by_lines
pub(super) fn by_lines(request: &Request<'_>, style: Style, scratch: &mut Scratch, out: &mut Lines) -> f64 {
    let angle = request.direction();
    let rotation = Rotation::new(angle);
    let spacing = request.spacing;
    let outlines =
        Outlines::new(request.area, rotation, -0.05 * spacing, inner_offset(spacing), &mut scratch.workspace);
    if outlines.is_empty() {
        return spacing;
    }
    let own = outlines.bounds;
    let center = request.center().rotated(rotation.inverse());
    let bounds = match style {
        Style::Steady { .. } => request.turned_bounds().translated(center - request.center()),
        _ => own,
    };
    let mut step = (spacing / request.density) as i64;
    let mut start = i64::from(bounds.min.x);
    let mut used = spacing;
    if request.is_full() && !request.keep_spacing {
        step = even_spacing(own.size().x, step);
        used = step as f64;
    } else {
        start = align(start, step, center.x.into());
    }
    let mut scan = lines_between(start, bounds.max.x.into(), step, request.is_full());
    if let Style::Steady { shift } = style {
        // Lines alternate between up and down, so only a shift by two of them changes nothing.
        let lines = (shift / step as f64) as i64;
        let odd = lines.rem_euclid(2);
        scan.start += shift as i64 - (lines - odd) * step;
        scan.count += odd as usize;
    }

    let connect = !request.links().are_off();
    let lines = &mut scratch.lines;
    lines.clear();
    match style {
        Style::Zigzag => scratch.hatch.zigzag(&outlines, scan, connect, false, lines),
        Style::Steady { .. } => scratch.hatch.zigzag(&outlines, scan, connect, true, lines),
        Style::Monotonic => scratch.hatch.monotonic(&outlines, scan, connect, lines),
        Style::MonotonicLine => scratch.hatch.monotonic(&outlines, scan, false, lines),
    }
    lines.points_mut().rotate(rotation);
    out.append(lines);
    used
}

/// Solid lines begin half a line inside.
fn lines_between(start: i64, end: i64, step: i64, solid: bool) -> Scan {
    let count = (end - start + step - 1) / step;
    let inside = if solid { (step + i64::from(EPSILON)) / 2 } else { 0 };
    Scan { start: start + inside, step, count: count.max(0) as usize }
}

/// How far the outline that lines turn along is from the area. The first and last line lie half a line inside, and
/// rounding must not make them miss it.
fn inner_offset(spacing: f64) -> f64 {
    f64::from(EPSILON) - 0.5 * spacing
}

/// Widens the distance between solid lines so that they fill a width evenly.
///
/// Areas next to narrow ones are a whole number of lines wide, give or take a unit. The reference loses a line there.
// Orca: FillBase.cpp::Fill::_adjust_solid_spacing
pub(super) fn even_spacing(width: i64, distance: i64) -> i64 {
    match (width + i64::from(EPSILON)) / distance {
        0 => distance,
        intervals => (width / intervals).min((1.2 * distance as f64) as i64),
    }
}

/// Fills an area with lines in several directions, given as angle and shift aside. All together have the density of the
/// request times `density`.
// Orca: FillRectilinear.cpp::fill_surface_by_multilines
pub(super) fn by_sweeps(
    request: &Request<'_>,
    density: f64,
    sweeps: &[(f64, f64)],
    scratch: &mut Scratch,
    out: &mut Lines,
) {
    let width = f64::from(request.multiline) * request.spacing;
    let step = (width * sweeps.len() as f64 / (request.density * density)) as i64;
    // Lines go further than needed, so that strands made from them do so too.
    let mut grown = std::mem::take(&mut scratch.workspace);
    let mut area = rslicer_geometry::MultiPolygon::new();
    grown.offset(&request.area, 0.5 * width, rslicer_geometry::MITER, &mut area);
    scratch.workspace = grown;

    let own: rslicer_geometry::MultiPolygon = std::iter::once(request.area).collect();
    let margin = request.spacing as i64 + i64::from(EPSILON);
    scratch.lines.clear();
    let direction = request.direction();
    for &(angle, shift) in sweeps {
        let rotation = Rotation::new(direction + angle);
        let back = rotation.inverse();
        let mut turned = area.clone();
        turned.points_mut().rotate(back);
        let bounds = own.points().bounds_rotated(back);
        let origin = i64::from(request.center().rotated(back).x) - (shift as i64).rem_euclid(step);
        let start = align(bounds.min.x.into(), step, origin);
        let count = (i64::from(bounds.max.x) - start + step - 1) / step;
        let within = i64::from(bounds.min.x) + margin..=i64::from(bounds.max.x) - margin;
        let scan = Scan { start, step, count: count.max(0) as usize };
        let lines = &mut scratch.lines;
        separate_lines(&turned, scan, within, &mut scratch.hatch, |line| {
            lines.push(&line.map(|p| p.rotated(rotation)))
        });
    }
    make_strands(&mut scratch.lines, request.multiline, request.spacing);
    finish(request, &room(request), 0.0, scratch, out);
}

/// Removes lines whose middle lies on that of another, where two directions meet.
// Orca: FillRectilinear.cpp::remove_overlapped
pub(super) fn remove_doubled(lines: &mut Lines, spacing: f64) {
    let mut middles = PointGrid::new((0.75 * spacing) as i32);
    lines.retain(|line| {
        let middle = Point::from_f64(0.5 * (line[0].as_f64() + line[line.len() - 1].as_f64()));
        let is_new = middles.nearest(middle).is_none();
        if is_new {
            middles.insert(middle, ());
        }
        is_new
    });
}

pub(super) fn grid(request: &Request<'_>, scratch: &mut Scratch, out: &mut Lines) {
    by_sweeps(request, 1.0, &[(0.0, 0.0), (FRAC_PI_2, 0.0)], scratch, out);
}

pub(super) fn triangles(request: &Request<'_>, scratch: &mut Scratch, out: &mut Lines) {
    by_sweeps(request, 1.0, &[(0.0, 0.0), (FRAC_PI_3, 0.0), (2.0 * FRAC_PI_3, 0.0)], scratch, out);
}

// Orca: FillRectilinear.cpp::FillStars
pub(super) fn tri_hexagon(request: &Request<'_>, scratch: &mut Scratch, out: &mut Lines) {
    let shift = 1.5 * request.distance();
    by_sweeps(request, 1.0, &[(0.0, 0.0), (FRAC_PI_3, 0.0), (2.0 * FRAC_PI_3, shift)], scratch, out);
}

/// Cubes standing on a corner.
pub(super) fn cubic(request: &Request<'_>, scratch: &mut Scratch, out: &mut Lines) {
    let shift = mm_to_units_f64(request.z) * FRAC_1_SQRT_2;
    by_sweeps(request, 1.0, &[(0.0, shift), (FRAC_PI_3, -shift), (2.0 * FRAC_PI_3, shift)], scratch, out);
}

/// Tetrahedra and octahedra.
pub(super) fn quarter_cubic(request: &Request<'_>, scratch: &mut Scratch, out: &mut Lines) {
    let half_line = 0.5 * request.spacing * f64::from(request.multiline);
    let period = 4.0 * request.distance();
    let shift = |phase: f64| {
        let shift = (FRAC_1_SQRT_2 * (mm_to_units_f64(request.z) + phase * period * 2.0)).rem_euclid(period);
        // Lines move to both sides, but never get too close to each other.
        shift.min(period - shift).min(0.5 * period - half_line).max(half_line)
    };
    let (a, b) = (shift(0.0), shift(0.5));
    by_sweeps(request, 1.0, &[(0.0, a), (0.0, -a), (FRAC_PI_2, b), (FRAC_PI_2, -b)], scratch, out);
}

/// Two walls that lean to the sides.
pub(super) fn lateral_lattice(request: &Request<'_>, scratch: &mut Scratch, out: &mut Lines) {
    let infill = request.config;
    let shift = |angle: f64| angle.to_radians().tan() * mm_to_units_f64(request.z);
    let sweeps = [infill.lateral_lattice_angle_1, infill.lateral_lattice_angle_2]
        .map(|angle| (FRAC_PI_2, shift(angle)));
    by_sweeps(request, 1.0, &sweeps, scratch, out);
}

/// Honeycombs lying on their side.
// Orca: FillRectilinear.cpp::FillLateralHoneycomb
pub(super) fn lateral_honeycomb(request: &Request<'_>, scratch: &mut Scratch, out: &mut Lines) {
    // A third of the height has half as many lines as the rest.
    let mean = 4.0 / 3.0;
    let half_period = 0.5 * mean * request.distance();
    let period = 3.0 * half_period / request.config.infill_overhang_angle.to_radians().tan();
    let thirds = 3.0 * mm_to_units_f64(request.z) / period;
    let third = thirds.trunc() as i64 + 1;
    let offset = if third / 3 % 2 == 1 { half_period } else { 0.0 };
    if third % 3 != 0 {
        by_sweeps(request, 1.0 / mean, &[(FRAC_PI_2, offset)], scratch, out);
    } else {
        let apart = (1.0 - thirds.fract()) * half_period;
        let sweeps = [(FRAC_PI_2, offset - apart), (FRAC_PI_2, offset + apart)];
        by_sweeps(request, 2.0 / mean, &sweeps, scratch, out);
    }
}

#[cfg(test)]
mod tests {
    use rslicer_geometry::{AreaOps, Polygon, Rect, Workspace};

    use super::*;
    use crate::hatch::Hatch;

    #[test]
    fn solid_lines_spread_evenly() {
        assert_eq!(even_spacing(100_100, 10_000), 10_010);
        assert_eq!(even_spacing(109_000, 10_000), 10_900);
        assert_eq!(even_spacing(19_000, 10_000), 12_000, "no more than a fifth");
        assert_eq!(even_spacing(9_000, 10_000), 10_000);
    }

    #[test]
    fn widths_of_whole_lines_get_all_of_them() {
        const SPACING: i32 = 37_708;
        for count in [2, 3, 9, 10, 40] {
            for off in -8..=8 {
                let width = count * SPACING + off;
                let area = Polygon::from(Rect::new(Point::ZERO, Point::new(width, 1_000_000))).merged();
                let spacing = f64::from(SPACING);
                let outlines = Outlines::new(
                    area.get(0).unwrap(),
                    Rotation::new(0.0),
                    -0.05 * spacing,
                    inner_offset(spacing),
                    &mut Workspace::default(),
                );
                let step = even_spacing(width.into(), SPACING.into());
                let scan = lines_between(0, width.into(), step, true);
                let mut lines = Lines::default();
                Hatch::default().monotonic(&outlines, scan, false, &mut lines);
                assert_eq!(lines.iter().count(), count as usize, "{count} lines and {off} units");
            }
        }
    }
}
