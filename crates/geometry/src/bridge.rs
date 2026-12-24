use std::f64::consts::{FRAC_PI_2, PI};

use glam::DVec2;
use rslicer_clipper::Pieces;

use crate::{
    Area, AreaOps, EPSILON, ExPolygon, Keep, Moments, MultiPolygon, Path, Point, PointsExt, Polyline, Rect,
    Ring, Rotation, Segment, SegmentTree,
};

/// Finds in which direction lines can span an area that hangs over a gap, and which part of it they cover.
///
/// Angles are in radians from the x axis, in `0..PI`.
// Orca: BridgeDetector.cpp
pub struct BridgeDetector {
    area: MultiPolygon,
    spacing: f64,
    /// Outlines of the slightly grown area where they run over the layer below.
    supported_edges: Vec<Polyline>,
    anchors: MultiPolygon,
}

impl BridgeDetector {
    /// `area` hangs over `lower`, the layer below. `spacing` is the distance between test lines, usually that of the
    /// extrusions or finer.
    pub fn new(area: &impl Area, lower: &impl Area, spacing: f64) -> Self {
        let area = area.merged();
        let grown = area.offset(spacing);
        // Holes of the layer below do not suggest directions.
        let contours: Vec<&Ring> = lower.outlines().filter(|r| r.is_ccw()).collect();
        let outlines: Vec<Polyline> = grown.rings().map(|r| r.open_at(0)).collect();
        let supported_edges = contours.clip_paths(outlines.iter().map(|p| &**p), Keep::Inside);
        let anchors = grown.intersection(&lower.snug());
        Self { area, spacing, supported_edges, anchors }
    }

    /// The angle at which the greatest length of lines rests on both ends; among nearly equal ones, that with the shortest
    /// spans. `None` if no line does.
    pub fn best_angle(&self) -> Option<f64> {
        self.best_of(&self.candidate_angles())
    }

    /// Whether any line at this angle rests on both ends. Both may be on the same anchor; whether anything gets bridged is
    /// for [`BridgeDetector::coverage`] to say.
    pub fn is_bridgeable(&self, angle: f64) -> bool {
        self.best_of(&[angle]).is_some()
    }

    // Orca: BridgeDetector.cpp::BridgeDetector::detect_angle
    fn best_of(&self, angles: &[f64]) -> Option<f64> {
        if self.supported_edges.is_empty() || self.anchors.is_empty() {
            return None;
        }
        let anchors = SegmentTree::from(&self.anchors);
        // Half as far as the anchors reach, so that lines end inside them and not on their outline.
        let mut clipper = self.area.offset(0.5 * self.spacing).path_clipper();
        let mut spans = Pieces::default();
        // Total and longest length of anchored lines per angle.
        let mut results: Vec<(f64, f64, f64)> = Vec::new();
        for &angle in angles {
            let lines = self.test_lines(angle);
            clipper.clip_lines(lines.iter().map(|s| &s[..]), Keep::Inside, &mut spans);
            let (mut total, mut longest) = (0.0, 0.0f64);
            for (_, points) in spans.iter() {
                let (a, b) = (points[0], points[points.len() - 1]);
                if anchors.contains(a) && anchors.contains(b) {
                    total += a.distance(b);
                    longest = longest.max(a.distance(b));
                }
            }
            if total > 0.0 {
                results.push((total, longest, angle));
            }
        }
        results.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut best = *results.first()?;
        for &candidate in &results[1..] {
            if best.0 - candidate.0 >= self.spacing {
                break;
            }
            if candidate.1 < best.1 {
                best = candidate;
            }
        }
        Some(best.2.rem_euclid(PI))
    }

    /// Parallel lines across the anchors.
    fn test_lines(&self, angle: f64) -> Vec<[Point; 2]> {
        let turn = Rotation::new(angle);
        let bounds = self.anchors.points().bounds_rotated(turn.inverse());
        let count = (f64::from(bounds.max.y) - f64::from(bounds.min.y)) / self.spacing;
        (0..=count as usize)
            .map(|i| {
                let y = f64::from(bounds.min.y) + i as f64 * self.spacing;
                [bounds.min.x, bounds.max.x]
                    .map(|x| Point::from_f64(DVec2::from_angle(angle).rotate(DVec2::new(f64::from(x), y))))
            })
            .collect()
    }

