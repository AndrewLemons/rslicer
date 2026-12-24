//! Areas made of the cells of a coarse grid.
//!
//! Support that is projected down as it is gets a new outline from every overhang it passes. On a grid it stays the
//! same from top to bottom, and its lines lie on top of each other.

use rslicer_geometry::{
    AreaOps, MultiPolygon, Point, PointsExt, Polygon, Rotation, Vector, mm_to_units_f64, round_to_coord,
};
use rslicer_print::Flow;

use crate::util::{SQUARE, smooth_outward};

#[derive(Clone, Copy, Debug)]
pub enum Shape {
    Grid {
        /// Distance between lines of the base, which is the size of a cell.
        spacing: f64,
        /// Spacing of adjacent lines, the least size of a pixel.
        line: f64,
        /// In radians.
        angle: f64,
    },
    /// Keeps the outline and only closes gaps.
    Snug { line: f64 },
}

/// Gaps between snug supports narrower than twice this are closed, in mm.
const CLOSING_RADIUS: f64 = 2.0;
/// Details below this are dropped with each step down, in units.
const TIDY: f64 = 200.0;
/// What areas shrink by on their way down, in units, so that they never touch the next cell.
const PROPAGATE: f64 = -1.0;

/// An area snapped to the grid.
pub struct Snapped {
    /// To be printed. Half a line larger than the cells, for a line along their edge.
    pub slice: MultiPolygon,
    /// To be projected further down. A little smaller than the cells.
    pub projection: MultiPolygon,
}

impl Shape {
    pub fn new(object: &rslicer_config::ObjectConfig, snug: bool, flow: &Flow) -> Self {
        let line = mm_to_units_f64(flow.spacing());
        if snug {
            return Self::Snug { line };
        }
        let spacing = mm_to_units_f64(object.support.support_base_pattern_spacing) + line;
        Self::Grid { spacing: spacing.round(), line, angle: object.support.support_angle.to_radians() }
    }

    /// Spreads `area`, which does not overlap `obstacle`, over the cells it touches, as far as it gets without crossing
    /// `obstacle`.
    // Orca: SupportMaterial.cpp::SupportGridPattern
    pub fn snap(&self, area: &MultiPolygon, obstacle: &MultiPolygon) -> Snapped {
        match *self {
            Self::Snug { .. } => {
                let slice = self.snug(area);
                Snapped { projection: slice.clone(), slice }
            }
            Self::Grid { spacing, line, angle } => {
                let raster = |area: &MultiPolygon, obstacle: &MultiPolygon| {
                    let corners = Raster::cells(area, obstacle, spacing, line).corners(true);
                    let (slice, projection) = rayon::join(
                        || select(&grown(&corners, line / 2.0 + 1.0), area, obstacle),
                        || select(&grown(&corners, PROPAGATE), area, obstacle),
                    );
                    Snapped { slice, projection }
                };
                if angle == 0.0 {
                    return raster(area, obstacle);
                }
                let back = Rotation::new(angle);
                let mut out = raster(&turned(area, back.inverse()), &turned(obstacle, back.inverse()));
                out.slice.points_mut().rotate(back);
                out.projection.points_mut().rotate(back);
                out
            }
        }
    }

    /// Only [`Snapped::slice`], with holes of one pixel left open.
    pub fn snap_open(&self, area: &MultiPolygon, obstacle: &MultiPolygon) -> MultiPolygon {
        match *self {
            Self::Snug { .. } => self.snug(area),
            Self::Grid { spacing, line, angle } => {
                let raster = |area: &MultiPolygon, obstacle: &MultiPolygon| {
                    let corners = Raster::cells(area, obstacle, spacing, line).corners(false);
                    select(&grown(&corners, line / 2.0 + 1.0), area, obstacle)
                };
                if angle == 0.0 {
                    return raster(area, obstacle);
                }
                let back = Rotation::new(angle);
                let mut out = raster(&turned(area, back.inverse()), &turned(obstacle, back.inverse()));
                out.points_mut().rotate(back);
                out
            }
        }
    }

    fn snug(&self, area: &MultiPolygon) -> MultiPolygon {
        let (Self::Snug { line } | Self::Grid { line, .. }) = *self;
        let radius = mm_to_units_f64(CLOSING_RADIUS);
        // Square joins leave tiny corners, more with each layer, that slow down the next offset.
        smooth_outward(&area.offset_twice(radius, -radius, SQUARE), line).simplify(TIDY)
    }
}

fn turned(area: &MultiPolygon, by: Rotation) -> MultiPolygon {
    let mut area = area.clone();
    area.points_mut().rotate(by);
    area
}

