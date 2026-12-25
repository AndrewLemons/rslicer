//! Finds what bridges can rest on.

use std::f64::consts::{FRAC_PI_2, PI};
use std::ops::ControlFlow;

use rslicer_geometry::{
    AreaOps, MultiPolygon, PointsExt, Rect, Rotation, Segment, SegmentTree, mm_to_units_f64,
};
use rslicer_print::Flow;

use crate::scan::{ByLine, Scan};
use crate::trace::Tracer;

/// Votes are counted in steps of one degree.
const DEGREES: usize = 180;
/// Lines this many degrees apart no longer vote for the same direction; the closer they are, the more they do.
const ALIKE: isize = 36;
/// How many mm of outline cast one vote.
const VOTE: f64 = 2.0;
/// A line that is this much farther away in mm than the nearest one has no vote. In between it has a part, so that a line
/// does not win or lose a whole vote because a point moved by a micrometre.
const NEARLY: f64 = 0.1;
/// A direction with this share of the most votes may win. If points move by 1 µm, counting whole votes, as the reference
/// does, changes this share by up to 0.3 in 95% of the bridges of our test prints, so a smaller lead means nothing.
const CLOSE: f64 = 0.7;
/// The sine of the angle up to which lines count as running along each other.
const ALONG: f64 = 0.1;
/// Spans up to this many times the shortest count as equal to it. Where infill crosses at right angles, two directions often
/// have the same span but for rounding, and few pairs in our test prints differ by about as much as this.
const SAME_SPAN: f64 = 1.05;
/// Lines that would run along those below, or meet them late, meet more of them with this much of a turn, in degrees.
const TILT: f64 = 15.0;
/// How much of the span has to be left at most for a turn to be worth it.
const WORTH: f64 = 0.9;

/// Lines with a vote on the direction of bridges.
pub(super) struct Voters {
    tree: SegmentTree,
    /// The direction across each segment in degrees.
    across: Vec<f64>,
    /// All lines this close to the bridge are there.
    reach: f64,
}

impl Voters {
    pub fn new(segments: impl Iterator<Item = Segment> + Clone, reach: f64) -> Self {
        let across = |s: Segment| ((s.b - s.a).angle() + FRAC_PI_2).rem_euclid(PI).to_degrees();
        let tree = SegmentTree::from_segments(segments.clone());
        Self { tree, across: segments.map(across).collect(), reach }
    }

    pub fn is_empty(&self) -> bool {
        self.tree.is_empty()
    }

    /// All that may touch `place`.
    pub fn near(&self, place: Rect) -> Vec<Segment> {
        let mut out = Vec::new();
        let _ = self.tree.visit_in_rect(place, |_, segment| {
            out.push(segment);
            ControlFlow::Continue(())
        });
        out
    }
}

/// Lines that hold bridges.
///
/// A bridge ends at the first ones it meets, and there are many bridges on a rough layer. So each of them is laid with those
/// around it only, and again with more of them if it could reach any that were left out.
#[derive(Clone, Copy)]
pub(super) struct Supports<'a> {
    pub segments: &'a [Segment],
    /// All supports this close to the bridge are there.
    pub reach: f64,
    /// Whether there are no others.
    pub all: bool,
}

impl Supports<'_> {
    /// Whether a support can count as the first one, or it is certain that there is none.
    fn settles(&self, distance: Option<f64>) -> bool {
        self.all || distance.is_some_and(|d| d <= self.reach)
    }
}

/// The direction in which lines over `area` are held best, in radians within `PI/2..3*PI/2`. `None` if that depends on
/// supports farther away.
///
/// That is across the `lines` nearest to the outline of `area`. If those run in several directions and none has a clear
/// majority, it is the one where lines hang free for the shortest way between `supports`, looked at every `step`. It is turned
/// a little if that makes them hang free for a clearly shorter way.
// Orca: PrintObject.cpp::bridge_over_infill, determine_bridging_angle
pub(super) fn bridging_angle(
    area: &MultiPolygon,
    lines: &Voters,
    supports: Supports,
    step: f64,
) -> Option<f64> {
    let mut angles = directions(area, lines)?;
    if angles.len() > 1 {
        let spans = angles.iter().map(|&angle| mean_span(area, supports, angle, step));
        let spans: Vec<f64> = spans.collect::<Option<_>>()?;
        let limit = spans.iter().fold(f64::INFINITY, |a, &b| a.min(b)) * SAME_SPAN;
        let mut spans = spans.into_iter();
        angles.retain(|_| spans.next().is_some_and(|span| span <= limit));
    }
    // Any fixed order will do. This one begins where infill rarely runs, so rounding does not send the first to the end.
    let order = |angle: &f64| (angle + 7_f64.to_radians()).rem_euclid(PI);
    let angle = angles.into_iter().min_by(|a, b| order(a).total_cmp(&order(b)));
    let span = |angle| mean_span(area, supports, angle, step);
    let Some(angle) = angle else { return Some(0.0) };
    Some((tilted(angle, span)? - FRAC_PI_2).rem_euclid(PI) + FRAC_PI_2)
}

