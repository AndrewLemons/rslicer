//! Patterns that are a single long line through the whole plane.
// Orca: FillPlanePath.cpp

use std::f64::consts::{FRAC_1_SQRT_2, SQRT_2, TAU};

use rslicer_config::enums::{InfillPattern, SurfaceCenter, SurfaceFillOrder};
use rslicer_geometry::{Keep, Point, PointsExt, Rect, Rotation, glam::DVec2};

use super::{AreaOps, Request, Scratch, join_cut_strands, make_strands, room};
use crate::connect::connect;
use crate::lines::Lines;

/// Fills the area with a part of the line. All sizes in here are in distances between lines, unless they end in units.
pub(super) fn fill(request: &Request<'_>, scratch: &mut Scratch, out: &mut Lines) {
    let rotation = Rotation::new(request.direction());
    let back = rotation.inverse();
    let mut room = room(request);
    room.points_mut().rotate(back);
    if room.is_empty() {
        return;
    }
    let width = request.spacing * f64::from(request.multiline);
    let distance = width / request.density;
    let own = room.bounds().inflated(width);
    let whole = request.bounds.corners().bounds_rotated(back);
    let frame = match request.surface_center {
        // Sparse infill has to lie on that of the layer below.
        None | Some(SurfaceCenter::EachModel) => whole,
        Some(SurfaceCenter::EachSurface) => own,
        Some(SurfaceCenter::EachAssembly) => request.turned_bounds(),
    };
    let origin = if request.pattern == InfillPattern::HilbertCurve { frame.min } else { frame.center() };
    let to_origin = Point::ZERO - origin;
    room.translate(to_origin);
    let cells = |p: Point| (p.as_f64() / distance).ceil();
    let (frame, own) = (frame.translated(to_origin), own.translated(to_origin));
    let (min, max) = (cells(frame.min), cells(frame.max));

    let lines = &mut scratch.lines;
    lines.clear();
    let mut crop = Crop { bounds: own, scale: distance, sides: [0; 2], out: lines };
    // How far to unwind a spiral.
    let radius = SQRT_2 * max.length() + 1.5;
    match request.pattern {
        InfillPattern::HilbertCurve => {
            let side = (max - min).max_element() as u32 + 1;
            let digits = side.next_power_of_two().trailing_zeros().max(1);
            let seen = [own.min.as_f64() / distance - min - 2.0, own.max.as_f64() / distance - min + 2.0];
            let mut emit = |x: u32, y: u32| crop.push(min + DVec2::new(x.into(), y.into()));
            hilbert(digits, [0, 0], if digits % 2 == 1 { 4 } else { 0 }, &seen, &mut emit);
        }
        InfillPattern::ArchimedeanChords => {
            chords(radius, request.resolution / distance, &mut |p| crop.push(p))
        }
        _ => octagrams(radius, &mut |p| crop.push(p)),
    }
    lines.end_line();
    if request.pattern != InfillPattern::ArchimedeanChords {
        request.smoothing.apply(lines);
    }
    make_strands(lines, request.multiline, request.spacing);

    let Scratch { pieces, lines, spare, .. } = scratch;
    spare.clear();
    lines.clip(&mut room.path_clipper(), Keep::Inside, pieces, spare);
    join_cut_strands(spare, request.multiline);
    let first = out.len();
    if !request.links().are_off() && request.density <= 0.5 {
        if !spare.is_empty() {
            connect(spare, &room, request.links(), out);
        }
    } else if request.order != SurfaceFillOrder::Default {
        // Pieces come from the center outwards. The distance to the center would not do for that, as the rings of
        // octagrams reach over each other.
        if request.order == SurfaceFillOrder::Inward {
            spare.iter().rev().for_each(|line| out.push_turned(line, true));
        } else {
            out.append(spare);
        }
    } else if request.spiral_last && request.pattern == InfillPattern::ArchimedeanChords {
        // Pieces in the corners that meet the spiral would raise a lip.
        let longest =
            (0..spare.len()).max_by(|&a, &b| spare.get(a).length().total_cmp(&spare.get(b).length()));
        if let Some(longest) = longest {
            let spiral = spare.get(longest).to_polyline();
            let mut i = 0..;
            spare.retain(|_| i.next() != Some(longest));
            out.append(&spare.chained());
            let turned = spiral[0].as_f64().length() > spiral[spiral.len() - 1].as_f64().length();
            out.push_turned(&spiral, turned);
        }
    } else {
        out.append(&spare.chained());
    }
    let points = out.points_from_mut(first);
    points.translate(origin - Point::ZERO);
    points.rotate(rotation);
}

/// Leaves out points in the middle of long ways outside of the bounds.
struct Crop<'a> {
    bounds: Rect,
    scale: f64,
    /// Where the last two points lie.
    sides: [u8; 2],
    out: &'a mut Lines,
}

