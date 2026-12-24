//! Colours the inside of layers from the paint on their outlines: every point gets the colour of the outline nearest to it.

use std::ops::ControlFlow;

use rayon::prelude::*;
use rslicer_geometry::glam::DVec2;
use rslicer_geometry::{
    AreaOps, ExPolygonRef, MultiPolygon, Point, Polygon, Rect, Segment, SegmentTree, UNITS_PER_MM,
    discretize_parabola,
};
use rslicer_mesh::slice_segments;
use rslicer_print::{ObjectContext, SliceError};
use rslicer_voronoi::{Builder, Diagram, EdgeId, Source};

use super::super::Phases;
use super::Brush;
use crate::plate::PrintObject;

/// The index into the brush's states, or `None` for what is not painted.
type Color = Option<usize>;

/// Paint is taken for that of an outline within this distance, in units: slices are simplified.
const REACH: f64 = 500.0;
/// Gaps in the paint up to this length are closed, in units.
const JOIN: f64 = 0.1 * UNITS_PER_MM;
/// Runs up to this length take the colour next to them.
const SHORT: f64 = 0.2 * UNITS_PER_MM;
/// So do runs up to this length between two of the same colour.
const ENCLOSED: f64 = 0.5 * UNITS_PER_MM;

/// Paint on an edge of an outline, as distances from the start of the edge.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Span {
    from: f64,
    to: f64,
    color: usize,
}

/// A straight piece of an outline with one colour.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Run {
    segment: Segment,
    length: f64,
    color: Color,
}

/// The area of each of the brush's states on each layer.
pub fn divide(
    phases: &Phases,
    context: &ObjectContext,
    object: &PrintObject,
    brush: &Brush,
    outlines: &[MultiPolygon],
) -> Result<Vec<Vec<MultiPolygon>>, SliceError> {
    let zs: Vec<f32> = context.plan.layers()[..outlines.len()].iter().map(|l| l.slice_z as f32).collect();
    let trees = phases.layers(72..73, outlines.iter().collect(), |_, o| Ok(SegmentTree::from(o)))?;
    let mut spans: Vec<Vec<(usize, Span)>> = vec![Vec::new(); outlines.len()];
    for (part, paint) in &brush.parts {
        let transform = object.part_transform(*part);
        for patch in paint.patches(&object.object.parts[*part].mesh) {
            let Some(color) = brush.index(patch.state) else { continue };
            let found = phases.mesh(73..76, |monitor| {
                slice_segments(&patch.mesh, &zs, &transform, monitor, |layer, segments| {
                    let mut out = Vec::new();
                    for s in segments {
                        project(&trees[layer], Segment::new(s.a, s.b), color, &mut out);
                    }
                    out
                })
            })?;
            for (all, found) in spans.iter_mut().zip(found) {
                all.extend(found);
            }
        }
    }
    phases.layers(76..80, spans, |layer, mut spans| {
        spans.sort_by(|(e, a), (f, b)| {
            let by_place = e.cmp(f).then(a.from.total_cmp(&b.from)).then(a.to.total_cmp(&b.to));
            by_place.then(a.color.cmp(&b.color))
        });
        let mut areas = vec![MultiPolygon::new(); brush.states.len()];
        if spans.is_empty() {
            return Ok(areas);
        }
        let outline = &outlines[layer.index()];
        let mut islands = Vec::with_capacity(outline.len());
        let mut first_edge = 0;
        for island in outline.iter() {
            islands.push((island, first_edge));
            first_edge += island.points().len();
        }
        let divided: Vec<Vec<(usize, MultiPolygon)>> =
            islands.into_par_iter().map(|(island, first)| divide_island(island, first, &spans)).collect();
        for (color, area) in divided.into_iter().flatten() {
            areas[color].extend(area.iter());
        }
        Ok(areas)
    })
}