/// Turns `angle` a little to one side if lines have a shorter `span` there.
fn tilted(angle: f64, span: impl Fn(f64) -> Option<f64>) -> Option<f64> {
    let sides = [angle + TILT.to_radians(), angle - TILT.to_radians()];
    let spans = [span(sides[0])?, span(sides[1])?];
    // Often both are the same but for rounding.
    let better = usize::from(spans[1] * SAME_SPAN < spans[0]);
    Some(if spans[better] < WORTH * span(angle)? { sides[better] } else { angle })
}

/// The directions across the lines nearest to the outline of `area` that have the most votes, or nearly as many.
///
/// Every bit of the outline counts by its length, so it does not matter where the outline begins. `None` if there may be
/// nearer lines than those given.
fn directions(area: &MultiPolygon, lines: &Voters) -> Option<Vec<f64>> {
    let Voters { tree, across, reach } = lines;
    // The votes for each degree, and the sum of their distances from it.
    let mut votes = [(0.0, 0.0); DEGREES];
    let mut vote = |angle: f64, weight: f64| {
        for (degree, share) in [(angle.floor(), 1.0 - angle.fract()), (angle.floor() + 1.0, angle.fract())] {
            let (count, offsets) = &mut votes[degree as usize % DEGREES];
            *count += weight * share;
            *offsets += weight * share * (angle - degree);
        }
    };
    let (step, nearly) = (mm_to_units_f64(VOTE), mm_to_units_f64(NEARLY));
    for edge in area.rings().flat_map(|r| r.segments()) {
        let length = edge.a.distance(edge.b);
        let count = (length / step).ceil();
        for i in 0..count as u32 {
            let p = edge.a.lerp(edge.b, (f64::from(i) + 0.5) / count);
            let Some(first) = tree.nearest(p) else { return reach.is_infinite().then(Vec::new) };
            if first.distance + nearly > *reach {
                return None;
            }
            let angle = across[first.segment];
            let differs = |other: usize| turn(across[other], angle) > ALIKE as f64 / 2.0;
            let second = tree.nearest_where(p, first.distance + nearly, differs);
            let share = second.map_or(0.0, |s| (1.0 - (s.distance - first.distance) / nearly) / 2.0);
            vote(angle, (1.0 - share) * length / count);
            if let Some(second) = second {
                vote(across[second.segment], share * length / count);
            }
        }
    }

    let nearby = |degree: usize, reach: isize| {
        (1 - reach..reach).map(move |d| {
            let (count, offsets) = votes[(degree as isize + d).rem_euclid(DEGREES as isize) as usize];
            let share = 1.0 - d.abs() as f64 / reach as f64;
            (share * count, share * (count * d as f64 + offsets))
        })
    };
    let around: Vec<f64> = (0..DEGREES).map(|i| nearby(i, ALIKE).map(|(count, _)| count).sum()).collect();
    let most = around.iter().copied().fold(0.0, f64::max);
    let is_peak = |&i: &usize| {
        let [before, own, after] = [i + DEGREES - 1, i, i + 1].map(|i| around[i % DEGREES]);
        own > before && own >= after && own >= CLOSE * most
    };
    // Only votes for much the same direction decide on its exact angle.
    let mean = |degree: usize| {
        let (count, sum) = nearby(degree, ALIKE / 2).fold((0.0, 0.0), |a, b| (a.0 + b.0, a.1 + b.1));
        if count > 0.0 { degree as f64 + sum / count } else { degree as f64 }
    };
    Some((0..DEGREES).filter(is_peak).map(|i| mean(i).to_radians()).collect())
}