impl Crop<'_> {
    fn push(&mut self, p: DVec2) {
        let p = Point::from_f64(p * self.scale);
        let Rect { min, max } = self.bounds;
        let sides = u8::from(p.x < min.x)
            | u8::from(p.x > max.x) << 1
            | u8::from(p.y < min.y) << 2
            | u8::from(p.y > max.y) << 3;
        if self.out.open().len() > 1 && self.sides[0] & self.sides[1] & sides != 0 {
            self.out.replace_last(p);
        } else {
            self.out.push_point(p);
            self.sides[0] = self.sides[1];
        }
        self.sides[1] = sides;
    }
}

/// Follows the Hilbert curve through a square of `2^digits` cells at `corner`. Skips squares that are not `seen`.
// Orca: FillPlanePath.cpp::hilbert_n_to_xy
fn hilbert(digits: u32, corner: [u32; 2], state: usize, seen: &[DVec2; 2], out: &mut impl FnMut(u32, u32)) {
    // For each of the four orientations, the next one and the place of each quarter along the curve.
    const NEXT: [u8; 16] = [4, 0, 0, 12, 0, 4, 4, 8, 12, 8, 8, 4, 8, 12, 12, 0];
    const X: [u32; 16] = [0, 1, 1, 0, 0, 0, 1, 1, 1, 0, 0, 1, 1, 1, 0, 0];
    const Y: [u32; 16] = [0, 0, 1, 1, 0, 1, 1, 0, 1, 1, 0, 0, 1, 0, 0, 1];
    let [x, y] = corner;
    if digits == 0 {
        return out(x, y);
    }
    let size = f64::from(1u32 << digits);
    let min = DVec2::new(x.into(), y.into());
    let is_seen = min.cmple(seen[1]).all() && (min + size).cmpge(seen[0]).all();
    if !is_seen {
        // The ends are enough to go around.
        for quarter in [0, 3] {
            let (mut state, mut p) = (state, corner);
            for i in (0..digits).rev() {
                p = [p[0] + (X[state + quarter] << i), p[1] + (Y[state + quarter] << i)];
                state = NEXT[state + quarter].into();
            }
            out(p[0], p[1]);
        }
        return;
    }
    for quarter in state..state + 4 {
        let i = digits - 1;
        let corner = [x + (X[quarter] << i), y + (Y[quarter] << i)];
        hilbert(i, corner, NEXT[quarter].into(), seen, out);
    }
}

/// An Archimedean spiral of straight lines.
// Orca: FillPlanePath.cpp::generate_archimedean_chords
fn chords(radius: f64, resolution: f64, out: &mut impl FnMut(DVec2)) {
    out(DVec2::ZERO);
    out(DVec2::X);
    let (mut angle, mut r) = (0.0, 1.0);
    while r < radius {
        angle += 2.0 * (1.0 - resolution / r).acos();
        r = 1.0 + angle / TAU;
        out(DVec2::from_angle(angle) * r);
    }
}

/// Stars with eight points around each other.
// Orca: FillPlanePath.cpp::generate_octagram_spiral
fn octagrams(radius: f64, out: &mut impl FnMut(DVec2)) {
    out(DVec2::ZERO);
    let mut r = 0.0;
    while r < radius {
        r += SQRT_2;
        let inner = r * FRAC_1_SQRT_2;
        let tip = r + inner;
        let corner =
            [DVec2::new(r, 0.0), DVec2::new(tip, inner), DVec2::new(inner, inner), DVec2::new(inner, tip)];
        for quarter in [DVec2::X, DVec2::Y, DVec2::NEG_X, DVec2::NEG_Y] {
            corner.iter().for_each(|&p| {
                // The last point leads over to the next star.
                let last = quarter == DVec2::NEG_Y && p == corner[3];
                if !last {
                    out(quarter.rotate(p));
                }
            });
        }
        out(DVec2::new(tip + SQRT_2, -inner));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hilbert_visits_every_cell_by_steps_of_one() {
        let mut cells = Vec::new();
        let all = [DVec2::ZERO, DVec2::splat(64.0)];
        hilbert(4, [0, 0], 0, &all, &mut |x, y| cells.push((x, y)));
        assert_eq!(cells.len(), 256);
        assert!(cells.windows(2).all(|w| w[0].0.abs_diff(w[1].0) + w[0].1.abs_diff(w[1].1) == 1));
        assert_eq!(cells[..4], [(0, 0), (0, 1), (1, 1), (1, 0)].map(|p: (u32, u32)| p));
        cells.sort_unstable();
        cells.dedup();
        assert_eq!(cells.len(), 256);
    }

    #[test]
    fn hilbert_skips_what_is_out_of_sight() {
        let run = |seen: [DVec2; 2]| {
            let mut cells = Vec::new();
            hilbert(5, [0, 0], 4, &seen, &mut |x, y| cells.push((x, y)));
            cells
        };
        let all = run([DVec2::ZERO, DVec2::splat(32.0)]);
        let some = run([DVec2::splat(3.0), DVec2::splat(6.0)]);
        assert!(some.len() < all.len() / 4);
        let mut rest = all.iter();
        assert!(some.iter().all(|cell| rest.any(|other| other == cell)), "still in the same order");
    }
}