/// Finds the edges of the outline that a line painted on the surface belongs to.
// Orca: MultiMaterialSegmentation.cpp::PaintedLineVisitor
fn project(tree: &SegmentTree, line: Segment, color: usize, out: &mut Vec<(usize, Span)>) {
    /// Squared cosine of the angle up to which lines count as parallel, 30 degrees.
    const PARALLEL: f64 = 0.75;
    let direction = line.vector().as_f64();
    let reach_sq = REACH * REACH;
    let _: ControlFlow<()> = tree.visit_in_rect(line.bounds().inflated(REACH), |edge, segment| {
        let along = segment.vector().as_f64();
        let length_sq = along.length_squared();
        let is_parallel = direction.dot(along).powi(2) > PARALLEL * direction.length_squared() * length_sq;
        let is_near = || {
            segment.distance_sq(line.a) < reach_sq
                || segment.distance_sq(line.b) < reach_sq
                || line.distance_sq(segment.a) < reach_sq
                || line.distance_sq(segment.b) < reach_sq
        };
        if is_parallel && is_near() {
            let length = length_sq.sqrt();
            let at = |p: Point| ((p - segment.a).as_f64().dot(along) / length).clamp(0.0, length);
            let (a, b) = (at(line.a), at(line.b));
            out.push((edge, Span { from: a.min(b), to: a.max(b), color }));
        }
        ControlFlow::Continue(())
    });
}

/// Joins sorted paint on an edge of the given length, so that nothing overlaps.
// Orca: MultiMaterialSegmentation.cpp::filter_painted_lines
fn join(spans: &[Span], length: f64) -> Vec<Span> {
    let mut out: Vec<Span> = Vec::with_capacity(spans.len());
    for &span in spans {
        let Some(last) = out.last_mut() else {
            out.push(span);
            continue;
        };
        if last.to >= length {
            break;
        }
        let gap = span.from - last.to;
        if gap < 0.0 && span.to <= last.to {
            continue;
        }
        if span.color == last.color && gap <= JOIN {
            last.to = span.to;
        } else {
            let from = span.from.max(last.to);
            out.push(Span { from, ..span });
        }
    }
    if let Some(first) = out.first_mut().filter(|s| s.from <= JOIN) {
        first.from = 0.0;
    }
    if let Some(last) = out.last_mut().filter(|s| length - s.to <= JOIN) {
        last.to = length;
    }
    out
}

/// Colours all of an edge: where each piece ends, and its colour.
// Orca: MultiMaterialSegmentation.cpp::colorize_line
fn colorize(spans: &[Span], length: f64) -> Vec<(f64, Color)> {
    let mut pieces: Vec<(f64, Color)> = Vec::new();
    let mut end = 0.0;
    for span in join(spans, length) {
        if span.from - end > JOIN {
            pieces.push((span.from, None));
        } else if let Some(last) = pieces.last_mut() {
            last.0 = span.from;
        }
        pieces.push((span.to, Some(span.color)));
        end = span.to;
    }
    if length - end > JOIN || pieces.is_empty() {
        pieces.push((length, None));
    }
    let start = |pieces: &[(f64, Color)], i: usize| if i == 0 { 0.0 } else { pieces[i - 1].0 };
    for i in 1..pieces.len().saturating_sub(1) {
        let is_short = pieces[i].0 - start(&pieces, i) <= SHORT;
        if pieces[i - 1].1 == pieces[i + 1].1 && is_short {
            pieces[i].1 = pieces[i - 1].1;
        }
    }
    // The end of a piece is the start of the next, so dropping one gives its room to the next.
    merge_equal(&mut pieces);
    if pieces.len() > 1 && pieces[0].0 <= SHORT {
        pieces.remove(0);
    }
    if let [.., before, last] = &mut pieces[..]
        && last.0 - before.0 <= SHORT
    {
        before.0 = last.0;
        pieces.pop();
    }
    if let Some(last) = pieces.last_mut() {
        last.0 = length;
    }
    pieces
}

fn merge_equal(pieces: &mut Vec<(f64, Color)>) {
    let mut kept: Vec<(f64, Color)> = Vec::with_capacity(pieces.len());
    for &piece in pieces.iter() {
        match kept.last_mut() {
            Some(last) if last.1 == piece.1 => last.0 = piece.0,
            _ => kept.push(piece),
        }
    }
    *pieces = kept;
}

