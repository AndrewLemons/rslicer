//! Patterns of rings along the outline: concentric ones, and spirals made from them.
// Orca: FillConcentric.cpp, FillConcentricInternal.cpp, FillSpiralInset.cpp

use rslicer_config::enums::SurfaceFillOrder;
use rslicer_geometry::{
    AreaOps, ExPolygonRef, MITER, MultiPolygon, Path, Point, Polygon, Rect, Ring, ThickPolyline, glam::DVec2,
    loops_outside_in, mm_to_units_f64, order_points,
};
use rslicer_walls::arachne::{Bead, Params};

use super::{Request, Scratch, make_strands};
use crate::lines::Lines;
use crate::patterns::straight::even_spacing;

/// Rings of varying width that fill the area evenly if it is solid, or at a constant distance if not.
pub(super) fn concentric(
    request: &Request<'_>,
    scratch: &mut Scratch,
    lines: &mut Lines,
    thick: &mut Vec<ThickPolyline>,
) {
    if !is_even(request) {
        for piece in request.area.offset(-0.5 * request.spacing).iter() {
            sparse(request, piece, lines);
        }
        return;
    }
    for piece in request.area.offset(-0.5 * request.spacing).iter() {
        let mut beads = beads(request, &piece.offset(0.5 * request.spacing), request.nozzle, scratch);
        match request.order {
            SurfaceFillOrder::Default => {}
            SurfaceFillOrder::Inward => beads.sort_by_key(|b| b.inset),
            SurfaceFillOrder::Outward => beads.sort_by_key(|b| std::cmp::Reverse(b.inset)),
        }
        open(request, beads, true, thick);
    }
}

/// Fills narrow areas with lines along them.
pub(super) fn narrow(request: &Request<'_>, scratch: &mut Scratch, thick: &mut Vec<ThickPolyline>) {
    let beads = beads(request, &request.area, mm_to_units_f64(0.4), scratch);
    open(request, beads, false, thick);
}

fn is_even(request: &Request<'_>) -> bool {
    request.is_full() && request.vary_width
}

/// Lines of varying width that fill all of an area. They change in number over a length of `transition`.
fn beads(
    request: &Request<'_>,
    area: &(impl AreaOps + ?Sized),
    transition: f64,
    scratch: &mut Scratch,
) -> Vec<Bead> {
    let size = Rect::from_points(area.outlines().flat_map(|r| r.iter().copied())).size();
    let count = size.x.max(size.y) as f64 / request.spacing;
    let params = Params {
        outer_spacing: request.spacing,
        inner_spacing: request.spacing,
        outer_inset: 0.0,
        layer_height: request.layer_height,
        min_bead_width: 0.85 * request.nozzle,
        min_feature_size: 0.25 * request.nozzle,
        min_length_factor: 0.5,
        transition_length: transition,
        transition_angle: 10_f64.to_radians(),
        transition_deviation: 0.25 * request.nozzle,
        distribution_count: 1,
        resolution: mm_to_units_f64(0.5),
        max_deviation: mm_to_units_f64(0.025),
    };
    scratch.arachne.fill(area, count as u32 + 1, false, &params).0
}

fn to_thick(bead: Bead) -> ThickPolyline {
    let widths = bead.widths.iter().map(|&w| f64::from(w)).collect();
    ThickPolyline { points: bead.points, widths, ..ThickPolyline::default() }
}

/// Opens loops near where the line before ended, and leaves a gap there.
fn open(request: &Request<'_>, beads: Vec<Bead>, follow: bool, out: &mut Vec<ThickPolyline>) {
    let first = out.len();
    let mut last = Point::ZERO;
    for bead in beads.into_iter().filter(|b| b.points.len() > 1) {
        let closed = bead.closed;
        let mut line = to_thick(bead);
        if closed {
            line.start_at(nearest(&line.points, last));
        }
        if follow {
            last = line.points[line.points.len() - 1];
        }
        line.clip_end(request.gap);
        if line.points.len() > 1 {
            out.push(line);
        }
    }
    if !follow || request.order == SurfaceFillOrder::Default {
        let mut unordered: Vec<_> = out.drain(first..).map(Some).collect();
        let starts: Vec<Point> = unordered.iter().flatten().map(|l| l.points[0]).collect();
        out.extend(order_points(&starts, None).into_iter().filter_map(|i| unordered[i].take()));
    }
}

fn nearest(points: &[Point], to: Point) -> usize {
    (0..points.len()).min_by(|&a, &b| points[a].distance(to).total_cmp(&points[b].distance(to))).unwrap_or(0)
}

/// The outline of `area` and all copies of it further inside, `distance` apart.
fn insets(area: &MultiPolygon, distance: f64, spacing: f64) -> Vec<Polygon> {
    let mut loops: Vec<Polygon> = area.rings().map(|r| r.to_polygon()).collect();
    let mut last = area.clone();
    while !last.is_empty() {
        last = last.offset_twice(-(distance + 0.5 * spacing), 0.5 * spacing, MITER);
        loops.extend(last.rings().map(|r| r.to_polygon()));
    }
    loops
}

