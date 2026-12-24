//! Fills what lines leave free in solid areas.

use std::ops::ControlFlow;

use rslicer_geometry::{
    AreaOps, Join, MITER, MultiPolygon, Path, Point, Rect, SegmentTree, ThickPolyline, UNITS_PER_MM,
    medial_axis, mm_to_units_f64, order_points,
};
use rslicer_print::Flow;

/// Lines along the gaps that `covered` leaves in `area`, shorter ones than `min_length` left out.
// Orca: FillBase.cpp::Fill::_create_gap_fill
pub(crate) fn find(
    area: &MultiPolygon,
    covered: &MultiPolygon,
    flow: &Flow,
    min_length: f64,
) -> Vec<ThickPolyline> {
    /// Part of a line's width that neighbours may overlap.
    const OVERLAP: f64 = 0.4;
    let free = area.difference(covered);
    if free.is_empty() {
        return Vec::new();
    }
    let spacing = flow.spacing() * UNITS_PER_MM;
    let (min, max) = (0.2 * spacing * (1.0 - OVERLAP), 2.0 * spacing);
    let wide = free.offset_twice(-max / 2.0, max / 2.0 + 1.0, MITER);
    let gaps = free.offset_twice(-min / 2.0, min / 2.0, MITER).difference(&wide);
    let gaps: Vec<_> = gaps.iter().collect();
    let starts: Vec<Point> = gaps.iter().map(|g| g.points()[0]).collect();
    let mut out = Vec::new();
    for i in order_points(&starts, None) {
        for gap in gaps[i].simplify(mm_to_units_f64(0.00125)).iter() {
            out.extend(medial_axis(gap, min, max).into_iter().filter(|l| l.length() >= min_length));
        }
    }
    out
}

/// An item of a sequence of lines and gaps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Item {
    Line(usize),
    Gap { index: usize, turned: bool },
}

#[derive(Clone, Copy)]
struct Stop {
    item: Item,
    enter: Point,
    leave: Point,
}

/// Decides when to fill gaps among lines with a fixed order: each after the lines next to it, where that adds the least
/// travel.
// Orca: FillBase.cpp::insert_gap_fill
pub(crate) fn schedule(lines: &[&Path], gaps: &[ThickPolyline], spacing: f64) -> Vec<Item> {
    let mut stops: Vec<Stop> = lines
        .iter()
        .enumerate()
        .map(|(i, l)| Stop { item: Item::Line(i), enter: l[0], leave: l[l.len() - 1] })
        .collect();
    let ends = |i: usize| (gaps[i].points[0], gaps[i].points[gaps[i].points.len() - 1]);
    let stop = |index: usize, turned: bool| {
        let (a, b) = ends(index);
        let (enter, leave) = if turned { (b, a) } else { (a, b) };
        Stop { item: Item::Gap { index, turned }, enter, leave }
    };
    // A loop can start anywhere.
    let entry = |i: usize, from: Point| gaps[i].path().closest_point(from).map_or(from, |(_, p)| p);

    let mut appended = stops.clone();
    appended.extend((0..gaps.len()).map(|i| stop(i, false)));
    if lines.is_empty() {
        return appended.into_iter().map(|s| s.item).collect();
    }
    let tree = SegmentTree::from_paths(lines.iter().copied());
    for (index, gap) in gaps.iter().enumerate() {
        let after = last_neighbour(&tree, gap, spacing);
        let mut best: Option<(f64, usize, Stop)> = None;
        let mut lines_before = 0;
        for slot in 0..=stops.len() {
            if slot > 0 && matches!(stops[slot - 1].item, Item::Line(_)) {
                lines_before += 1;
            }
            if after.is_some_and(|line| lines_before <= line) {
                continue;
            }
            let before = slot.checked_sub(1).map(|i| stops[i].leave);
            let next = stops.get(slot).map(|s| s.enter);
            let distance = |a: Option<Point>, b: Option<Point>| a.zip(b).map_or(0.0, |(a, b)| a.distance(b));
            let mut consider = |stop: Stop| {
                let added = distance(before, Some(stop.enter)) + distance(Some(stop.leave), next)
                    - distance(before, next);
                if best.is_none_or(|(least, ..)| added < least) {
                    best = Some((added, slot, stop));
                }
            };
            if gap.is_loop() {
                let Some(from) = before.or(next) else { continue };
                let at = entry(index, from);
                consider(Stop { enter: at, leave: at, ..stop(index, false) });
            } else {
                consider(stop(index, false));
                consider(stop(index, true));
            }
        }
        if let Some((_, slot, stop)) = best {
            stops.insert(slot, stop);
        }
    }
    let travel = |stops: &[Stop]| {
        let mut at = stops[0].leave;
        let mut sum = 0.0;
        for stop in &stops[1..] {
            let (enter, leave) = match stop.item {
                Item::Gap { index, .. } if gaps[index].is_loop() => {
                    let p = entry(index, at);
                    (p, p)
                }
                _ => (stop.enter, stop.leave),
            };
            sum += at.distance(enter);
            at = leave;
        }
        sum
    };
    let best = if travel(&appended) <= travel(&stops) { appended } else { stops };
    best.into_iter().map(|s| s.item).collect()
}

