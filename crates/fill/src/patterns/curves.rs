//! Patterns of curves that repeat across the whole object.

use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, PI, SQRT_2, TAU};

use rslicer_config::enums::AdaptiveInfillMode;
use rslicer_geometry::{
    ExPolygon, Path, Point, PointsExt, Rect, Rotation, Segment, SegmentTree, UNITS_PER_MM, Vector,
    glam::{DVec2, DVec3, Vec2Swizzles},
    iso_contours, mm_to_units_f64,
};

use super::{Request, Scratch, align, finish, make_strands, room};
use crate::depth::{Field, Graded};
use crate::lines::Lines;

/// Infill sampled on a grid is simplified to this, in units.
const TOLERANCE: f64 = 4000.0;
/// Between samples, in units.
const CELL: f64 = 40_000.0;

/// Generates lines around the origin, turned by `angle`, and fits them into the area.
///
/// `generate` gets the bounds to fill, which are larger than the area by `margin`. With `strands`, lines are multiplied
/// here.
fn periodic(
    request: &Request<'_>,
    angle: f64,
    margin: f64,
    strands: bool,
    scratch: &mut Scratch,
    out: &mut Lines,
    generate: impl FnOnce(Rect, &mut Lines),
) {
    let (rotation, center) = (Rotation::new(angle), request.center());
    let mut room = room(request);
    room.translate(Point::ZERO - center);
    room.points_mut().rotate(rotation.inverse());
    if room.is_empty() {
        return;
    }
    let lines = &mut scratch.lines;
    lines.clear();
    generate(room.bounds().inflated(margin), lines);
    request.smoothing.apply(lines);
    if strands {
        make_strands(lines, request.multiline, request.spacing);
    }
    let first = out.len();
    finish(request, &room, 0.8 * request.spacing, scratch, out);
    let points = out.points_from_mut(first);
    points.rotate(rotation);
    points.translate(center - Point::ZERO);
}

/// Multiples of `step` that cover a range, with their number.
fn steps(from: f64, to: f64, step: f64) -> impl Iterator<Item = (i64, f64)> {
    ((from / step).floor() as i64..=(to / step).ceil() as i64).map(move |i| (i, i as f64 * step))
}

/// Repeats one period of a line along the x axis from `from` to `to`. The last point is that of the next period.
fn repeat(period: &[DVec2], from: f64, to: f64, map: impl Fn(DVec2) -> DVec2, out: &mut Lines) {
    let length = period[period.len() - 1].x - period[0].x;
    for (_, start) in steps(from, to, length) {
        for p in &period[..period.len() - 1] {
            out.push_point(Point::from_f64(map(DVec2::new(start + p.x, p.y))));
        }
    }
    out.end_line();
}

/// Samples a function over a full turn, more densely where `is_off` says that the middle one of three points is off the
/// line between the others.
fn sample(f: impl Fn(f64) -> f64, pieces: u32, is_off: impl Fn(DVec2, DVec2, DVec2) -> bool) -> Vec<DVec2> {
    let at = |x: f64| DVec2::new(x, f(x));
    let mut out = vec![at(0.0)];
    for i in 1..=pieces {
        let mut open = vec![at(TAU * f64::from(i) / f64::from(pieces))];
        while let Some(&end) = open.last() {
            let start = out[out.len() - 1];
            let middle = at(0.5 * (start.x + end.x));
            if open.len() < 24 && is_off(start, middle, end) {
                open.push(middle);
            } else {
                out.push(end);
                open.pop();
            }
        }
    }
    out
}

// Orca: FillHoneycomb.cpp
pub(super) fn honeycomb(request: &Request<'_>, scratch: &mut Scratch, out: &mut Lines) {
    let width = request.spacing * f64::from(request.multiline);
    let distance = request.distance();
    let side = 2.0 * distance / 3_f64.sqrt();
    let rise = distance / 3_f64.sqrt();
    // Walls of neighbouring cells lie side by side.
    let (near, far) = (width / 2.0, distance - width / 2.0);
    let bend = width / 2.0 / 3_f64.sqrt();
    // The pattern turns about the center of a cell.
    let pivot = DVec2::new(distance, side);
    let angle = -request.direction();
    let shift = DVec2::from_angle(-angle).rotate(pivot) - pivot;
    periodic(request, angle, width, true, scratch, out, |bounds, lines| {
        let (min, max) = (bounds.min.as_f64() - shift, bounds.max.as_f64() - shift);
        for (i, x) in steps(min.x - distance, max.x, distance) {
            // Every other column is mirrored.
            let (a, b) = if i % 2 == 0 { (far, near) } else { (distance - far, distance - near) };
            let wall = [
                DVec2::new(bend, a),
                DVec2::new(rise - bend, b),
                DVec2::new(rise + side + bend, b),
                DVec2::new(2.0 * rise + side - bend, a),
                DVec2::new(2.0 * (rise + side) + bend, a),
            ];
            repeat(&wall, min.y - side, max.y + side, |p| DVec2::new(x + p.y, p.x) + shift, lines);
        }
    });
}