/// The runs around a ring whose first edge has the given number.
fn colorize_ring(ring: &rslicer_geometry::Ring, first_edge: usize, spans: &[(usize, Span)]) -> Vec<Run> {
    let mut runs = Vec::with_capacity(ring.len());
    let mut rest = &spans[spans.partition_point(|(edge, _)| *edge < first_edge)..];
    let mut on_edge = Vec::new();
    for (i, segment) in ring.segments().enumerate() {
        let count = rest.partition_point(|(edge, _)| *edge <= first_edge + i);
        on_edge.clear();
        on_edge.extend(rest[..count].iter().map(|(_, span)| *span));
        rest = &rest[count..];
        let length = segment.length();
        let mut from = segment.a;
        for (end, color) in colorize(&on_edge, length) {
            let to = if end >= length { segment.b } else { segment.a.lerp(segment.b, end / length) };
            if to != from {
                runs.push(Run { segment: Segment::new(from, to), length: from.distance(to), color });
                from = to;
            }
        }
    }
    absorb_short(&mut runs);
    runs
}

/// Stretches of one colour around a ring, as the first run and the number of runs.
fn stretches(runs: &[Run]) -> Vec<(usize, usize)> {
    let n = runs.len();
    let Some(start) = (1..=n).find(|i| runs[i % n].color != runs[i - 1].color) else {
        return vec![(0, n)];
    };
    let mut out: Vec<(usize, usize)> = Vec::new();
    for i in (0..n).map(|i| (start + i) % n) {
        match out.last_mut() {
            Some((first, count)) if runs[*first].color == runs[i].color => *count += 1,
            _ => out.push((i, 1)),
        }
    }
    out
}

/// Takes colours away from runs that are too short to print.
// Orca: MultiMaterialSegmentation.cpp::filter_colorized_polygon. It has another pass, which changes nothing.
fn absorb_short(runs: &mut [Run]) {
    let n = runs.len();
    // One or two runs between others of the same colour take that colour.
    for between in [1, 2] {
        for last in between + 1..n {
            let color = runs[last].color;
            let inner = last - between..last;
            let length: f64 = runs[inner.clone()].iter().map(|r| r.length).sum();
            if color.is_some() && runs[inner.start - 1].color == color && length <= ENCLOSED {
                runs[inner].iter_mut().for_each(|r| r.color = color);
            }
        }
    }
    let pass = |runs: &mut [Run], takes: &dyn Fn(Color, f64) -> bool| {
        let stretches = stretches(runs);
        let length = |runs: &[Run], (first, count): (usize, usize)| -> f64 {
            (first..first + count).map(|i| runs[i % n].length).sum()
        };
        for (i, this) in stretches.iter().enumerate() {
            let next = stretches[(i + 1) % stretches.len()];
            let color = runs[this.0].color;
            if color != runs[next.0].color && length(runs, next) <= SHORT && takes(color, length(runs, *this))
            {
                (next.0..next.0 + next.1).for_each(|i| runs[i % n].color = color);
            }
        }
    };
    pass(runs, &|_, length| length >= JOIN);
    pass(runs, &|color, _| color.is_some());
}

fn divide_island(
    island: ExPolygonRef,
    mut first_edge: usize,
    spans: &[(usize, Span)],
) -> Vec<(usize, MultiPolygon)> {
    let mut runs = Vec::new();
    for ring in island.rings() {
        runs.extend(colorize_ring(ring, first_edge, spans));
        first_edge += ring.len();
    }
    let Some(first) = runs.first().map(|r| r.color) else { return Vec::new() };
    if runs.iter().all(|r| r.color == first) {
        return first.map(|color| (color, [island].into_iter().collect())).into_iter().collect();
    }
    match nearest_areas(&runs, island.bounds()) {
        Ok(areas) => areas.into_iter().map(|(color, area)| (color, area.intersection(&island))).collect(),
        Err(error) => {
            // Outlines are free of crossings, but rounding the ends of runs can make one in a very narrow place.
            tracing::warn!(%error, "an island takes the colour of most of its outline");
            let mut totals: Vec<(Color, f64)> = Vec::new();
            for run in &runs {
                match totals.iter_mut().find(|(color, _)| *color == run.color) {
                    Some((_, total)) => *total += run.length,
                    None => totals.push((run.color, run.length)),
                }
            }
            let most = totals.into_iter().max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)));
            most.and_then(|(color, _)| Some((color?, [island].into_iter().collect()))).into_iter().collect()
        }
    }
}