fn sparse(request: &Request<'_>, area: ExPolygonRef<'_>, out: &mut Lines) {
    let mut distance = request.distance();
    if request.is_full() && !request.keep_spacing {
        distance = even_spacing(area.bounds().size().x, distance as i64) as f64;
    }
    let area = area.offset(-0.5 * f64::from(request.multiline - 1) * request.spacing);
    let mut loops = insets(&area, distance, f64::from(request.multiline) * request.spacing);
    if request.smoothing.is_on() {
        // Around holes and in notches, a rounded corner would run over the wall.
        let inside = |a: DVec2, b: DVec2| {
            [0.25, 0.5, 0.75].iter().all(|&t| area.contains(Point::from_f64(a.lerp(b, t))))
        };
        let smoothing = crate::smooth::Smoothing { max_reach: 0.5 * distance, ..request.smoothing };
        for ring in &mut loops {
            *ring = smoothing.round_ring(ring, inside);
        }
    }
    let mut loops = loops_outside_in(&loops);
    if request.order == SurfaceFillOrder::Outward {
        loops.reverse();
    }
    let mut lines = Lines::default();
    let mut last = Point::ZERO;
    for ring in &loops {
        let start = nearest(ring, last);
        last = ring[start];
        lines.push(&ring.open_at(start));
    }
    make_strands(&mut lines, request.multiline, request.spacing);
    for line in lines.iter() {
        let mut line = line.to_polyline();
        line.clip_end(request.gap);
        out.push(&line);
    }
}

/// A closed line and how wide it is. The first point is repeated at the end.
struct Loop {
    line: ThickPolyline,
    outline: Polygon,
}

pub(super) fn spiral(request: &Request<'_>, scratch: &mut Scratch, out: &mut Vec<ThickPolyline>) {
    let even = is_even(request);
    for piece in request.area.offset(-0.5 * request.spacing).iter() {
        let mut open: Vec<ThickPolyline> = Vec::new();
        let loops: Vec<Loop> = if even {
            let beads = beads(request, &piece.offset(0.5 * request.spacing), request.nozzle, scratch);
            let mut closed: Vec<Option<Loop>> = Vec::new();
            for bead in beads {
                if bead.closed {
                    let outline = bead.ring().to_polygon();
                    closed.push(Some(Loop { line: to_thick(bead), outline }));
                } else {
                    open.push(to_thick(bead));
                }
            }
            let outlines: Vec<&Polygon> = closed.iter().flatten().map(|l| &l.outline).collect();
            nested(&outlines).into_iter().filter_map(|i| closed[i].take()).collect()
        } else {
            let area = piece.merged();
            let loops = loops_outside_in(&insets(&area, request.distance(), request.spacing));
            let thick = |outline: Polygon| Loop {
                line: ThickPolyline::uniform(outline.open_at(0).points, request.spacing),
                outline,
            };
            loops.into_iter().map(thick).collect()
        };
        let mut spirals = join(&loops, piece, request.distance(), !even);
        let outward = request.order != SurfaceFillOrder::Inward;
        if outward {
            spirals.iter_mut().for_each(ThickPolyline::reverse);
            spirals.reverse();
        }
        with_open_lines(spirals, open, outward, out);
    }
}

/// Orders rings so that each comes before those inside it, and each of these before the next one beside it.
fn nested(rings: &[&Polygon]) -> Vec<usize> {
    let bounds: Vec<Rect> = rings.iter().map(|r| r.bounds()).collect();
    let bounds = &bounds;
    let within = &|i: usize| {
        let first = rings[i][0];
        (0..rings.len()).filter(move |&j| i != j && bounds[j].contains(first) && rings[j].contains(first))
    };
    let depth: Vec<usize> = (0..rings.len()).map(|i| within(i).count()).collect();
    let mut children = vec![Vec::new(); rings.len()];
    let mut stack = Vec::new();
    for i in (0..rings.len()).rev() {
        // Of those at the same depth, the first.
        match within(i).max_by_key(|&j| (depth[j], std::cmp::Reverse(j))) {
            Some(parent) => children[parent].push(i),
            None => stack.push(i),
        }
    }
    let mut out = Vec::with_capacity(rings.len());
    while let Some(i) = stack.pop() {
        out.push(i);
        stack.append(&mut children[i]);
    }
    out
}