/// How much further the lines of the gyroid run than straight ones.
const GYROID_DENSITY: f64 = 2.44;

// Orca: FillGyroid.cpp
pub(super) fn gyroid(request: &Request<'_>, scratch: &mut Scratch, out: &mut Lines) {
    let margin = request.spacing * f64::from(request.multiline);
    let frequency = |density: f64| density * GYROID_DENSITY / margin;
    if let Some(field) = request.depth {
        let surface = |p: DVec3| p.x.sin() * p.y.cos() + p.y.sin() * p.z.cos() + p.z.sin() * p.x.cos();
        return graded(request, field, surface, frequency, scratch, out);
    }
    let density = request.density * GYROID_DENSITY / f64::from(request.multiline);
    let scale = request.spacing / density;
    let angle = request.angle - FRAC_PI_4;
    let z = mm_to_units_f64(request.z);
    if request.config.gyroid_optimized && request.config.adaptive_infill_mode == AdaptiveInfillMode::Disabled
    {
        // Shorter in height, so that the walls do not buckle.
        let flatness = mm_to_units_f64(request.layer_height) / margin;
        let squeeze = ((1.0 / density.max(0.1)).sqrt() / (1.0 + flatness).sqrt()).clamp(1.0, 2.0);
        let (sin_z, cos_z) = (squeeze * z / scale).sin_cos();
        let (sin_z, cos_z) = (sin_z as f32, cos_z as f32);
        periodic(request, angle, margin + CELL, true, scratch, out, |bounds, lines| {
            contours(bounds, scale, lines, |[sin_x, cos_x], [sin_y, cos_y]| {
                sin_x * cos_y + sin_y * cos_z + sin_z * cos_x
            });
        });
        return;
    }
    let (sin, cos) = (z / scale).sin_cos();
    let upright = sin.abs() <= cos.abs();
    let tolerance = (request.spacing / 2.0).min(mm_to_units_f64(0.2)) / scale;
    let is_off = |a: DVec2, b: DVec2, c: DVec2| (b - a).perp_dot(b - c).abs() > tolerance * tolerance;
    let waves = [upright, !upright].map(|odd| sample(|x| gyroid_wave(x, sin, cos, upright, !odd), 4, is_off));
    // Lines start away from the center, where the reference has them.
    let origin = DVec2::splat(-10.0 * request.spacing);
    periodic(request, angle, margin, true, scratch, out, |bounds, lines| {
        let along = |p: DVec2| if upright { p.yx() } else { p };
        let min = along((bounds.min.as_f64() - origin) / scale);
        let max = along((bounds.max.as_f64() - origin) / scale);
        for (i, y) in steps(min.y - TAU, max.y + PI, PI) {
            let place = |p: DVec2| along(DVec2::new(p.x, p.y + y)) * scale + origin;
            repeat(
                &waves[usize::from(i.rem_euclid(2) == 1) ^ usize::from(upright)],
                min.x,
                max.x,
                place,
                lines,
            );
        }
    });
}

/// A line of the gyroid where it cuts a layer.
fn gyroid_wave(x: f64, sin: f64, cos: f64, upright: bool, flip: bool) -> f64 {
    let (a, b, c) = if upright {
        let x = x + if cos < 0.0 { TAU } else { PI };
        (x.sin(), -cos, sin * (x + if flip { PI } else { 0.0 }).cos())
    } else {
        let x = x + if sin < 0.0 { PI } else { 0.0 };
        (x.cos(), -sin, cos * (x + if flip { 0.0 } else { PI }).sin())
    };
    let r = a.hypot(b);
    let sum = (a / r).asin() + (c / r).clamp(-1.0, 1.0).asin();
    sum + if upright { PI } else { FRAC_PI_2 }
}

