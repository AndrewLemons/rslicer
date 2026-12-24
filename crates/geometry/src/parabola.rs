use glam::DVec2;

use crate::{Point, Segment};

/// Points along a curved Voronoi edge: the parabola between `start` and `end` of all points as far from `focus` as from the
/// line through `directrix`.
///
/// Both ends are included, and so is the apex if it lies between them, where the edge comes closest to the outline. The
/// others are about `step` units apart, measured along the directrix. `marks` adds two points on either side of the apex,
/// at that multiple of the distance between focus and directrix.
///
/// If the focus lies on the directrix there is no curve, and only the ends are returned.
// Orca: Geometry/VoronoiUtils.cpp::VoronoiUtils::discretize_parabola. Arachne passes atan(transitioning_angle / 2) as marks.
pub fn discretize_parabola(
    focus: Point,
    directrix: Segment,
    start: DVec2,
    end: DVec2,
    step: f64,
    marks: Option<f64>,
) -> Vec<DVec2> {
    let along = directrix.vector().normalized();
    let origin = directrix.a.as_f64();
    let foot = origin + along * (focus.as_f64() - origin).dot(along);
    let depth = focus.as_f64() - foot;
    let d = depth.length();
    if d < 0.5 || along == DVec2::ZERO {
        return vec![start, end];
    }
    let up = depth / d;
    let (from, to) = ((start - foot).dot(along), (end - foot).dot(along));
    let mut out = vec![start];
    if (to - from).abs() > 1.0 {
        let marks = marks.map_or([0.0; 2], |m| [-m * d, m * d]);
        let steps = ((to - from).abs() / step).round().max(1.0);
        let special = [marks[0], 0.0, marks[1]].map(|x| (x - from) / (to - from));
        // Regular points give way to special ones next to them.
        let gap = 1.0 / (to - from).abs();
        let regular = (1..steps as usize).map(|i| i as f64 / steps);
        let regular = regular.filter(|t| special.iter().all(|s| (t - s).abs() > gap));
        let mut stops: Vec<f64> =
            regular.chain(special.into_iter().filter(|t| *t > gap && *t < 1.0 - gap)).collect();
        stops.sort_by(f64::total_cmp);
        stops.dedup_by(|b, a| *b - *a <= gap);
        out.extend(stops.into_iter().map(|t| {
            let x = from + (to - from) * t;
            foot + along * x + up * (x * x / (2.0 * d) + d / 2.0)
        }));
    }
    out.push(end);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn points_are_equally_far_from_both() {
        let focus = Point::new(300, 100_000);
        for (a, b) in [((-1000, 0), (1000, 0)), ((5000, 200), (-7000, 900))] {
            let line = Segment::new(a.into(), b.into());
            let on_curve = |x: f64| {
                let u = line.vector().normalized();
                let foot = line.a.as_f64() + u * (focus.as_f64() - line.a.as_f64()).dot(u);
                let depth = focus.as_f64() - foot;
                foot + u * x + depth * (x * x / (2.0 * depth.length_squared()) + 0.5)
            };
            for (from, to) in [(-150_000.0, 90_000.0), (90_000.0, -150_000.0), (20_000.0, 120_000.0)] {
                let points =
                    discretize_parabola(focus, line, on_curve(from), on_curve(to), 10_000.0, Some(0.4));
                for p in &points {
                    let to_line = line.vector().normalized().perp_dot(*p - line.a.as_f64()).abs();
                    assert!((p.distance(focus.as_f64()) - to_line).abs() < 1e-3);
                }
                let expected = f64::abs(to - from) / 10_000.0;
                assert!((points.len() as f64 - expected).abs() <= 4.0);
                assert_eq!(
                    points.contains(&on_curve(0.0))
                        || points.iter().any(|p| p.distance(on_curve(0.0)) < 1e-6),
                    from < 0.0 || to < 0.0
                );
                let order: Vec<f64> = points
                    .iter()
                    .map(|p| (*p - points[0]).dot(points[points.len() - 1] - points[0]))
                    .collect();
                assert!(order.is_sorted());
            }
        }
    }

    #[test]
    fn degenerate_edges() {
        let line = Segment::new(Point::ZERO, Point::new(1000, 0));
        let (a, b) = (DVec2::new(500.0, 0.0), DVec2::new(500.0, 900.0));
        assert_eq!(discretize_parabola(Point::new(500, 0), line, a, b, 10.0, None), [a, b]);
        assert_eq!(
            discretize_parabola(
                Point::new(500, 10),
                Segment::new(Point::ZERO, Point::ZERO),
                a,
                b,
                10.0,
                None
            ),
            [a, b]
        );
    }
}