    /// Every 5°, along every edge of the area, and across the mouth of every open anchor.
    // Orca: BridgeDetector.cpp::BridgeDetector::bridge_direction_candidates
    fn candidate_angles(&self) -> Vec<f64> {
        const STEP: f64 = PI / 36.0;
        const SAME: f64 = PI / 180.0;

        let edges = self.area.rings().flat_map(|r| r.segments()).map(|s| s.vector());
        let mouths = self.supported_edges.iter().filter(|e| !e.is_closed()).map(|e| e[e.len() - 1] - e[0]);
        let along = edges.chain(mouths).filter(|v| !v.is_zero()).map(|v| v.angle().rem_euclid(PI));
        let mut angles: Vec<f64> = (0..36).map(|i| f64::from(i) * STEP).chain(along).collect();
        angles.sort_by(f64::total_cmp);
        angles.dedup_by(|b, a| *b - *a < SAME);
        while angles.len() > 1 && angles[angles.len() - 1] > PI - SAME {
            angles.pop();
        }
        angles
    }

    /// The part of the area that lines at `angle` can cover while resting on both ends, in strips as wide as the spacing.
    /// It reaches half way into the anchors.
    // Orca: BridgeDetector.cpp::BridgeDetector::coverage, precise variant
    pub fn coverage(&self, angle: f64) -> MultiPolygon {
        // Turn everything so that the lines run along y.
        let turn = Rotation::new(FRAC_PI_2 - angle);
        let mut anchors = self.anchors.clone();
        anchors.points_mut().rotate(turn);
        let mut covered: Vec<ExPolygon> = Vec::new();
        for area in self.area.iter() {
            let mut area = area.to_owned();
            area.points_mut().rotate(turn);
            for part in area.offset(0.5 * self.spacing).iter() {
                self.cover_strips(&part, &anchors, &mut covered);
            }
        }
        // Merge before turning back, while the strips still share their edges exactly.
        let mut covered = covered.merged();
        covered.points_mut().rotate(turn.inverse());
        covered
    }

    fn cover_strips(&self, part: &impl Area, anchors: &MultiPolygon, covered: &mut Vec<ExPolygon>) {
        let bounds = part.outlines().fold(Rect::EMPTY, |b, r| b.union(r.bounds()));
        // Strips are tested without their outer quarters, so that touching an anchor sideways is not enough.
        let margin = (self.spacing / 4.0) as i32;
        let step = (self.spacing as i32).max(4);
        let strip = |x0: i32, x1: i32, y0: i32, y1: i32| -> crate::Polygon {
            Rect::new(Point::new(x0, y0), Point::new(x1, y1)).into()
        };
        let mut x = bounds.min.x;
        while x < bounds.max.x {
            // The last strip takes the remainder.
            let end = if x.saturating_add(step + step / 2) >= bounds.max.x { bounds.max.x } else { x + step };
            let (left, right) = (x + margin, end - margin);
            if left < right {
                for span in part.intersection(&strip(left, right, bounds.min.y, bounds.max.y)).iter() {
                    let rests = span.intersection(anchors);
                    if rests.len() < 2 {
                        continue;
                    }
                    // Trim what sticks out beyond the anchors, and restore the margins.
                    let middles = rests.iter().map(|r| r.bounds().center().y);
                    let (bottom, top) =
                        middles.fold((i32::MAX, i32::MIN), |(lo, hi), y| (lo.min(y), hi.max(y)));
                    let mut span = span.to_owned();
                    for p in span.points_mut() {
                        p.y = p.y.clamp(bottom, top);
                        p.x = if p.x <= left + 1 {
                            x
                        } else if p.x >= right - 1 {
                            end
                        } else {
                            p.x
                        };
                    }
                    covered.push(span);
                }
            }
            x = end;
        }
    }
}

/// The direction for bridges that leaves the least of the unsupported outline parallel to them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BridgeDirection {
    /// Angle from the x axis in radians, in `0..PI`.
    pub angle: f64,
    /// Length of unsupported outline as seen along the bridges, in units.
    pub unsupported: f64,
}

/// Chooses a bridging direction for `area`, which rests on `anchors` where they overlap.
// Orca: BridgeDetector.hpp::detect_bridging_direction
pub fn bridging_direction(area: &impl Area, anchors: &impl Area) -> BridgeDirection {
    let overhang = area.difference(anchors);
    let outlines: Vec<Polyline> = overhang.rings().map(|r| r.open_at(0)).collect();
    let floating =
        anchors.offset(f64::from(EPSILON)).clip_paths(outlines.iter().map(|p| &**p), Keep::Outside);
    bridging_direction_over(&floating, &overhang)
}