/// Lines of a pattern that gets sparser towards the middle of the object. `frequency` gives the radians per unit of the
/// function for a density.
// Orca: AdaptiveInfillField.cpp::make_adaptive_tpms
fn graded(
    request: &Request<'_>,
    field: &Field,
    surface: fn(DVec3) -> f64,
    frequency: impl Fn(f64) -> f64,
    scratch: &mut Scratch,
    out: &mut Lines,
) {
    let angle = request.angle - FRAC_PI_4;
    let origin = request.center().as_f64() / UNITS_PER_MM;
    let growth = request.growth(&frequency);
    let graded =
        Graded::new(field, surface, frequency(request.density) * UNITS_PER_MM, growth, origin, angle);
    let z = request.z - 0.5 * request.layer_height;
    let margin = request.spacing * f64::from(request.multiline + 1) + CELL;
    // Narrower loops would be blobs.
    let min_length = TAU * request.spacing;
    periodic(request, angle, margin, true, scratch, out, |bounds, lines| {
        let (start, columns, rows) = samples(bounds);
        trace(start, [columns, rows], min_length, lines, |column, row| {
            let p = start + CELL * DVec2::new(column as f64, row as f64);
            graded.value((p / UNITS_PER_MM).extend(z)) as f32
        });
    });
}

/// Where the samples of an area begin, and how many there are. They are at the same places for all areas.
fn samples(bounds: Rect) -> (DVec2, usize, usize) {
    let start = (bounds.min.as_f64() / CELL).floor() * CELL;
    let size = ((bounds.max.as_f64() - start) / CELL).ceil().max(DVec2::ZERO);
    (start, size.x as usize + 1, size.y as usize + 1)
}

/// Lines where a field of sines and cosines of x and y is zero. `scale` is the length of a radian.
fn contours(bounds: Rect, scale: f64, out: &mut Lines, field: impl Fn([f32; 2], [f32; 2]) -> f32) {
    let (start, columns, rows) = samples(bounds);
    let table = |start: f64, count: usize| -> Vec<[f32; 2]> {
        (0..count)
            .map(|i| {
                let (sin, cos) = ((start + i as f64 * CELL) / scale).sin_cos();
                [sin as f32, cos as f32]
            })
            .collect()
    };
    let (xs, ys) = (table(start.x, columns), table(start.y, rows));
    trace(start, [columns, rows], 0.0, out, |column, row| field(xs[column], ys[row]));
}

/// Lines where a sampled field is zero, without closed ones shorter than `min_length`.
fn trace(
    start: DVec2,
    [columns, rows]: [usize; 2],
    min_length: f64,
    out: &mut Lines,
    field: impl Fn(usize, usize) -> f32,
) {
    let found = iso_contours(columns, rows, 0.0, field);
    let mut simple = Vec::new();
    let open = found.open.iter().map(|line| (line, false));
    for (line, closed) in open.chain(found.closed.iter().map(|line| (line, true))) {
        let first = closed.then(|| line[0]);
        let points: Vec<Point> =
            line.iter().copied().chain(first).map(|p| Point::from_f64(start + p * CELL)).collect();
        simple.clear();
        rslicer_geometry::simplify_path_into(&points, TOLERANCE, &mut simple);
        if !closed || Path::new(&simple).length() >= min_length {
            out.push(&simple);
        }
    }
}

/// The Schwarz diamond surface.
// Orca: FillTpmsD.cpp
pub(super) fn diamond(request: &Request<'_>, scratch: &mut Scratch, out: &mut Lines) {
    let frequency = |density: f64| density * 2.1 / (request.spacing * f64::from(request.multiline));
    if let Some(field) = request.depth {
        let surface = |p: DVec3| p.x.sin() * p.y.sin() * p.z.sin() - p.x.cos() * p.y.cos() * p.z.cos();
        return graded(request, field, surface, frequency, scratch, out);
    }
    let scale = 1.0 / frequency(request.density);
    let tolerance = (request.spacing / 2.0).min(mm_to_units_f64(0.1)) / scale;
    // Along u = x - y and v = x + y, the surface is a cos(u) = b cos(v), so one of them is a function of the other.
    let (sin, cos) = (mm_to_units_f64(request.z) / scale).sin_cos();
    let (mut a, mut b) = (sin - cos, sin + cos);
    let swap = a.abs() > b.abs();
    if swap {
        std::mem::swap(&mut a, &mut b);
    }
    let is_off = |a: DVec2, b: DVec2, c: DVec2| (b.y - 0.5 * (a.y + c.y)).abs() > tolerance;
    let wave = sample(|u| (a / b * u.cos()).clamp(-1.0, 1.0).acos(), 16, is_off);
    let margin = request.spacing * f64::from(request.multiline);
    periodic(request, request.angle - FRAC_PI_4, margin, true, scratch, out, |bounds, lines| {
        let (min, max) = (bounds.min.as_f64() / scale, bounds.max.as_f64() / scale);
        let (mut u, mut v) = ([min.x - max.y, max.x - min.y], [min.x + min.y, max.x + max.y]);
        if swap {
            std::mem::swap(&mut u, &mut v);
        }
        for (_, shift) in steps(v[0] - PI, v[1] + PI, TAU) {
            for side in [1.0, -1.0] {
                let place = |p: DVec2| {
                    let v = side * p.y + shift;
                    let y = if swap { p.x - v } else { v - p.x };
                    DVec2::new(p.x + v, y) * (0.5 * scale)
                };
                repeat(&wave, u[0], u[1], place, lines);
            }
        }
    });
}