/// Runs from each loop on to the one inside it, as long as there is one.
///
/// `has_hole` says that the innermost loops can leave a hole in the middle, which gets plugged.
// Orca: FillSpiralInset.cpp::generate_spiral_insets
fn join(loops: &[Loop], area: ExPolygonRef<'_>, distance: f64, has_hole: bool) -> Vec<ThickPolyline> {
    // The step to the next loop is extruded, so it must not leave the area, nor cross much of it.
    let is_near = |a: Point, b: Point| {
        let gap = a.distance(b);
        gap <= 1.5 * distance || gap <= 4.0 * distance && area.contains_path(Path::new(&[a, b]))
    };
    let mut out = Vec::new();
    let mut spiral = ThickPolyline::default();
    let mut innermost: Option<&Ring> = None;
    let mut finish = |spiral: &mut ThickPolyline, innermost: Option<&Ring>| {
        let Some((&last, ring)) = spiral.points.last().zip(innermost) else { return };
        if has_hole
            && let Some(middle) = ring.centroid()
            && middle != last
            && last.distance(middle) <= 2.0 * distance
            && ring.contains(middle)
            && is_near(last, middle)
            && !ring.offset(-0.5 * distance).is_empty()
        {
            spiral.push(middle, spiral.widths[spiral.widths.len() - 1]);
        }
        out.push(std::mem::take(spiral));
    };
    for (i, ring) in loops.iter().enumerate() {
        let outline = &ring.outline;
        if outline.len() < 2 {
            continue;
        }
        let mut start = spiral.points.last().map(|&last| nearest(outline, last));
        if let (Some(&last), Some(at)) = (spiral.points.last(), start)
            && !(innermost.is_some_and(|r| r.contains(outline[at])) && is_near(last, outline[at]))
        {
            finish(&mut spiral, innermost);
            innermost = None;
            start = None;
        }
        let mut line = ring.line.clone();
        line.start_at(start.unwrap_or_else(|| best_start(outline)));
        let share = if i + 1 == loops.len() { 0.5 } else { 1.0 };
        line.clip_end(room_for_step(&line.points, share * distance));
        if line.points.len() < 2 {
            continue;
        }
        let skip = usize::from(spiral.points.last() == line.points.first());
        spiral.points.extend(&line.points[skip..]);
        spiral.widths.extend(&line.widths[skip..]);
        innermost = Some(outline);
    }
    finish(&mut spiral, innermost);
    out
}

/// The corner to start a spiral at: a right angle or else the widest one, where the step inwards is short.
// Orca: FillSpiralInset.cpp::find_spiral_start_corner
fn best_start(ring: &Ring) -> usize {
    let inwards = if ring.is_ccw() { 1.0 } else { -1.0 };
    let (mut right, mut widest) = ((0.08716, None), (1.0, None));
    for i in 0..ring.len() {
        let edge = |a: usize, b: usize| (ring[b].as_f64() - ring[a].as_f64()).normalize_or_zero();
        let (before, after) = (edge(ring.previous(i), i), edge(i, ring.next(i)));
        if inwards * before.perp_dot(after) <= 0.0 {
            continue;
        }
        let cos = -before.dot(after);
        if cos.abs() < right.0 {
            right = (cos.abs(), Some(i));
        }
        // Nearly straight is no corner.
        if cos > -0.99985 && cos < widest.0 {
            widest = (cos, Some(i));
        }
    }
    right.1.or(widest.1).unwrap_or(0)
}

/// How much of the end of a loop to leave out, so that its end is `gap` away from its start.
// Orca: FillSpiralInset.cpp::loop_clip_length
fn room_for_step(closed: &[Point], gap: f64) -> f64 {
    let [first, second, .., before, last] = closed else { return gap };
    let angle = (*last - *before).angle_to(*second - *first).abs();
    if (45.0..120.0).contains(&angle.to_degrees()) { gap / angle.sin() } else { gap }
}

/// Adds lines that are no loops. Each is printed at the inner end of the nearest spiral.
fn with_open_lines(
    spirals: Vec<ThickPolyline>,
    open: Vec<ThickPolyline>,
    outward: bool,
    out: &mut Vec<ThickPolyline>,
) {
    if spirals.is_empty() {
        out.extend(open);
        return;
    }
    let ends = |line: &ThickPolyline| [line.points[0], line.points[line.points.len() - 1]];
    let middle = |spiral: &ThickPolyline| ends(spiral)[usize::from(!outward)];
    let mut beside: Vec<Vec<ThickPolyline>> = vec![Vec::new(); spirals.len()];
    for line in open {
        let distance = |i: usize| {
            let [a, b] = ends(&line).map(|p| p.distance(middle(&spirals[i])));
            a.min(b)
        };
        let nearest = (0..spirals.len()).min_by(|&a, &b| distance(a).total_cmp(&distance(b))).unwrap_or(0);
        beside[nearest].push(line);
    }
    for (spiral, mut lines) in spirals.into_iter().zip(beside) {
        let mut at = middle(&spiral);
        let mut chain = Vec::with_capacity(lines.len());
        while let Some((_, i, turned)) = (0..lines.len())
            .flat_map(|i| {
                [false, true].map(|turned| (ends(&lines[i])[usize::from(turned)].distance(at), i, turned))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
        {
            let mut line = lines.remove(i);
            if turned {
                line.reverse();
            }
            at = ends(&line)[1];
            chain.push(line);
        }
        if outward {
            chain.iter_mut().for_each(ThickPolyline::reverse);
            out.extend(chain.into_iter().rev());
            out.push(spiral);
        } else {
            out.push(spiral);
            out.extend(chain);
        }
    }
}