/// [`bridging_direction`] for known unsupported edges. Without any, bridges run across the shorter extent.
pub fn bridging_direction_over(floating: &[Polyline], overhang: &MultiPolygon) -> BridgeDirection {
    let edges: Vec<DVec2> =
        floating.iter().flat_map(|p| Path::segments(p)).map(|s: Segment| s.vector().as_f64()).collect();
    let mut angles: Vec<f64> =
        edges.iter().filter(|v| **v != DVec2::ZERO).map(|v| v.to_angle().rem_euclid(PI)).collect();
    if angles.is_empty() {
        let axes = Moments::of_rings(overhang.rings()).principal_axes();
        let angle = axes.map_or(0.0, |[_, (shortest, _)]| shortest.to_angle().rem_euclid(PI));
        return BridgeDirection { angle, unsupported: 0.0 };
    }
    // Directions closer than a thousandth of a radian are one.
    angles.sort_by(f64::total_cmp);
    angles.dedup_by(|b, a| *b - *a < 1e-3);
    let mut best = BridgeDirection { angle: 0.0, unsupported: f64::INFINITY };
    for angle in angles {
        let across = DVec2::from_angle(angle).perp();
        let unsupported = edges.iter().map(|e| e.dot(across).abs()).sum();
        if unsupported < best.unsupported {
            best = BridgeDirection { angle, unsupported };
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Polygon;

    const MM: f64 = 100_000.0;

    fn rect(x0: i32, y0: i32, x1: i32, y1: i32) -> Polygon {
        let at = |x: i32, y: i32| Point::new(x * 100_000, y * 100_000);
        Rect::new(at(x0, y0), at(x1, y1)).into()
    }

    fn degrees(angle: f64) -> f64 {
        angle.to_degrees().round() % 180.0
    }

    /// Checks everything in two orientations.
    fn check(area: &Polygon, lower: &[Polygon], expected: f64, covered_mm2: f64) {
        for turned in [0.0f64, 30.0] {
            let turn = Rotation::new(turned.to_radians());
            let rotated = |p: &Polygon| {
                let mut p = p.clone();
                p.rotate(turn);
                p
            };
            let lower: Vec<Polygon> = lower.iter().map(rotated).collect();
            let area = rotated(area);
            let detector = BridgeDetector::new(&area, &lower, 0.2 * MM);
            let angle = detector.best_angle().unwrap();
            assert_eq!(degrees(angle), expected + turned);
            assert!(detector.is_bridgeable(angle));
            let covered = detector.coverage(angle).intersection(&area).area() / MM.powi(2);
            assert!((covered - covered_mm2).abs() < 0.02 * covered_mm2, "{covered}");
            let simple = bridging_direction(&area, &lower);
            assert_eq!(degrees(simple.angle), expected + turned);
        }
    }

    // Slic3r: t/bridges.t, which the reference no longer runs.
    #[test]
    fn spans_between_two_sides() {
        check(&rect(0, 0, 20, 10), &[rect(-2, 0, 0, 10), rect(20, 0, 22, 10)], 0.0, 200.0);
        check(&rect(0, 0, 20, 10), &[rect(0, -2, 20, 0), rect(0, 10, 20, 12)], 90.0, 200.0);
    }

    #[test]
    fn frame_prefers_the_short_span() {
        let around = rect(-2, -2, 22, 12).difference(&rect(0, 0, 20, 10));
        let detector = BridgeDetector::new(&rect(0, 0, 20, 10), &around, 0.5 * MM);
        assert_eq!(degrees(detector.best_angle().unwrap()), 90.0);
        assert_eq!(degrees(bridging_direction(&rect(0, 0, 20, 10), &around).angle), 90.0);
    }

    #[test]
    fn partial_and_missing_support() {
        // Only the lower half has something to rest on at the right.
        let detector =
            BridgeDetector::new(&rect(0, 0, 20, 10), &[rect(-2, 0, 0, 10), rect(20, 0, 22, 5)], 0.2 * MM);
        let covered = detector.coverage(0.0).intersection(&rect(0, 0, 20, 10)).area() / MM.powi(2);
        assert!((covered - 100.0).abs() < 5.0, "{covered}");
        let ledge = BridgeDetector::new(&rect(0, 0, 20, 10), &rect(-2, 0, 0, 10), 0.2 * MM);
        assert!(ledge.coverage(0.0).is_empty());
        let floating = BridgeDetector::new(&rect(0, 0, 20, 10), &rect(100, 0, 110, 10), 0.2 * MM);
        assert_eq!(floating.best_angle(), None);
    }
}