/// The Fischer-Koch S surface.
// Orca: FillTpmsFK.cpp
pub(super) fn fischer_koch(request: &Request<'_>, scratch: &mut Scratch, out: &mut Lines) {
    let width = request.spacing * f64::from(request.multiline);
    let frequency = |density: f64| TAU * density.min(0.9) / (4.18 * width);
    if let Some(field) = request.depth {
        let surface = |p: DVec3| {
            (2.0 * p.x).cos() * p.y.sin() * p.z.cos()
                + (2.0 * p.y).cos() * p.z.sin() * p.x.cos()
                + (2.0 * p.z).cos() * p.x.sin() * p.y.cos()
        };
        return graded(request, field, surface, frequency, scratch, out);
    }
    let scale = 1.0 / frequency(request.density);
    let (sin_z, cos_z) = (mm_to_units_f64(request.z) / scale).sin_cos();
    let (sin_z, cos_z) = (sin_z as f32, cos_z as f32);
    let double = |[sin, cos]: [f32; 2]| cos * cos - sin * sin;
    let angle = request.angle - FRAC_PI_4;
    periodic(request, angle, width + request.spacing, true, scratch, out, |bounds, lines| {
        contours(bounds, scale, lines, |x, y| {
            double(x) * y[0] * cos_z + double(y) * sin_z * x[1] + double([sin_z, cos_z]) * x[0] * y[1]
        });
    });
}

/// Lines in one direction for some layers, then in the other one, with waves in between that lead over.
// Orca: FillCrossHatch.cpp
pub(super) fn cross_hatch(request: &Request<'_>, scratch: &mut Scratch, out: &mut Lines) {
    let density = request.density;
    let grid = request.distance() * if density < 0.999 { 1.08 } else { 1.0 };
    let ratio = if density < 0.3 { (1.0 - (-5.0 * density).exp()).clamp(0.2, 1.0) } else { 1.0 };
    let (turning, straight) = (0.4 * grid, ratio * grid);
    let period = turning + straight;
    // Starts in the middle of straight lines, which hold better on the bed.
    let z = mm_to_units_f64(request.z) + straight / 2.0 + turning;
    let within = z.rem_euclid(period) - straight;
    let mut upright = z.rem_euclid(2.0 * period) < period;
    let progress = within / turning;
    if progress >= 0.5 {
        upright = !upright;
    }
    let along = |p: DVec2| if upright { p.yx() } else { p };
    periodic(request, request.angle, 2.0 * request.spacing, true, scratch, out, |bounds, lines| {
        let (min, max) = (along(bounds.min.as_f64()), along(bounds.max.as_f64()));
        if within < 0.0 {
            for (_, y) in steps(min.y, max.y, grid) {
                lines.push(&[min.x, max.x].map(|x| Point::from_f64(along(DVec2::new(x, y)))));
            }
            return;
        }
        // Waves overlap a bit with the lines below and above.
        let height =
            if progress < 0.5 { 2.0 * (progress + 0.1) } else { 2.0 * (1.1 - progress) } * grid / 4.0;
        let wave = [
            DVec2::new(0.5 * grid - height, height),
            DVec2::new(0.5 * grid + height, height),
            DVec2::new(1.5 * grid - height, -height),
            DVec2::new(1.5 * grid + height, -height),
            DVec2::new(2.5 * grid - height, height),
        ];
        for (i, y) in steps(min.y - grid, max.y + grid, grid) {
            let shift = DVec2::new(if i % 2 == 0 { 0.0 } else { grid }, y);
            repeat(&wave, min.x - 2.0 * grid, max.x + grid, |p| along(p + shift), lines);
        }
    });
}