/// Cuts `obstacle` out of `cells` and drops the pieces beyond it, which `area` does not reach.
fn select(cells: &[Polygon], area: &MultiPolygon, obstacle: &MultiPolygon) -> MultiPolygon {
    let pieces = cells.difference(obstacle);
    if pieces.len() <= 1 {
        return pieces;
    }
    // A few points just inside of each part of the area stand for it.
    let mut samples: Vec<Point> = Vec::new();
    for part in area.offset(-3.0).iter() {
        let contour = part.contour();
        samples.extend(contour.iter().step_by((contour.len() / 4).max(1)));
    }
    samples.sort_unstable_by_key(|p| (p.x, p.y));
    let reached = |piece: &rslicer_geometry::ExPolygonRef| {
        let bounds = piece.bounds();
        samples[samples.partition_point(|p| p.x < bounds.min.x)..]
            .iter()
            .take_while(|p| p.x <= bounds.max.x)
            .any(|&p| bounds.contains(p) && piece.contains(p))
    };
    pieces.iter().filter(reached).collect()
}

/// A corner of an outline of pixels, and the directions in which it moves when the outline grows.
type Corner = (Point, i32, i32);

fn grown(outlines: &[Vec<Corner>], by: f64) -> Vec<Polygon> {
    let by = round_to_coord(by);
    outlines
        .iter()
        .map(|ring| {
            ring.iter()
                .map(|&(p, x, y)| p + Vector::new(i64::from(x * by), i64::from(y * by)))
                .collect::<Vec<_>>()
                .into()
        })
        .collect()
}

/// Positions within a pixel are rounded to this many steps, so outlines that just follow the grid do not touch the next
/// cell. Any more than that does.
// Orca: agg_basics.h::poly_subpixel_scale
const STEPS: f64 = 256.0;

struct Raster {
    origin: Point,
    pixel: f64,
    columns: usize,
    rows: usize,
    filled: Vec<bool>,
}

impl Raster {
    /// Marks the pixels that `area` touches, then floods each cell from them, stopping at pixels inside `obstacle`.
    fn cells(area: &MultiPolygon, obstacle: &MultiPolygon, spacing: f64, line: f64) -> Self {
        let bounds = area.bounds().inflated(2.0);
        if bounds.is_empty() {
            return Self { origin: Point::new(0, 0), pixel: 1.0, columns: 0, rows: 0, filled: Vec::new() };
        }
        let low = |v: i32| (f64::from(v) / spacing).floor() * spacing;
        let high = |v: i32| (f64::from(v) / spacing).ceil() * spacing;
        let (min, max) = (bounds.min, bounds.max);
        // Several pixels for each cell keep support from leaking around thin walls.
        let per_cell = ((spacing / (line + 10.0)) as usize).clamp(1, 8);
        let pixel = (line + 2.0).max(spacing / per_cell as f64);
        let origin = Point::new(round_to_coord(low(min.x) - pixel), round_to_coord(low(min.y) - pixel));
        let blocks = |min: i32, max: i32| {
            let pixels = ((high(max) - low(min)) / pixel - 1e-6).ceil() as usize;
            pixels.div_ceil(per_cell)
        };
        let (across, up) = (blocks(min.x, max.x), blocks(min.y, max.y));
        // One empty pixel all around.
        let (columns, rows) = (across * per_cell + 2, up * per_cell + 2);
        let mut raster = Self { origin, pixel, columns, rows, filled: Vec::new() };
        raster.filled = raster.coverage(area);
        let blocked = raster.enclosed(&raster.coverage(obstacle));
        for row in 0..up {
            for column in 0..across {
                raster.flood(1 + column * per_cell + (1 + row * per_cell) * columns, per_cell, &blocked);
            }
        }
        raster
    }