/// The angle between two directions within half a turn, in degrees.
fn turn(a: f64, b: f64) -> f64 {
    let turn = (a - b).abs();
    turn.min(DEGREES as f64 - turn)
}

/// How long the free piece is that a bit of line belongs to, on average over all bits, if lines run over `area` along
/// `angle` and rest on `supports`. `None` if that depends on others farther away.
fn mean_span(area: &MultiPolygon, supports: Supports, angle: f64, step: f64) -> Option<f64> {
    // Whether a line crosses one that runs along it is a matter of rounding.
    let crosses = |s: &Segment| ((s.b - s.a).angle() - angle).sin().abs() > ALONG;
    let segments = supports.segments.iter().copied().filter(crosses);
    let (scan, area, crossings) = upright_crossings(area, segments, angle, step);
    let (mut length, mut squares) = (0.0, 0.0);
    for i in 0..scan.count {
        let crossings = crossings.of(i);
        for pair in area.of(i).as_chunks::<2>().0 {
            let (low, high) = (pair[0].0, pair[1].0);
            length += high - low;
            let mut from = low;
            let mut next = crossings.partition_point(|&(y, _)| y <= low);
            while from < high {
                // Pieces go on beyond the area, up to where the bridge will be stretched.
                let start = next.checked_sub(1).map(|i| crossings[i].0);
                let end = crossings.get(next).map(|s| s.0);
                if !supports.settles(start.map(|y| low - y)) || !supports.settles(end.map(|y| y - high)) {
                    return None;
                }
                let (start, end) = (start.unwrap_or(low), end.unwrap_or(high));
                let to = end.min(high);
                squares += (to - from) * (end - start);
                (from, next) = (to, next + 1);
            }
        }
    }
    Some(if length > 0.0 { squares / length } else { 0.0 })
}

/// Turns everything so that `angle` points up, and finds where upright lines, `step` apart, cross the outline of `area`
/// and the `anchors`.
fn upright_crossings(
    area: &MultiPolygon,
    anchors: impl Iterator<Item = Segment>,
    angle: f64,
    step: f64,
) -> (Scan, ByLine, ByLine) {
    let upright = Rotation::new(FRAC_PI_2 - angle);
    let mut area = area.clone();
    area.points_mut().rotate(upright);
    let bounds = area.bounds();
    let step = step.round().max(1.0) as i64;
    let count = (bounds.size().x + step - 1).div_euclid(step).max(1) as usize;
    let scan = Scan { start: i64::from(bounds.min.x) + step / 2, step, count };
    let (mut area_crossings, mut anchor_crossings) = (ByLine::default(), ByLine::default());
    area_crossings.sort_segments(scan, area.rings().flat_map(|r| r.segments()));
    anchor_crossings
        .sort_segments(scan, anchors.map(|s| Segment { a: s.a.rotated(upright), b: s.b.rotated(upright) }));
    (scan, area_crossings, anchor_crossings)
}