/// Truncated octahedra.
// Orca: Fill3DHoneycomb.cpp
pub(super) fn honeycomb_3d(request: &Request<'_>, scratch: &mut Scratch, out: &mut Lines) {
    let layer_height = mm_to_units_f64(request.layer_height);
    let mut stretch = SQRT_2;
    let mut grid = request.distance() * (stretch + 1.0) / 2.0;
    let mut layers = (2.0 * grid / (stretch * layer_height) + 0.05).floor();
    if request.density > 0.42 || layers < 2.0 {
        // Too dense for the shape: two alternating layers.
        layers = 2.0;
        grid = request.distance() * 1.1;
        stretch = 2.0 * grid / (layers * layer_height);
    }
    // Starts where the cells are widest.
    let start = grid / 2.0 + layer_height / 2.0;
    let height = |z: f64| mm_to_units_f64(z) * stretch + start;
    let slice = Octahedra { z: height(request.z), grid };
    let upright = slice.is_upright();
    let along = |p: DVec2| if upright { p.yx() } else { p };
    let spacing = request.spacing;

    periodic(request, request.angle, 5.0 * spacing, false, scratch, out, |bounds, lines| {
        let (min, max) = (along(bounds.min.as_f64()), along(bounds.max.as_f64()));
        let bulge = triangle_wave(slice.z, grid) / 2.0;
        let half = bulge.abs();
        // Lines side by side run in parallel around the corners too.
        let corner = if upright { 1.0 } else { -1.0 }
            * if (slice.phase() % 0.5) < 0.25 { -1.0 } else { 1.0 }
            * (SQRT_2 - 1.0);
        for (i, y) in steps(min.y - grid, max.y + grid, grid) {
            let side = if i % 2 == 0 { -1.0 } else { 1.0 };
            for line in 0..request.multiline {
                let aside = (f64::from(line) - 0.5 * f64::from(request.multiline - 1)) * spacing;
                let bend = aside * corner * side;
                let place = |p: DVec2| along(DVec2::new(p.x, p.y + y + aside));
                if half < 1.0 {
                    lines.push(&[min.x, max.x].map(|x| Point::from_f64(place(DVec2::new(x, 0.0)))));
                    continue;
                }
                let wave = [
                    DVec2::new(half - bend, side * bulge),
                    DVec2::new(grid - half + bend, side * bulge),
                    DVec2::new(grid + half + bend, -side * bulge),
                    DVec2::new(2.0 * grid - half - bend, -side * bulge),
                    DVec2::new(2.0 * grid + half - bend, side * bulge),
                ];
                repeat(&wave, min.x - 2.0 * grid, max.x, place, lines);
            }
        }
        if request.config.infill_complete_top {
            let step = request.layer_height * f64::from(request.thickness);
            let below = |n: u32| Octahedra { z: height(request.z - step * f64::from(n)), grid }.is_upright();
            // The first layers above a turn are the tops of cells.
            if let Some(since) = (1..=request.multiline).find(|&n| below(n) != upright) {
                slice.fill_tops(request, since - 1, bounds, lines);
            }
        }
    });
}

/// A layer through the pattern at height `z`, where all are scaled so that cells are as high as wide.
struct Octahedra {
    z: f64,
    grid: f64,
}

impl Octahedra {
    fn phase(&self) -> f64 {
        ((self.z + self.grid / 2.0) / (2.0 * self.grid)).rem_euclid(1.0)
    }

    /// Whether lines run along the y axis.
    fn is_upright(&self) -> bool {
        self.phase() < 0.5
    }

