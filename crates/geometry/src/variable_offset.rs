use glam::DVec2;
use rslicer_clipper::{FillRule, Rings};

use crate::{ExPolygonRef, MultiPolygon, Point, Ring, region};

/// Offsets an area by a different distance at every point, with mitered corners. The outline between two points moves by
/// distances in between.
///
/// `distances` holds one value for each of [`ExPolygonRef::points`], in units, positive to grow. Miters longer than
/// `miter_limit` (at least 2) times the distance are squared.
// Orca: ClipperUtils.cpp::variable_offset, mittered_offset_path_scaled
pub fn variable_offset(area: ExPolygonRef<'_>, distances: &[f64], miter_limit: f64) -> MultiPolygon {
    assert_eq!(area.points().len(), distances.len(), "one distance per point");
    let mut raw = Rings::default();
    let mut outline = Vec::new();
    let mut start = 0;
    for ring in area.rings() {
        outline.clear();
        raw_outline(ring, &distances[start..start + ring.len()], miter_limit.max(2.0), &mut outline);
        raw.push(outline.iter().copied());
        start += ring.len();
    }
    // Everything wrong with the raw outlines winds around zero times or less.
    let rings: Vec<&Ring> = raw.iter().map(Ring::new).collect();
    region::collect(|w, out| w.merge(&rings[..], FillRule::Positive, out))
}

fn raw_outline(ring: &Ring, distances: &[f64], miter_limit: f64, out: &mut Vec<Point>) {
    let mut corners: Vec<(Point, f64)> = ring.iter().copied().zip(distances.iter().copied()).collect();
    corners.dedup_by_key(|c| c.0);
    while corners.len() > 1 && corners[0].0 == corners[corners.len() - 1].0 {
        corners.pop();
    }
    let n = corners.len();
    if n < 3 {
        return;
    }
    let min_cos = 2.0 / (miter_limit * miter_limit) - 1.0;
    let outward = |v: DVec2| -v.perp();
    let mut before = corners[0].0.as_f64() - corners[n - 1].0.as_f64();
    for i in 0..n {
        let (p, d) = corners[i];
        let at = p.as_f64();
        let after = corners[(i + 1) % n].0.as_f64() - at;
        let (length_before, length_after) = (before.length(), after.length());
        let (dir0, dir1) = (before / length_before, after / length_after);
        let (n0, n1) = (outward(dir0), outward(dir1));
        let (sin, cos) = (n0.perp_dot(n1), n0.dot(n1));
        let mut push = |q: DVec2| out.push(Point::from_f64(q));
        let miter = at + (n0 + n1) * (d / (1.0 + cos));
        if cos > -0.999 && sin * d <= 0.0 {
            // Concave. Where an edge is too short for the shifted edges to cross, a detour through the corner turns the
            // error into a loop of negative winding.
            let trimmed = (d * sin).abs() / (1.0 + cos);
            if 2.0 * trimmed <= length_before.min(length_after) {
                push(miter);
            } else {
                push(at + n0 * d);
                push(at);
                push(at + n1 * d);
            }
        } else if cos > min_cos {
            push(miter);
        } else {
            // Cut by the line at distance `d` across the bisector.
            let reach = (sin.atan2(cos).abs() / 4.0).tan() * d.abs();
            push(at + n0 * d + dir0 * reach);
            push(at + n1 * d - dir1 * reach);
        }
        before = after;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AreaOps, ExPolygon, MITER, Polygon, Rect};

    fn square(min: i32, max: i32) -> Polygon {
        Rect::new(Point::new(min, min), Point::new(max, max)).into()
    }

    #[test]
    fn equal_distances_match_the_plain_offset() {
        let mut hole = Polygon::circle(200_000.0, 100.0);
        hole.reverse();
        let mut area = ExPolygon::new(square(-1_000_000, 1_000_000));
        area.push_hole(&hole);
        let n = area.as_ref().points().len();
        for d in [-120_000.0, -40_000.0, 0.0, 30_000.0, 199_000.0, 250_000.0, -900_000.0] {
            let variable = variable_offset(area.as_ref(), &vec![d; n], 3.0);
            let plain = area.offset_with(d, MITER);
            assert!(variable.xor(&plain).area() < 1e-4 * area.area(), "{d}");
            assert_eq!(variable.len(), plain.len());
        }
    }

    #[test]
    fn distances_blend_along_edges() {
        let area = ExPolygon::new(square(0, 1_000_000));
        let grown = variable_offset(area.as_ref(), &[0.0, 0.0, 100_000.0, 100_000.0], 3.0);
        // The top moves up by 0.1 across its full, now longer, length; the sides lean out.
        assert!(
            (grown.area() / 1e10 - (100.0 + 10.0 * 1.0 + 2.0 * (11.0 * 1.0 / 2.0))).abs() < 1e-6,
            "{}",
            grown.area()
        );
    }

    #[test]
    fn spikes_and_repeated_points() {
        let points = [(0, 0), (0, 0), (1_000_000, 0), (1_000_000, 1000), (0, 1000), (0, 0)].map(Point::from);
        let area = ExPolygon::new(points.to_vec().into());
        assert!(variable_offset(area.as_ref(), &[-1000.0; 6], 2.0).is_empty());
        let grown = variable_offset(area.as_ref(), &[1000.0; 6], 2.0);
        assert_eq!(grown.area(), 1_002_000.0 * 3000.0);
        let needle =
            ExPolygon::new([(0, 0), (1_000_000, -100), (1_000_000, 100)].map(Point::from).to_vec().into());
        let grown = variable_offset(needle.as_ref(), &[1000.0; 3], 2.0);
        assert!((grown.bounds().min.x + 1000).abs() <= 1, "squared at the distance: {:?}", grown.bounds());
    }
}
