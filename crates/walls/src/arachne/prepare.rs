//! Cleans outlines so that their skeleton has no tiny branches.

use rslicer_geometry::{Area, AreaOps, ExPolygon, MITER, MultiPolygon, Point, Polygon, Ring};

use super::{Params, refine};

/// Corners that turn less than this, in radians, are removed.
const STRAIGHT: f64 = 0.005;

/// Closes gaps and removes spikes and details smaller than the allowed deviation.
// Orca: Arachne/WallToolPaths.cpp::generate. The skeleton copes with outlines that nearly touch, so they are not pushed apart.
pub fn clean(area: &(impl Area + ?Sized), params: &Params) -> MultiPolygon {
    let margin = params.max_deviation / 2.0;
    let smooth = area.offset_twice(-margin, 2.0 * margin, MITER).offset(-margin);
    let mut points = Vec::new();
    let simplify = |ring: &Ring, points: &mut Vec<Point>| {
        points.clear();
        points.extend(ring.iter().chain(ring.first()));
        refine::simplify(points, None, true, params.resolution, params.max_deviation);
        points.pop();
        remove_straight_corners(points);
        points.len() >= 3
    };
    let mut simple: Vec<Polygon> = Vec::new();
    for ring in smooth.rings() {
        if simplify(ring, &mut points) {
            simple.push(points.clone().into());
        }
    }
    // Simplified outlines may cross.
    let min_area = (params.outer_spacing / 2.0).powi(2);
    let merged = simple.merged().without_small(min_area);
    let mut out = MultiPolygon::default();
    for part in merged.iter() {
        let mut rings: Vec<Polygon> = Vec::new();
        for (i, ring) in part.rings().enumerate() {
            points.clear();
            points.extend_from_slice(ring);
            remove_straight_corners(&mut points);
            if points.len() >= 3 {
                rings.push(points.clone().into());
            } else if i == 0 {
                break;
            }
        }
        if !rings.is_empty() {
            out.push(ExPolygon::from_rings(rings.iter().map(|r| &**r)).as_ref());
        }
    }
    out
}

/// Removes corners where a ring goes straight on or turns back. Of several in a row every other one stays at first, so
/// that round outlines remain round.
// Orca: Arachne/WallToolPaths.cpp::removeColinearEdges and removeDegenerateVerts
fn remove_straight_corners(points: &mut Vec<Point>) {
    loop {
        let n = points.len();
        if n < 3 {
            return;
        }
        let mut kept = Vec::with_capacity(n);
        let mut previous = points[n - 1];
        let mut removed_last = false;
        for i in 0..n {
            let p = points[i];
            let next = if i + 1 < n { points[i + 1] } else { kept.first().copied().unwrap_or(points[0]) };
            let (a, b) = ((p - previous).as_f64(), (next - p).as_f64());
            let straight = a.perp_dot(b).abs() <= STRAIGHT * a.length() * b.length();
            if straight && !removed_last {
                removed_last = true;
                continue;
            }
            removed_last = false;
            kept.push(p);
            previous = p;
        }
        if kept.len() == n {
            return;
        }
        *points = kept;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn straight_corners_go() {
        let mut ring: Vec<Point> = [
            (0, 0),
            (5000, 0),
            (10_000, 0),
            (10_000, 10_000),
            (10_000, 15_000),
            (10_000, 10_000),
            (0, 10_000),
            (0, 1),
        ]
        .map(Point::from)
        .to_vec();
        remove_straight_corners(&mut ring);
        assert_eq!(ring.len(), 4, "{ring:?}");
        let mut circle = Polygon::regular(1e6, 2000).to_vec();
        remove_straight_corners(&mut circle);
        assert!((600..=1300).contains(&circle.len()), "{}", circle.len());
    }
}