/// For each colour, the area that is nearer to its runs than to others. Reaches beyond `bounds`.
// Orca: MultiMaterialSegmentation.cpp::build_graph, extract_colored_segments
fn nearest_areas(runs: &[Run], bounds: Rect) -> Result<Vec<(usize, MultiPolygon)>, rslicer_voronoi::Error> {
    // Lines around everything keep the cells within from being infinite.
    let size = bounds.size();
    let frame: Polygon = bounds.inflated((size.x + size.y) as f64 + 1000.0).into();
    let segments: Vec<Segment> = runs.iter().map(|r| r.segment).chain(frame.segments()).collect();
    let diagram = Builder::new().build([], segments.iter().map(|s| [s.a, s.b]))?;
    let color_of = |edge: EdgeId| -> Color {
        let (Source::Segment(i) | Source::SegmentStart(i) | Source::SegmentEnd(i)) =
            diagram.edge_source(edge)
        else {
            return None;
        };
        runs.get(i).and_then(|r| r.color)
    };
    let colors: Vec<Color> = diagram.edges().map(color_of).collect();
    let borders = |edge: EdgeId, color| colors[edge.index()] == color && colors[edge.twin().index()] != color;

    let mut areas: Vec<(usize, Vec<Polygon>)> = Vec::new();
    let mut done = vec![false; diagram.edge_count()];
    for start in diagram.edges() {
        let color = colors[start.index()];
        let Some(k) = color.filter(|_| !done[start.index()] && borders(start, color)) else { continue };
        // Walks along the border with other colours, stepping over edges within this one.
        let mut ring = Vec::new();
        let mut edge = start;
        loop {
            done[edge.index()] = true;
            trace(&diagram, &segments, edge, &mut ring);
            edge = diagram.next(edge);
            while !borders(edge, color) {
                edge = diagram.next(edge.twin());
            }
            if edge == start {
                break;
            }
        }
        let ring = Polygon::new(ring);
        match areas.iter_mut().find(|(other, _)| *other == k) {
            Some((_, rings)) => rings.push(ring),
            None => areas.push((k, vec![ring])),
        }
    }
    areas.sort_by_key(|(color, _)| *color);
    Ok(areas.into_iter().map(|(color, rings)| (color, rings.merged())).collect())
}

/// Adds the points of an edge but for the last one. Both halves of an edge give the same points.
fn trace(diagram: &Diagram, segments: &[Segment], edge: EdgeId, out: &mut Vec<Point>) {
    /// Distance between points on curves, in units.
    const STEP: f64 = 0.1 * UNITS_PER_MM;
    let Some([from, to]) = diagram.ends(edge) else { return };
    let half = if edge.index() < edge.twin().index() { edge } else { edge.twin() };
    let points: Vec<DVec2> = if diagram.is_curved(edge) {
        let twin = half.twin();
        let (point, line) = match (diagram.edge_source(half), diagram.edge_source(twin)) {
            (Source::Segment(line), point) | (point, Source::Segment(line)) => (point, segments[line]),
            _ => return out.push(Point::from_f64(from)),
        };
        let focus = match point {
            Source::SegmentStart(i) => segments[i].a,
            Source::SegmentEnd(i) => segments[i].b,
            _ => return out.push(Point::from_f64(from)),
        };
        let [start, end] = if edge == half { [from, to] } else { [to, from] };
        let mut points = discretize_parabola(focus, line, start, end, STEP, None);
        if edge != half {
            points.reverse();
        }
        points
    } else {
        vec![from, to]
    };
    out.extend(points[..points.len() - 1].iter().map(|p| Point::from_f64(*p)));
}