    /// Whether the area covers some of each pixel. Exact but for rounding.
    ///
    /// Every edge adds, to the pixels it passes, the area between it and the right side of the pixel, and its height to
    /// all pixels to the right. The running sum along a row is then the covered part of each pixel.
    fn coverage(&self, area: &MultiPolygon) -> Vec<bool> {
        let mut sums = vec![0.0_f64; self.columns * self.rows + 1];
        let inside = |p: Point| {
            let p = ((p - self.origin).as_f64() / self.pixel * STEPS).round() / STEPS;
            (p.x, p.y)
        };
        let (width, height) = (self.columns as f64, self.rows as f64);
        for ring in area.rings() {
            for edge in ring.segments() {
                let ((mut x0, mut y0), (mut x1, mut y1)) = (inside(edge.a), inside(edge.b));
                if y0 == y1 {
                    continue;
                }
                // The edge goes down on the left side of an area.
                let sign = if y0 > y1 { 1.0 } else { -1.0 };
                if y0 > y1 {
                    (x0, y0, x1, y1) = (x1, y1, x0, y0);
                }
                let slope = (x1 - x0) / (y1 - y0);
                let (from, to) = (y0.max(0.0), y1.min(height));
                let mut y = from;
                while y < to {
                    let row = y as usize;
                    let next = ((row + 1) as f64).min(to);
                    let x = |y: f64| (x0 + (y - y0) * slope).clamp(0.0, width);
                    self.add_span(&mut sums[row * self.columns..], x(y), x(next), sign * (next - y));
                    y = next;
                }
            }
        }
        let mut out = vec![false; self.columns * self.rows];
        for (sums, out) in sums.chunks_exact(self.columns).zip(out.chunks_exact_mut(self.columns)) {
            let mut sum = 0.0;
            for (delta, out) in sums.iter().zip(out) {
                sum += delta;
                *out = sum > 0.5 / (STEPS * STEPS);
            }
        }
        out
    }

    /// Adds the part of an edge within one row, which runs between `a` and `b` over a height of `dy`.
    fn add_span(&self, row: &mut [f64], a: f64, b: f64, dy: f64) {
        let (left, right) = (a.min(b), a.max(b));
        let (first, last) = (left as usize, right as usize);
        let mut add = |i: usize, value: f64| {
            if i < self.columns {
                row[i] += value;
            }
        };
        if first == last {
            let covered = 1.0 - (0.5 * (left + right) - first as f64);
            add(first, dy * covered);
            add(first + 1, dy * (1.0 - covered));
            return;
        }
        let per_column = dy / (right - left);
        for column in first..=last {
            let (from, to) = (left.max(column as f64), right.min((column + 1) as f64));
            let part = per_column * (to - from);
            let covered = 1.0 - (0.5 * (from + to) - column as f64);
            add(column, part * covered);
            add(column + 1, part * (1.0 - covered));
        }
    }

    /// Pixels with all their neighbours in the mask.
    fn enclosed(&self, mask: &[bool]) -> Vec<bool> {
        let mut out = vec![false; mask.len()];
        for row in 1..self.rows - 1 {
            for column in 1..self.columns - 1 {
                let at = row * self.columns + column;
                let full = |at: usize| mask[at - 1] && mask[at] && mask[at + 1];
                out[at] = full(at - self.columns) && full(at) && full(at + self.columns);
            }
        }
        out
    }

    /// Fills the cell of `size` pixels that starts at pixel `start`, from its filled pixels.
    fn flood(&mut self, start: usize, size: usize, blocked: &[bool]) {
        let cell = |i: usize| start + i / size * self.columns + i % size;
        let mut open: Vec<usize> = (0..size * size).filter(|&i| self.filled[cell(i)]).collect();
        if open.is_empty() || open.len() == size * size {
            return;
        }
        while let Some(i) = open.pop() {
            if blocked[cell(i)] {
                continue;
            }
            let (row, column) = (i / size, i % size);
            let neighbours = [
                (column > 0).then(|| i - 1),
                (column + 1 < size).then_some(i + 1),
                (row > 0).then(|| i - size),
                (row + 1 < size).then_some(i + size),
            ];
            for next in neighbours.into_iter().flatten() {
                if !self.filled[cell(next)] && !blocked[cell(next)] {
                    self.filled[cell(next)] = true;
                    open.push(next);
                }
            }
        }
    }

