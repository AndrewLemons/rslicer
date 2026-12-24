use std::ops::{Add, Mul};

use rslicer_clipper::{Cut, Keep, PathClipper, Piece, Pieces};

use crate::Point;

/// The value at a cut, interpolated between the values at the points of the source line.
pub fn value_at<T>(cut: Cut, values: &[T]) -> T
where
    T: Copy + Add<Output = T> + Mul<f64, Output = T>,
{
    let i = cut.segment as usize;
    let (from, to) = (values[i], values[(i + 1) % values.len()]);
    // Exact at the ends, so values that do not change stay the same bit for bit.
    match cut.t {
        0.0 => from,
        1.0 => to,
        t => from * (1.0 - t) + to * t,
    }
}

/// Values for each point of a clipped piece, interpolated from one value per point of its source line: widths, heights,
/// overhang degrees and so on.
///
/// `points` are those of the piece, `source` and `values` belong to line number [`Piece::path`].
// Orca: ClipperZUtils.hpp and Arachne's clipping by overhang carry these in the Z of Clipper points.
pub fn carry<T>(piece: &Piece, points: &[Point], source: &[Point], values: &[T]) -> Vec<T>
where
    T: Copy + Add<Output = T> + Mul<f64, Output = T>,
{
    assert_eq!(source.len(), values.len(), "one value per point");
    let n = source.len();
    let (first, last) = (piece.start.segment as usize, piece.end.segment as usize);
    // A piece of a closed line may run through its first point.
    let wraps = (last, piece.end.t) < (first, piece.start.t) || (piece.closed && last <= first);
    let end = if wraps { last + n } else { last };
    let mut out = Vec::with_capacity(points.len());
    out.push(value_at(piece.start, values));
    let mut at = points[0];
    for vertex in (first + 1..=end).map(|v| v % n) {
        // The clipper drops repeated points.
        if source[vertex] != at && out.len() < points.len() {
            out.push(values[vertex]);
            at = source[vertex];
        }
    }
    if out.len() < points.len() {
        out.push(value_at(piece.end, values));
    }
    debug_assert_eq!(out.len(), points.len());
    // A cut within rounding of a corner can make the count differ by one; a piece must still be fully covered.
    out.resize(points.len(), value_at(piece.end, values));
    out
}

/// Clips a line both ways: every part of it, in order along the line, marked by whether it lies inside.
///
/// The order starts at the first point; on a closed line that is in the middle of the last piece if that one runs through it.
// Orca: Algorithm/LineSplit.cpp::do_split_line
pub fn split_line(clipper: &mut PathClipper, line: &[Point], closed: bool) -> Vec<(Piece, Vec<Point>, bool)> {
    let mut out = Vec::new();
    let mut pieces = Pieces::default();
    for keep in [Keep::Inside, Keep::Outside] {
        if closed {
            clipper.clip_loops([line], keep, &mut pieces);
        } else {
            clipper.clip_lines([line], keep, &mut pieces);
        }
        out.extend(pieces.iter().map(|(piece, points)| (*piece, points.to_vec(), keep == Keep::Inside)));
    }
    out.sort_by(|(a, ..), (b, ..)| {
        a.start.segment.cmp(&b.start.segment).then(a.start.t.total_cmp(&b.start.t))
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AreaOps, Polygon, Rect};

    fn square(min: i32, max: i32) -> Polygon {
        Rect::new(Point::new(min, min), Point::new(max, max)).into()
    }

    #[test]
    fn values_follow_the_cuts() {
        let line = [(-1000, 500), (0, 500), (500, 500), (500, 500), (500, 3000)].map(Point::from);
        let widths = [1.0, 2.0, 3.0, 3.0, 5.0];
        let mut clipper = square(-500, 1000).path_clipper();
        let parts = split_line(&mut clipper, &line, false);
        let inside: Vec<bool> = parts.iter().map(|p| p.2).collect();
        assert_eq!(inside, [false, true, false]);
        let values: Vec<Vec<f64>> =
            parts.iter().map(|(p, points, _)| carry(p, points, &line, &widths)).collect();
        assert_eq!(values[0], [1.0, 1.5]);
        assert_eq!(values[1][..3], [1.5, 2.0, 3.0]);
        assert!((values[1][3] - 3.4).abs() < 1e-12);
        assert_eq!((values[2][0], values[2][1]), (values[1][3], 5.0));
    }

    #[test]
    fn closed_lines() {
        let ring = square(0, 1000);
        let values = [0.0, 1.0, 2.0, 3.0];
        // Cuts away the corner at (1000, 1000); the rest runs through the first point.
        let mut clipper = square(500, 2000).path_clipper();
        let parts = split_line(&mut clipper, &ring, true);
        assert_eq!(parts.len(), 2);
        for (piece, points, inside) in &parts {
            let carried = carry(piece, points, &ring, &values);
            let expected: &[f64] = if *inside { &[1.5, 2.0, 2.5] } else { &[2.5, 3.0, 0.0, 1.0, 1.5] };
            assert_eq!(carried, expected);
        }
        let mut around = square(-10, 2000).path_clipper();
        let parts = split_line(&mut around, &ring, true);
        assert_eq!((parts.len(), parts[0].2, parts[0].0.closed), (1, true, true));
        assert_eq!(carry(&parts[0].0, &parts[0].1, &ring, &values), values);
    }

    #[test]
    fn random_lines_keep_one_value_per_point() {
        let mut seed = 1u64;
        let mut below = |n: i32| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            ((seed >> 33) % n as u64) as i32
        };
        for size in [8, 60, 1000] {
            let mut clipper = Polygon::from(vec![
                Point::new(size / 4, size / 3),
                Point::new(size, size / 5),
                Point::new(size / 2, size),
            ])
            .path_clipper();
            for _ in 0..3000 {
                let line: Vec<Point> = (0..6).map(|_| Point::new(below(size), below(size))).collect();
                // Position as value: every carried value must land on its point.
                let values: Vec<glam::DVec2> = line.iter().map(|p| p.as_f64()).collect();
                for closed in [false, true] {
                    for (piece, points, _) in split_line(&mut clipper, &line, closed) {
                        let carried = carry(&piece, &points, &line, &values);
                        for (p, v) in points.iter().zip(carried) {
                            assert!(p.as_f64().distance(v) < 1.5, "{line:?} {piece:?} {points:?}");
                        }
                    }
                }
            }
        }
    }
}