#[cfg(test)]
mod tests {
    use rslicer_geometry::ExPolygon;

    use super::*;

    fn mm(v: f64) -> f64 {
        v * UNITS_PER_MM
    }

    fn span(from: f64, to: f64, color: usize) -> Span {
        Span { from: mm(from), to: mm(to), color }
    }

    fn square(size: i32) -> Polygon {
        Rect::new((0, 0).into(), (size, size).into()).into()
    }

    #[test]
    fn joins_paint_on_an_edge() {
        let pieces = |spans: &[Span]| -> Vec<(f64, Color)> {
            colorize(spans, mm(10.0)).iter().map(|(end, c)| ((end / 1e3).round() / 100.0, *c)).collect()
        };
        assert_eq!(pieces(&[]), [(10.0, None)]);
        assert_eq!(pieces(&[span(0.05, 3.0, 1), span(3.05, 6.0, 1)]), [(6.0, Some(1)), (10.0, None)]);
        assert_eq!(pieces(&[span(0.0, 5.0, 0), span(4.0, 9.95, 1)]), [(5.0, Some(0)), (10.0, Some(1))]);
        // Too short to print between others of one colour, and at the ends.
        assert_eq!(pieces(&[span(0.0, 4.9, 0), span(5.05, 10.0, 0)]), [(10.0, Some(0))]);
        assert_eq!(pieces(&[span(0.15, 9.85, 0)]), [(10.0, Some(0))]);
    }

    #[test]
    fn short_runs_take_the_colour_around_them() {
        let run = |length: f64, color| Run {
            segment: Segment::new(Point::ZERO, Point::ZERO),
            length: mm(length),
            color,
        };
        let colors = |runs: &[Run]| {
            let mut runs = runs.to_vec();
            absorb_short(&mut runs);
            runs.iter().map(|r| r.color).collect::<Vec<_>>()
        };
        let (a, b) = (Some(0), Some(1));
        assert_eq!(
            colors(&[run(5.0, a), run(0.2, b), run(0.2, b), run(5.0, a), run(9.0, b)]),
            [a, a, a, a, b]
        );
        assert_eq!(colors(&[run(5.0, a), run(0.1, None), run(5.0, b)]), [a, a, b]);
        assert_eq!(colors(&[run(5.0, a), run(0.4, None), run(5.0, b)]), [a, None, b]);
        assert_eq!(colors(&[run(5.0, None), run(0.4, a), run(5.0, None)]), [None, a, None], "dots stay");
    }

    #[test]
    fn a_square_painted_on_one_side() {
        let size = 1_000_000;
        let ring = square(size);
        let island = ExPolygon::new(ring.clone());
        for edge in 0..4 {
            let spans = [(edge, Span { from: 0.0, to: f64::from(size), color: 0 })];
            let areas = divide_island(island.as_ref(), 0, &spans);
            let [(0, area)] = &areas[..] else { panic!("{areas:?}") };
            // The triangle between the side and the centre.
            assert!((area.area() / f64::from(size).powi(2) - 0.25).abs() < 1e-5, "{}", area.area());
        }
    }

    #[test]
    fn colours_around_a_reflex_corner_share_the_island() {
        let corners = [(0, 0), (2, 0), (2, 1), (1, 1), (1, 2), (0, 2)];
        let ring: Polygon = corners.iter().map(|(x, y)| Point::new(x * 500_000, y * 500_000)).collect();
        let island = ExPolygon::new(ring);
        let spans: Vec<_> =
            (0..6).map(|e| (e, Span { from: 0.0, to: 1_000_000.0, color: usize::from(e >= 3) })).collect();
        let areas = divide_island(island.as_ref(), 0, &spans);
        assert_eq!(areas.len(), 2);
        let sum: f64 = areas.iter().map(|(_, a)| a.area()).sum();
        assert!((sum / island.area() - 1.0).abs() < 1e-5);
        assert!(areas[0].1.intersection(&areas[1].1).area() < 1e-5 * sum);
    }
}