    /// Outlines of the filled pixels, with the area on the left. `close` fills gaps of one pixel first.
    // Orca: SupportMaterial.cpp::contours_simplified
    fn corners(&self, close: bool) -> Vec<Vec<Corner>> {
        let (columns, rows) = (self.columns, self.rows);
        if self.filled.is_empty() {
            return Vec::new();
        }
        let mut filled = self.filled.clone();
        if close {
            for row in 1..rows - 1 {
                for at in row * columns + 1..(row + 1) * columns - 1 {
                    let was = &self.filled;
                    filled[at] |= (was[at - 1] && was[at + 1]) || (was[at - columns] && was[at + columns]);
                }
            }
        }
        // Grid points are numbered like the pixels to their upper right. Edges start at them and go right, up, left or
        // down, with the pixel on the left filled and the one on the right empty.
        let step = [1, columns as isize, -1, -(columns as isize)];
        let pixels = |at: usize| {
            [at as isize, at as isize - 1, at as isize - 1 - columns as isize, at as isize - columns as isize]
        };
        let has_edge = |at: usize, direction: usize| {
            let around = pixels(at);
            filled[around[direction] as usize] && !filled[around[(direction + 3) % 4] as usize]
        };
        let place = |at: usize| {
            let (x, y) = ((at % columns) as f64 * self.pixel, (at / columns) as f64 * self.pixel);
            self.origin + Vector::from_f64([x, y].into())
        };
        // Outwards is to the right of an edge.
        const OUTWARD: [(i32, i32); 4] = [(0, -1), (1, 0), (0, 1), (-1, 0)];
        let mut seen = vec![false; filled.len()];
        let mut out = Vec::new();
        for start in columns + 1..filled.len() {
            if start % columns == 0 || seen[start] || !has_edge(start, 0) {
                continue;
            }
            let (mut at, mut direction) = (start, 0);
            let mut ring = Vec::new();
            loop {
                if direction == 0 {
                    seen[at] = true;
                }
                at = (at as isize + step[direction]) as usize;
                // Turning left where pixels meet at a corner keeps them apart.
                let next =
                    [1, 0, 3].map(|turn| (direction + turn) % 4).into_iter().find(|&d| has_edge(at, d));
                let next = next.expect("outlines are closed");
                if next != direction {
                    let ((ax, ay), (bx, by)) = (OUTWARD[direction], OUTWARD[next]);
                    ring.push((place(at), ax + bx, ay + by));
                }
                direction = next;
                if (at, direction) == (start, 0) {
                    break;
                }
            }
            out.push(ring);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use rslicer_geometry::Rect;

    use super::*;

    const MM: i32 = 100_000;

    fn rect(x0: i32, y0: i32, x1: i32, y1: i32) -> MultiPolygon {
        let ring: Polygon = Rect::new(Point::new(x0, y0), Point::new(x1, y1)).into();
        ring.merged()
    }

    const GRID: Shape = Shape::Grid { spacing: 2.0 * MM as f64, line: 0.4 * MM as f64, angle: 0.0 };

    #[test]
    fn fills_the_cells_it_touches() {
        let area = rect(MM / 2, MM / 2, 3 * MM, MM);
        let snapped = GRID.snap(&area, &MultiPolygon::new());
        assert_eq!(
            snapped.projection.bounds(),
            Rect::new(Point::new(1, 1), Point::new(4 * MM - 1, 2 * MM - 1))
        );
        let half = MM / 5 + 1;
        assert_eq!(
            snapped.slice.bounds(),
            Rect::new(Point::new(-half, -half), Point::new(4 * MM + half, 2 * MM + half))
        );
        // Doing it again changes nothing.
        let again = GRID.snap(&snapped.projection, &MultiPolygon::new());
        assert_eq!(again.projection, snapped.projection);
    }

    #[test]
    fn stops_at_obstacles() {
        // A wall that is thicker than the raster can miss runs through the cell.
        let wall = rect(9 * MM / 10, -MM, 19 * MM / 10, 5 * MM);
        let area = rect(MM / 10, MM / 10, MM / 2, MM / 2);
        let snapped = GRID.snap(&area, &wall);
        assert_eq!(snapped.projection.len(), 1);
        assert!(snapped.slice.bounds().max.x <= 9 * MM / 10);
    }

    #[test]
    fn turned_grids() {
        let shape = Shape::Grid { spacing: 2.0 * MM as f64, line: 0.4 * MM as f64, angle: 0.5 };
        let area = rect(MM / 2, MM / 2, 9 * MM, 7 * MM);
        let snapped = shape.snap(&area, &MultiPolygon::new());
        assert!(area.difference(&snapped.projection.offset(2.0)).is_empty());
        // No cell is further away than its diagonal, and lines along the edge add half their width.
        let reach = area.offset((2.0 * 2.0_f64.sqrt() + 0.21) * f64::from(MM));
        assert!(snapped.slice.difference(&reach).is_empty());
    }

    #[test]
    fn touching_corners_stay_apart_and_gaps_close() {
        let area: MultiPolygon =
            rect(MM / 2, MM / 2, MM, MM).union(&rect(5 * MM / 2, 5 * MM / 2, 3 * MM, 3 * MM));
        let snapped = GRID.snap(&area, &MultiPolygon::new());
        assert_eq!(snapped.projection.len(), 2);
        assert_eq!(snapped.projection.area().round(), 2.0 * f64::from(2 * MM - 2).powi(2));
    }
}
