//! Grids of thick walls, each of several lines.
//!
//! Crossing strands would pile up plastic. Instead, rows of zigzags touch each other where lines would cross, and swap
//! sides from layer to layer.
// Orca: FillRectilinear.cpp::fill_surface_trapezoidal

use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, PI};

use rslicer_config::enums::InfillPattern;
use rslicer_geometry::{AreaOps, Keep, MultiPolygon, Point, PointsExt, Rect, Rotation, glam::DVec2};

use super::{Request, Scratch, finish, make_strands, mm_to_units_f64, room};
use crate::lines::Lines;

const SQRT_3: f64 = 1.732_050_807_568_877_2;

pub(super) fn fill(request: &Request<'_>, scratch: &mut Scratch, out: &mut Lines) {
    let is_grid = request.pattern == InfillPattern::Grid;
    let wall = request.spacing * f64::from(request.multiline);
    let turn = Rotation::new(request.direction() + if is_grid { FRAC_PI_4 } else { FRAC_PI_2 });
    let center = request.center();
    let mut area: MultiPolygon = std::iter::once(request.area).collect();
    area.points_mut().rotate_around(turn.inverse(), center);
    let layer = request.thick_layer();
    // Rows run along x, or along another symmetry axis of the pattern on every layer.
    let rows_turn = if is_grid { 0.0 } else { f64::from(layer % 3) * 2.0 * PI / 3.0 };
    let rows_turn = Rotation::new(rows_turn);

    let lines = &mut scratch.lines;
    lines.clear();
    let period = 2.0 * wall / request.density * if is_grid { 2.0_f64.sqrt() } else { SQRT_3 };
    let local = {
        let mut points = area.points().to_vec();
        points.translate(Point::ZERO - center);
        points.bounds_rotated(rows_turn.inverse()).inflated(period)
    };
    let mut rows = Rows { bounds: local, period, wall, lines };
    match request.pattern {
        InfillPattern::Grid => rows.grid(layer % 2 == 1),
        InfillPattern::Triangles => rows.triangles(),
        InfillPattern::TriHexagon => rows.stars(),
        _ => rows.cubes(std::f64::consts::FRAC_1_SQRT_2 * mm_to_units_f64(request.z)),
    }
    lines.points_mut().rotate(rows_turn);
    lines.points_mut().translate(center - Point::ZERO);
    request.smoothing.apply(lines);

    scratch.spare.clear();
    let near = area.offset(0.5 * wall);
    lines.clip(&mut near.path_clipper(), Keep::Inside, &mut scratch.pieces, &mut scratch.spare);
    make_strands(&mut scratch.spare, request.multiline, request.spacing);
    let along = if is_grid && layer % 2 == 1 { DVec2::Y } else { rows_turn.apply(DVec2::X) };
    start_at_one_side(&scratch.spare, along, &mut scratch.lines);

    let room = {
        let turned = area.get(0).map(|area| Request { area, ..*request });
        turned.map(|r| room(&r)).unwrap_or_default()
    };
    let mut own = Lines::default();
    finish(request, &room, 0.8 * request.spacing, scratch, &mut own);
    own.points_mut().rotate_around(turn, center);
    out.append(&own);
}

/// Opens closed lines at the end of the rows, where they are cut anyway.
fn start_at_one_side(lines: &Lines, along: DVec2, out: &mut Lines) {
    out.clear();
    for line in lines.iter() {
        if line.len() > 3 && line.is_closed() {
            let ring = &line[..line.len() - 1];
            let position = |i: usize| along.dot(ring[i].as_f64());
            let first = (0..ring.len()).min_by(|&a, &b| position(a).total_cmp(&position(b))).unwrap_or(0);
            out.extend_points(ring[first..].iter().chain(&ring[..=first]).copied());
            out.end_line();
        } else {
            out.push(line);
        }
    }
}

/// Writes rows that cover some bounds, with the origin at a corner of the pattern.
struct Rows<'a> {
    bounds: Rect,
    /// Length after which rows repeat.
    period: f64,
    /// Width of a strand.
    wall: f64,
    lines: &'a mut Lines,
}

