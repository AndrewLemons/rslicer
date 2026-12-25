use crate::{Point, Segment};

/// Drops points of an open path that lie within `tolerance` units of the simplified one (Douglas-Peucker).
///
/// The ends stay, and the kept points are a subsequence of the input.
pub fn simplify_path(points: &[Point], tolerance: f64) -> Vec<Point> {
    let mut out = Vec::new();
    simplify_path_into(points, tolerance, &mut out);
    out
}

/// [`simplify_path`] appending to `out`, to reuse its allocation.
// Orca: MultiPoint.cpp::MultiPoint::_douglas_peucker
pub fn simplify_path_into(points: &[Point], tolerance: f64, out: &mut Vec<Point>) {
    let Some(&first) = points.first() else { return };
    out.push(first);
    if points.len() == 1 {
        return;
    }
    /// A zigzag gives away a single point at each division, so looking at all others each time would take time with the
    /// square of their number. After this many looks, and as many for each point, long parts are divided near their middle.
    const LOOKS: usize = 1 << 22;
    const LOOKS_PER_POINT: usize = 64;
    const LONG: usize = 256;
    let mut looks = LOOKS.max(LOOKS_PER_POINT * points.len());
    let tolerance_sq = tolerance * tolerance;
    let mut anchor = 0;
    let mut pending = vec![points.len() - 1];
    while let Some(&floater) = pending.last() {
        let chord = Segment::new(points[anchor], points[floater]);
        let count = floater - anchor;
        let is_halved = looks == 0 && count > LONG;
        let middle = anchor + count / 2;
        let (from, to) =
            if is_halved { (middle - LONG / 8, middle + LONG / 8) } else { (anchor + 1, floater) };
        looks = looks.saturating_sub(to - from);
        let mut farthest = (0.0, anchor);
        for (i, &p) in points[..to].iter().enumerate().skip(from) {
            let distance_sq = chord.distance_sq(p);
            if distance_sq > farthest.0 {
                farthest = (distance_sq, i);
            }
        }
        if is_halved {
            pending.push(if farthest.0 > 0.0 { farthest.1 } else { middle });
        } else if farthest.0 <= tolerance_sq {
            out.push(points[floater]);
            anchor = floater;
            pending.pop();
        } else {
            pending.push(farthest.1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn points(coords: &[(i32, i32)]) -> Vec<Point> {
        coords.iter().map(|&c| c.into()).collect()
    }

    // Orca: test_polygon.cpp / test_geometry.cpp Douglas-Peucker cases.
    #[test]
    fn keeps_what_matters() {
        let line = points(&[(0, 0), (50, 0), (100, 0), (125, 0), (150, 0)]);
        assert_eq!(simplify_path(&line, 1.0), points(&[(0, 0), (150, 0)]));
        let bent = points(&[(0, 0), (100, 0), (125, 10), (150, 0), (300, 0)]);
        assert_eq!(simplify_path(&bent, 25.0), points(&[(0, 0), (300, 0)]));
        assert_eq!(simplify_path(&bent, 5.0).len(), 5);
        assert!(simplify_path(&[], 1.0).is_empty());
        assert_eq!(simplify_path(&line[..1], 1.0).len(), 1);
    }

    #[test]
    fn long_zigzags_take_no_longer_per_point() {
        let zigzag: Vec<Point> =
            (0..200_000).map(|i| Point::new(i / 2 * 100, (i + 1) / 2 % 2 * 10_000)).collect();
        let start = std::time::Instant::now();
        assert_eq!(simplify_path(&zigzag, 10.0), zigzag);
        assert!(start.elapsed().as_secs() < 5);
    }

    #[test]
    fn measures_against_the_segment_not_the_line() {
        // The middle point is on the infinite line but far beyond the end.
        let spike = points(&[(0, 0), (1000, 0), (10, 0)]);
        assert_eq!(simplify_path(&spike, 5.0).len(), 3);
    }
}