    /// Covers the square tops of the cells, `since` layers after they were closed.
    // Orca: Fill3DHoneycomb.cpp::addTops
    fn fill_tops(&self, request: &Request<'_>, since: u32, bounds: Rect, out: &mut Lines) {
        let (grid, count) = (self.grid, f64::from(request.multiline));
        let half = grid / 2.0 - (triangle_wave(self.z, grid) / 2.0).abs();
        let reach = match request.multiline {
            // Reach out on the first layer, for a better hold.
            1 if since == 0 => half + request.spacing,
            1 => half,
            _ => half + request.spacing * count * (SQRT_2 - 1.0) / 2.0,
        };
        let across = half - request.spacing * (count + 1.0) / 2.0;
        // A bit denser than usual, to leave no gaps.
        let lines = (2.0 * across / (request.spacing / SQRT_2)).floor();
        if lines < 1.0 {
            return;
        }
        let step = 2.0 * across / lines;
        let upright = self.is_upright();
        let lines_upright = upright == (since % 2 == 1);
        // The reference turns the layers in between, but has them reach across the other way.
        let (across, reach) = if since.is_multiple_of(2) { (reach, across) } else { (across, reach) };
        let (min, max) = (bounds.min.as_f64(), bounds.max.as_f64());
        for (column, x) in steps(min.x - grid, max.x, grid) {
            for (row, y) in steps(min.y - grid, max.y, grid) {
                let odd = (column + row).rem_euclid(2) == 1;
                if odd == upright {
                    continue;
                }
                let middle = DVec2::new(x, y) + 0.5 * grid;
                let mut end = if odd { reach } else { -reach };
                let mut at = -across;
                while at < across + 100.0 {
                    for y in [end, -end] {
                        let p = DVec2::new(at, y);
                        out.push_point(Point::from_f64(middle + if lines_upright { p } else { p.yx() }));
                    }
                    end = -end;
                    at += step;
                }
                out.end_line();
            }
        }
    }
}

/// Zero at the origin, with a period of twice the grid and an amplitude of half of it.
fn triangle_wave(x: f64, grid: f64) -> f64 {
    let t = (x / (2.0 * grid) + 0.25).rem_euclid(1.0);
    (2.0 - (8.0 * t - 4.0).abs()) * grid / 4.0
}

/// Slightly slanted lines that are joined where neighbours come close.
// Orca: FillLine.cpp
pub(super) fn line(request: &Request<'_>, scratch: &mut Scratch, out: &mut Lines) -> f64 {
    let rotation = Rotation::new(request.direction());
    let center = request.center().rotated(rotation.inverse());
    let mut used = request.spacing;
    for piece in room(request).iter() {
        let mut area: ExPolygon = piece.to_owned();
        area.points_mut().rotate(rotation.inverse());
        let bounds = area.bounds();
        let mut step = (request.spacing / request.density) as i64;
        let slant = (step - request.spacing as i64) as i32;
        // The slant depends on where lines begin.
        let mut bottom = bounds.min.y;
        let mut x = i64::from(bounds.min.x);
        if request.is_full() && !request.keep_spacing {
            step = super::straight::even_spacing(bounds.size().x, step);
            used = step as f64;
        } else {
            x = align(x, step, center.x.into());
            bottom = align(bottom.into(), step, center.y.into()) as i32;
        }
        let lines = &mut scratch.lines;
        lines.clear();
        for i in 0.. {
            let x = (x + i * step) as i32;
            if x > bounds.max.x + 10 {
                break;
            }
            let slant = if i % 2 == 1 { slant } else { 0 };
            lines.push(&[Point::new(x - slant, bottom), Point::new(x + slant, bounds.max.y)]);
        }
        // A bit larger, to keep lines along the outline.
        let clip = rslicer_geometry::AreaOps::offset(&area, mm_to_units_f64(0.02));
        scratch.spare.clear();
        lines.clip(
            &mut rslicer_geometry::AreaOps::path_clipper(&clip),
            rslicer_geometry::Keep::Inside,
            &mut scratch.pieces,
            &mut scratch.spare,
        );
        let extra = Vector::new(0, (0.3 * request.spacing).round() as i64);
        let mut longer = Lines::default();
        for line in scratch.spare.iter() {
            let (a, b) = (line[0], line[line.len() - 1]);
            let extra = if a.y > b.y { -extra } else { extra };
            longer.push(&[a - extra, b + extra]);
        }
        let outline = rslicer_geometry::AreaOps::offset(&area, 0.5 * request.spacing);
        let tree = SegmentTree::from(&outline);
        let is_close = |a: Point, b: Point| {
            let (dx, dy) = ((a.x - b.x).abs(), (a.y - b.y).abs());
            let (step, slant) = (step as i32, slant.abs());
            dx >= step - slant - 100 && dx <= step + slant + 100 && i64::from(dy) <= 2 * i64::from(step)
        };
        let first = out.len();
        for line in longer.chained().iter() {
            if let Some(&last) = (out.len() > first).then(|| out.get(out.len() - 1).last()).flatten()
                && is_close(last, line[0])
                && tree.contains(line[0])
                && !tree.intersects(Segment::new(last, line[0]))
            {
                out.reopen();
            }
            out.push(line);
        }
        out.points_from_mut(first).rotate(rotation);
    }
    used
}