impl Rows<'_> {
    /// Repeats a shape along x, starting at multiples of the period plus `x`.
    fn row(&mut self, shape: &[DVec2], x: f64, y: f64, flip: bool, transpose: bool) {
        let (low, high) = if transpose {
            (self.bounds.min.y, self.bounds.max.y)
        } else {
            (self.bounds.min.x, self.bounds.max.x)
        };
        let first = ((f64::from(low) - x) / self.period).floor() as i64 - 1;
        let last = ((f64::from(high) - x) / self.period).ceil() as i64 + 1;
        for i in first..last {
            let x = x + i as f64 * self.period;
            self.lines.extend_points(shape.iter().map(|p| {
                let p = DVec2::new(x + p.x, y + if flip { -p.y } else { p.y });
                Point::from_f64(if transpose { DVec2::new(p.y, p.x) } else { p })
            }));
        }
        self.lines.end_line();
    }

    /// Numbers of the rows that cover the bounds.
    fn numbers(&self, start: f64, height: f64, transpose: bool) -> std::ops::RangeInclusive<i64> {
        let (low, high) = if transpose {
            (self.bounds.min.x, self.bounds.max.x)
        } else {
            (self.bounds.min.y, self.bounds.max.y)
        };
        let first = ((f64::from(low) - start) / height).floor() as i64 - 1;
        first..=((f64::from(high) - start) / height).ceil() as i64 + 1
    }

    /// Trapezoids that form squares standing on a corner.
    fn grid(&mut self, transpose: bool) {
        let half = 0.5 * self.wall;
        let slope = 0.5 * self.period - self.wall;
        let shape = [
            DVec2::new(0.0, half),
            DVec2::new(half, half),
            DVec2::new(half + slope, half + slope),
            DVec2::new(half + slope + self.wall, half + slope),
            DVec2::new(self.period - half, half),
        ];
        let height = 0.5 * self.period;
        for row in self.numbers(0.0, height, transpose) {
            let flip = row.rem_euclid(2) == 1;
            let y = (row + i64::from(flip)) as f64 * height;
            self.row(&shape, 0.0, y, flip, transpose);
        }
    }

    /// Straight lines with a zigzag between them.
    fn triangles(&mut self) {
        let height = 0.5 * SQRT_3 * self.period;
        let flat = self.wall / SQRT_3;
        let half = 0.5 * self.period;
        let shape = [
            DVec2::new(flat, self.wall),
            DVec2::new(half - flat, height - self.wall),
            DVec2::new(half + flat, height - self.wall),
            DVec2::new(self.period - flat, self.wall),
            DVec2::new(self.period, self.wall),
        ];
        for row in self.numbers(0.0, height, false) {
            let y = row as f64 * height;
            self.row(&[DVec2::ZERO], 0.0, y, false, false);
            let flip = row.rem_euclid(2) == 1;
            self.row(&shape, 0.0, if flip { y + height } else { y }, flip, false);
        }
    }

    /// Hexagons with triangles between them.
    fn stars(&mut self) {
        let height = 0.5 * SQRT_3 * self.period;
        let half_height = 0.5 * height;
        let (half, quarter) = (0.5 * self.period, 0.25 * self.period);
        let half_wall = 0.5 * self.wall;
        let chamfer = SQRT_3 * half_wall;
        let foot = half_wall / SQRT_3;
        let shape = [
            DVec2::new(0.0, height),
            DVec2::new(quarter - self.wall, height),
            DVec2::new(quarter + half_wall, height - chamfer),
            DVec2::new(half - foot, half_height + half_wall),
            DVec2::new(half + foot, half_height + half_wall),
            DVec2::new(3.0 * quarter - half_wall, height - chamfer),
            DVec2::new(3.0 * quarter + self.wall, height),
        ];
        let start = half_height / 3.0;
        for row in self.numbers(start, height, false) {
            let y = start + row as f64 * height;
            let x = if row.rem_euclid(2) == 0 { 0.0 } else { half };
            self.row(&shape, x, y, false, false);
            self.row(&shape, x, y + height, true, false);
        }
    }

    /// Slices of cubes that stand on a corner: triangles and hexagons that grow and shrink with the height.
    fn cubes(&mut self, shift: f64) {
        let height = 0.5 * SQRT_3 * self.period;
        let level = (-3.0 * shift).rem_euclid(height);
        let start = (-2.0 * shift).rem_euclid(2.0 * height);
        let upper = self.cube_level(level, height);
        let mut lower = self.cube_level(height - level, height);
        lower.iter_mut().for_each(|p| p.y = height - p.y);
        for row in self.numbers(start, height, false) {
            let x = if row.rem_euclid(2) == 0 { 0.0 } else { 0.5 * self.period };
            let y = start + row as f64 * height - level;
            self.row(&lower, x, y, false, false);
            self.row(&upper, x, y, false, false);
        }
    }

    /// One period of the outline between two rows of cubes: the lowest of the lines around, but not below where strands
    /// have room.
    // Orca: FillRectilinear.cpp::cubic_upper_level
    fn cube_level(&self, level: f64, height: f64) -> Vec<DVec2> {
        let (period, wall) = (self.period, self.wall);
        let floor = (level - 0.5 * wall).clamp(0.0, (height - wall).max(0.0)) + wall;
        let flat = height.min(height + floor - 2.0 * wall);
        let falling = (height - level) / SQRT_3 + wall;
        let rising = (height + level) / SQRT_3 - wall;
        // Slope and height at 0.
        let lines = [
            (SQRT_3, level),
            (1.0 / SQRT_3, height - falling / SQRT_3),
            (0.0, flat),
            (-1.0 / SQRT_3, height + rising / SQRT_3),
            (-SQRT_3, level + SQRT_3 * period),
        ];
        let y_at = |x: f64| lines.iter().map(|(m, b)| m * x + b).fold(f64::MAX, f64::min).max(floor);
        let mut xs = vec![0.0, period];
        for (i, &(m, b)) in lines.iter().enumerate() {
            if m != 0.0 {
                xs.push((floor - b) / m);
            }
            xs.extend(lines[i + 1..].iter().map(|&(n, c)| (c - b) / (m - n)));
        }
        xs.retain(|&x| x == 0.0 || x == period || (x > 1.0 && x < period - 1.0));
        xs.sort_by(f64::total_cmp);
        xs.dedup_by(|b, a| *b - *a < 1.0);
        let mut out: Vec<DVec2> = Vec::new();
        for x in xs {
            let p = DVec2::new(x, y_at(x));
            if let [.., a, b] = out[..]
                && ((b.y - a.y) / (b.x - a.x) - (p.y - b.y) / (p.x - b.x)).abs() < 1e-4
            {
                out.pop();
            }
            out.push(p);
        }
        out
    }
}