/// The last line that lies next to a gap.
fn last_neighbour(tree: &SegmentTree, gap: &ThickPolyline, spacing: f64) -> Option<usize> {
    let radius = 0.5 * gap.widths.iter().copied().fold(0.0, f64::max) + spacing;
    let mut last = None;
    for (segment, _) in gap.segments() {
        let steps = (segment.length() / (0.5 * spacing)).ceil().max(1.0);
        for k in 0..=steps as u32 {
            let p = segment.point_at(f64::from(k) / steps);
            let _ = tree.visit_in_rect(Rect::from_points([p]).inflated(radius), |i, line| {
                if line.distance_sq(p) <= radius * radius {
                    last = last.max(Some(tree.locate(i).0));
                }
                ControlFlow::Continue(())
            });
        }
    }
    last
}

/// How outlines of covered areas are joined.
pub(crate) const COVER: Join = Join::Square;

#[cfg(test)]
mod tests {
    use rslicer_geometry::{Polygon, glam::DVec2};

    use super::*;

    fn mm(x: f64, y: f64) -> Point {
        Point::from_mm(DVec2::new(x, y))
    }

    #[test]
    fn fills_a_slit() {
        let flow = Flow::new(0.45, 0.2, 0.4).unwrap();
        let area = Polygon::from(Rect::new(mm(0.0, 0.0), mm(10.0, 5.0))).merged();
        let covered = [
            Polygon::from(Rect::new(mm(0.0, 0.0), mm(10.0, 2.0))),
            Polygon::from(Rect::new(mm(0.0, 2.3), mm(10.0, 5.0))),
        ];
        let gaps = find(&area, &covered.merged(), &flow, 0.0);
        assert_eq!(gaps.len(), 1);
        assert!((gaps[0].length() - mm_to_units_f64(10.0)).abs() < mm_to_units_f64(0.4), "{gaps:?}");
        assert!(gaps[0].widths.iter().all(|w| (w - mm_to_units_f64(0.3)).abs() < 100.0), "{gaps:?}");
        assert!(find(&area, &covered.merged(), &flow, mm_to_units_f64(20.0)).is_empty());
    }

    #[test]
    fn gaps_wait_for_their_neighbours() {
        let lines: Vec<Vec<Point>> =
            (0..6).map(|i| vec![mm(0.0, f64::from(i)), mm(10.0, f64::from(i))]).collect();
        let lines: Vec<&Path> = lines.iter().map(|l| Path::new(l)).collect();
        let gap = |y: f64| ThickPolyline::uniform(vec![mm(0.0, y), mm(10.0, y)], mm_to_units_f64(0.3));
        let order = schedule(&lines, &[gap(1.5), gap(3.5)], mm_to_units_f64(0.4));
        let at = |item: Item| order.iter().position(|&i| i == item).unwrap();
        let gap_at = |g: usize| {
            order.iter().position(|i| matches!(i, Item::Gap { index, .. } if *index == g)).unwrap()
        };
        assert_eq!(order.len(), 8);
        assert!(gap_at(0) > at(Item::Line(2)) && gap_at(0) < at(Item::Line(4)), "{order:?}");
        assert!(gap_at(1) > at(Item::Line(4)), "{order:?}");
    }
}
