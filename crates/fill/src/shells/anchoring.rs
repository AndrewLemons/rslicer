//! Finds what bridges can rest on.

use std::f64::consts::{FRAC_PI_2, PI};

use rslicer_geometry::{
    AreaOps, MultiPolygon, PointsExt, Polyline, Rotation, Segment, SegmentTree, mm_to_units_f64,
};
use rslicer_print::Flow;

use crate::scan::{ByLine, Scan};
use crate::trace::Tracer;

/// The direction across the lines nearest to the outline of `area`, in radians within `PI/2..3*PI/2`.
///
/// Directions within 18 degrees count as the same.
// Orca: PrintObject.cpp::bridge_over_infill, determine_bridging_angle
pub(super) fn bridging_angle(area: &MultiPolygon, anchors: &[Polyline]) -> f64 {
    let tree = SegmentTree::from_paths(anchors.iter().map(|l| &**l));
    let segments: Vec<Segment> = anchors.iter().flat_map(|l| l.segments()).collect();
    let step = mm_to_units_f64(2.0);
    let mut votes: Vec<f64> = Vec::new();
    for ring in area.rings() {
        let mut since_last = 0.0;
        for edge in ring.segments() {
            let length = edge.a.distance(edge.b);
            since_last += length;
            if since_last <= step {
                continue;
            }
            since_last = 0.0;
            let count = (length / step).ceil();
            votes.extend((0..count as u32).filter_map(|i| {
                let nearest = tree.nearest(edge.a.lerp(edge.b, f64::from(i) / count))?;
                let line = segments[nearest.segment];
                Some((line.b - line.a).angle().rem_euclid(PI) + FRAC_PI_2)
            }));
        }
    }
    votes.sort_by(f64::total_cmp);

    // The window with most votes wins. Angles wrap around, so the votes repeat half a turn further.
    let window = 0.1 * PI;
    let around: Vec<f64> =
        [-PI, 0.0, PI].iter().flat_map(|turn| votes.iter().map(move |v| v + turn)).collect();
    let mut best = (0, 0.0);
    let (mut start, mut end, mut sum) = (0, 0, 0.0);
    for &center in &votes {
        while end < around.len() && around[end] <= center + window {
            sum += around[end];
            end += 1;
        }
        while around[start] < center - window {
            sum -= around[start];
            start += 1;
        }
        if end - start > best.0 {
            best = (end - start, sum / (end - start) as f64);
        }
    }
    best.1
}

/// Extends `area` along `angle` to the next anchor on both sides, and a line's width further, in strips `step` wide.
///
/// With `keep_contact`, an anchor that the area just covers counts too.
// Orca: PrintObject.cpp::bridge_over_infill, construct_anchored_polygon
pub(super) fn stretch_to_anchors(
    area: &MultiPolygon,
    anchors: &[Polyline],
    flow: &Flow,
    angle: f64,
    step: f64,
    keep_contact: bool,
) -> MultiPolygon {
    if area.is_empty() {
        return MultiPolygon::new();
    }
    let upright = Rotation::new(FRAC_PI_2 - angle);
    let mut area = area.clone();
    area.points_mut().rotate(upright);
    let bounds = area.bounds();
    let step = step.round().max(1.0) as i64;
    let count = (bounds.size().x + step - 1).div_euclid(step).max(1) as usize;
    let scan = Scan { start: i64::from(bounds.min.x) + step / 2, step, count };

    let (mut area_crossings, mut anchor_crossings) = (ByLine::default(), ByLine::default());
    area_crossings.sort_segments(scan, area.rings().flat_map(|r| r.segments()));
    let turned = anchors.iter().flat_map(|l| l.segments());
    anchor_crossings
        .sort_segments(scan, turned.map(|s| Segment { a: s.a.rotated(upright), b: s.b.rotated(upright) }));

    let width = mm_to_units_f64(flow.width());
    let contact = if keep_contact { width + 10.0 } else { 0.0 };
    let mut tracer = Tracer::new(step, 6.0 * mm_to_units_f64(flow.spacing()));
    let mut sections: Vec<[f64; 2]> = Vec::new();
    for i in 0..count {
        let anchors = anchor_crossings.of(i);
        sections.clear();
        for pair in area_crossings.of(i).as_chunks::<2>().0 {
            let (low, high) = (pair[0].0, pair[1].0);
            let below = anchors[..anchors.partition_point(|&(y, _)| y < low + contact)].last();
            let above = anchors.get(anchors.partition_point(|&(y, _)| y <= high - contact));
            let section = [below.map_or(low, |a| a.0 - width), above.map_or(high, |a| a.0 + width)];
            match sections.last_mut() {
                Some(last) if section[0] <= last[1] => {
                    *last = [last[0].min(section[0]), last[1].max(section[1])];
                }
                _ => sections.push(section),
            }
            // Stretching far down can reach more than one section.
            while let [.., a, b] = &mut sections[..]
                && b[0] <= a[1]
            {
                *a = [a[0].min(b[0]), a[1].max(b[1])];
                sections.pop();
            }
        }
        tracer.advance(scan.start + i as i64 * step, &sections);
    }
    let mut out = tracer.finish().snug();
    out.points_mut().rotate(upright.inverse());
    out
}

#[cfg(test)]
mod tests {
    use rslicer_geometry::{Point, Polygon, Rect};

    use super::*;

    fn mm(x: f64, y: f64) -> Point {
        Point::from_mm(rslicer_geometry::glam::DVec2::new(x, y))
    }

    fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> MultiPolygon {
        Polygon::from(Rect::new(mm(x0, y0), mm(x1, y1))).merged()
    }

    /// Upright lines every 5 mm.
    fn lines() -> Vec<Polyline> {
        (-10..=10).map(|i| vec![mm(f64::from(i) * 5.0, -50.0), mm(f64::from(i) * 5.0, 50.0)].into()).collect()
    }

    #[test]
    fn bridges_run_across_the_lines_below() {
        let area = rect(-7.0, -3.0, 6.0, 9.0);
        let angle = bridging_angle(&area, &lines());
        assert!((angle - PI).abs() < 1e-9, "{angle}");
        // Lines just left and right of the direction of the x axis are close to each other.
        let slightly: Vec<Polyline> = (-20..=20)
            .map(|i| {
                let (y, tilt) = (f64::from(i) * 2.0, if i % 2 == 0 { 1.0 } else { -1.0 });
                vec![mm(-50.0, y - tilt), mm(50.0, y + tilt)].into()
            })
            .collect();
        let angle = bridging_angle(&area, &slightly).rem_euclid(PI);
        assert!((angle - FRAC_PI_2).abs() < 0.02, "{angle}");
    }

    #[test]
    fn bridges_reach_the_next_line() {
        let flow = Flow::bridging(0.4, 0.4).unwrap();
        let area = rect(-7.0, -3.0, 6.0, 9.0);
        let out = stretch_to_anchors(&area, &lines(), &flow, 0.0, mm_to_units_f64(0.4), false);
        let bounds = out.bounds();
        assert!((bounds.min.to_mm().x + 10.4).abs() < 0.001, "{bounds:?}");
        assert!((bounds.max.to_mm().x - 10.4).abs() < 0.001, "{bounds:?}");
        assert!((bounds.size().to_mm().y - 12.2).abs() < 0.21, "{bounds:?}");
        assert_eq!(out.len(), 1);
    }
}