/// Extends `area` along `angle` to the next anchor on both sides, and a line's width further, in strips `step` wide.
///
/// With `keep_contact`, an anchor that the area just covers counts too. `None` if the area may reach others farther away.
// Orca: PrintObject.cpp::bridge_over_infill, construct_anchored_polygon
pub(super) fn stretch_to_anchors(
    area: &MultiPolygon,
    supports: Supports,
    flow: &Flow,
    angle: f64,
    step: f64,
    keep_contact: bool,
) -> Option<MultiPolygon> {
    if area.is_empty() {
        return Some(MultiPolygon::new());
    }
    let (scan, area_crossings, anchor_crossings) =
        upright_crossings(area, supports.segments.iter().copied(), angle, step);

    let width = mm_to_units_f64(flow.width());
    let contact = if keep_contact { width + 10.0 } else { 0.0 };
    let mut tracer = Tracer::new(scan.step, 6.0 * mm_to_units_f64(flow.spacing()));
    let mut sections: Vec<[f64; 2]> = Vec::new();
    for i in 0..scan.count {
        let anchors = anchor_crossings.of(i);
        sections.clear();
        for pair in area_crossings.of(i).as_chunks::<2>().0 {
            let (low, high) = (pair[0].0, pair[1].0);
            let below = anchors[..anchors.partition_point(|&(y, _)| y < low + contact)].last();
            let above = anchors.get(anchors.partition_point(|&(y, _)| y <= high - contact));
            if !supports.settles(below.map(|a| low - a.0)) || !supports.settles(above.map(|a| a.0 - high)) {
                return None;
            }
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
        tracer.advance(scan.x(i), &sections);
    }
    let mut out = tracer.finish().snug();
    out.points_mut().rotate(Rotation::new(angle - FRAC_PI_2));
    Some(out)
}

#[cfg(test)]
mod tests {
    use rslicer_geometry::{Point, Polygon, Polyline};

    use super::*;

    fn mm(x: f64, y: f64) -> Point {
        Point::from_mm(rslicer_geometry::glam::DVec2::new(x, y))
    }

    fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> MultiPolygon {
        Polygon::from(Rect::new(mm(x0, y0), mm(x1, y1))).merged()
    }

    fn segments(lines: &[Polyline]) -> Vec<Segment> {
        lines.iter().flat_map(|l| l.segments()).collect()
    }

    fn all(segments: &[Segment]) -> Supports<'_> {
        Supports { segments, reach: 0.0, all: true }
    }

    /// Over lines that also hold the bridge.
    fn best_angle(area: &MultiPolygon, lines: &[Polyline]) -> f64 {
        let lines = segments(lines);
        bridging_angle(area, &voters(&lines), all(&lines), mm_to_units_f64(0.4)).unwrap()
    }

    fn voters(lines: &[Segment]) -> Voters {
        Voters::new(lines.iter().copied(), f64::INFINITY)
    }

    /// Upright lines every 5 mm.
    fn lines() -> Vec<Polyline> {
        (-10..=10).map(|i| vec![mm(f64::from(i) * 5.0, -50.0), mm(f64::from(i) * 5.0, 50.0)].into()).collect()
    }

    #[test]
    fn bridges_run_across_the_lines_below() {
        let area = rect(-7.0, -3.0, 6.0, 9.0);
        let angle = best_angle(&area, &lines());
        assert!((angle - PI).abs() < 1e-9, "{angle}");
        // Lines just left and right of the direction of the x axis are close to each other.
        let slightly: Vec<Polyline> = (-20..=20)
            .map(|i| {
                let (y, tilt) = (f64::from(i) * 2.0, if i % 2 == 0 { 1.0 } else { -1.0 });
                vec![mm(-50.0, y - tilt), mm(50.0, y + tilt)].into()
            })
            .collect();
        let angle = best_angle(&area, &slightly).rem_euclid(PI);
        assert!((angle - FRAC_PI_2).abs() < 0.02, "{angle}");
    }

    /// Lines in two directions, the given numbers of mm apart, turned by 45 degrees.
    fn grid(spacings: [f64; 2]) -> Vec<Polyline> {
        let turned = |x: f64, y: f64| mm((x - y) * 0.5_f64.sqrt(), (x + y) * 0.5_f64.sqrt());
        let lines = |d: f64| (-20..=20).map(move |i| f64::from(i) * d);
        lines(spacings[0])
            .map(|x| vec![turned(x, -60.0), turned(x, 60.0)].into())
            .chain(lines(spacings[1]).map(|y| vec![turned(-60.0, y), turned(60.0, y)].into()))
            .collect()
    }

    fn degrees(area: &MultiPolygon, lines: &[Polyline]) -> f64 {
        best_angle(area, lines).rem_euclid(PI).to_degrees()
    }

    #[test]
    fn close_votes_go_to_the_shorter_span() {
        let area = rect(-14.0, -11.0, 17.0, 13.0);
        assert!(directions(&area, &voters(&segments(&grid([5.0, 4.0])))).unwrap().len() == 2);
        // Lines that run up to the right cross those that are apart in that direction.
        assert!((degrees(&area, &grid([5.0, 4.0])) - 135.0).abs() < 0.1);
        assert!((degrees(&area, &grid([4.0, 5.0])) - 45.0).abs() < 0.1);
        // A clear majority wins without a look at the spans.
        assert!(directions(&area, &voters(&segments(&grid([5.0, 1.0])))).unwrap().len() == 1);
    }

    /// Lines below that end at the edge vote for bridges along those next to them.
    #[test]
    fn bridges_do_not_run_along_the_lines_below() {
        let span = |angle: f64| Some(1.0 / (0.1 + (angle - 0.05).sin().abs()));
        let tilted = |angle, span: &dyn Fn(f64) -> Option<f64>| tilted(angle, span).unwrap();
        assert_eq!(tilted(0.0, &span), -TILT.to_radians());
        assert_eq!(tilted(0.1, &span), 0.1 + TILT.to_radians());
        // The first of two equal ones, and none if there is little to gain.
        assert_eq!(tilted(0.05, &span), 0.05 + TILT.to_radians());
        assert_eq!(tilted(1.5, &span), 1.5);
        let area = rect(-7.0, -13.0, 6.0, 19.0);
        let lines = segments(&lines());
        let span = |angle: f64| mean_span(&area, all(&lines), angle, mm_to_units_f64(0.4));
        let along = span(FRAC_PI_2).unwrap();
        let turned = span(tilted(FRAC_PI_2, &span)).unwrap();
        assert!(turned < 0.7 * along, "{turned} instead of {along}");
    }

    /// The reference counts from the first corner and skips the last edge, and a line takes a vote as a whole.
    #[test]
    fn rounding_does_not_turn_bridges() {
        let mut random = crate::random::Random::new(1);
        for (area, spacings) in [
            (rect(-10.0, -10.0, 10.0, 10.0), [5.0, 5.0]),
            (rect(-14.0, -11.0, 17.0, 13.0), [5.0, 5.0]),
            (rect(-14.0, -11.0, 17.0, 13.0), [4.6, 5.0]),
            (rect(0.0, 0.0, 9.0, 31.0), [3.0, 3.0]),
        ] {
            let lines = grid(spacings);
            let expected = degrees(&area, &lines);
            let corners: Vec<Point> = area.rings().next().unwrap().to_vec();
            for first in 0..corners.len() {
                let mut corners = corners.clone();
                corners.rotate_left(first);
                // A corner in the middle of an edge changes nothing either.
                let middle = corners[0].lerp(corners[1], 0.3);
                corners.insert(1, middle);
                assert!((degrees(&Polygon::new(corners).merged(), &lines) - expected).abs() < 0.1);
            }
            for _ in 0..50 {
                let mut nudge = |p: &mut Point| {
                    let mut shift = || mm_to_units_f64(0.005 * (2.0 * f64::from(random.unit()) - 1.0)) as i32;
                    (p.x, p.y) = (p.x + shift(), p.y + shift());
                };
                let (mut area, mut lines) = (area.clone(), lines.clone());
                area.points_mut().iter_mut().for_each(&mut nudge);
                lines.iter_mut().flat_map(|l| l.as_mut()).for_each(&mut nudge);
                let angle = degrees(&area, &lines);
                assert!((angle - expected).abs() < 0.5, "{angle} instead of {expected}");
            }
        }
    }

    #[test]
    fn bridges_reach_the_next_line() {
        let flow = Flow::bridging(0.4, 0.4).unwrap();
        let area = rect(-7.0, -3.0, 6.0, 9.0);
        let out =
            stretch_to_anchors(&area, all(&segments(&lines())), &flow, 0.0, mm_to_units_f64(0.4), false)
                .unwrap();
        let bounds = out.bounds();
        assert!((bounds.min.to_mm().x + 10.4).abs() < 0.001, "{bounds:?}");
        assert!((bounds.max.to_mm().x - 10.4).abs() < 0.001, "{bounds:?}");
        assert!((bounds.size().to_mm().y - 12.2).abs() < 0.21, "{bounds:?}");
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn supports_out_of_reach_are_asked_for() {
        let flow = Flow::bridging(0.4, 0.4).unwrap();
        let (area, step) = (rect(-7.0, -3.0, 6.0, 9.0), mm_to_units_f64(0.4));
        let lines = segments(&lines());
        let voters = voters(&lines);
        // The next lines are 3 and 4 mm away.
        let with = |reach: f64| Supports { segments: &lines, reach: mm_to_units_f64(reach), all: false };
        let stretched = |supports| stretch_to_anchors(&area, supports, &flow, 0.0, step, false);
        assert_eq!(stretched(with(3.9)), None);
        assert_eq!(stretched(with(4.1)), stretched(all(&lines)));
        assert_eq!(bridging_angle(&area, &voters, with(3.9), step), None);
        // Lines that are turned a little meet them farther away.
        assert_eq!(
            bridging_angle(&area, &voters, with(5.3), step),
            bridging_angle(&area, &voters, all(&lines), step)
        );
    }
}
