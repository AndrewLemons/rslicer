use std::cell::OnceCell;

use glam::DVec2;
use rslicer_voronoi::{Builder, Diagram, EdgeId, Source};
use rustc_hash::FxHashMap;

use crate::{
    Area, AreaOps, EPSILON, ExPolygonRef, Point, Segment, SegmentTree, ThickPolyline, discretize_parabola,
};

/// The centre lines of the parts of an area whose width lies between `min_width` and `max_width`, with the local width at
/// every point. Used where one extrusion of varying width should fill a thin wall or a gap.
///
/// Dead ends are extended to the outline. Branches shorter than twice the greatest width found are dropped, since they only
/// lead into corners. Lines that form a loop start and end in the same point.
// Orca: ExPolygon.cpp::ExPolygon::medial_axis, Geometry/MedialAxis.cpp
pub fn medial_axis(area: ExPolygonRef<'_>, min_width: f64, max_width: f64) -> Vec<ThickPolyline> {
    let mut builder = Builder::new();
    let build =
        |builder: &mut Builder, outlines: &[Segment]| builder.build([], outlines.iter().map(|s| [s.a, s.b]));
    let mut outlines = segments(&area);
    let diagram = match build(&mut builder, &outlines) {
        Ok(diagram) => diagram,
        Err(_) => {
            // Outlines that touch or cross. Closing merges what is too thin to print anyway.
            outlines = segments(&area.closed(2.0 * f64::from(EPSILON)));
            match build(&mut builder, &outlines) {
                Ok(diagram) => diagram,
                Err(error) => {
                    tracing::warn!(%error, "no centre lines for an area");
                    return Vec::new();
                }
            }
        }
    };
    let skeleton = Skeleton { diagram: &diagram, outlines: &outlines, index: OnceCell::new() };
    let mut lines = skeleton.trace(min_width, max_width);
    skeleton.finish_ends(&mut lines, max_width);
    lines
}

fn segments(area: &impl Area) -> Vec<Segment> {
    let mut out = Vec::new();
    for ring in area.outlines() {
        // The diagram has no vertex at a straight joint, so segments run from corner to corner.
        let first = out.len();
        for edge in ring.segments().filter(|s| s.a != s.b) {
            match out[first..].last_mut() {
                Some(last) if continues(*last, edge) => last.b = edge.b,
                _ => out.push(edge),
            }
        }
        if out.len() > first + 1 && continues(out[out.len() - 1], out[first]) {
            out[first].a = out[out.len() - 1].a;
            out.pop();
        }
    }
    out
}

fn continues(a: Segment, b: Segment) -> bool {
    a.vector().cross(b.vector()) == 0 && a.vector().dot(b.vector()) > 0
}

struct Skeleton<'a> {
    diagram: &'a Diagram,
    outlines: &'a [Segment],
    index: OnceCell<SegmentTree>,
}

impl Skeleton<'_> {
    fn index(&self) -> &SegmentTree {
        self.index.get_or_init(|| SegmentTree::from_segments(self.outlines.iter().copied()))
    }

    /// Width of the area at a vertex on the border of the cell of `source`.
    fn width_at(&self, vertex: DVec2, source: Source) -> f64 {
        2.0 * match source {
            Source::Segment(i) => {
                let s = self.outlines[i];
                let (a, v) = (s.a.as_f64(), s.vector().as_f64());
                let t = ((vertex - a).dot(v) / v.length_squared()).clamp(0.0, 1.0);
                vertex.distance(a + v * t)
            }
            corner => self.corner(corner).map_or(0.0, |p| vertex.distance(p.as_f64())),
        }
    }

    // Orca: MedialAxis.cpp::MedialAxis::validate_edge
    fn is_center_line(&self, edge: EdgeId, min_width: f64, max_width: f64) -> bool {
        if !self.diagram.is_primary(edge) {
            return false;
        }
        let Some([from, to]) = self.diagram.ends(edge) else { return false };
        let (left, right) = (self.diagram.edge_source(edge), self.diagram.edge_source(edge.twin()));
        let (w0, w1) = (self.width_at(from, left), self.width_at(to, left));
        if (w0 < min_width && w1 < min_width) || (w0 > max_width && w1 > max_width) {
            return false;
        }
        let vanishes = w0.min(w1) < f64::from(EPSILON);
        if let (Source::Segment(l), Source::Segment(r)) = (left, right) {
            // Only outlines that face each other enclose a line, which leaves out the bisectors of corners. The angle of
            // very short pieces means nothing, so they pass.
            let (l, r) = (self.outlines[l].vector(), self.outlines[r].vector());
            let faces = r.angle_to(-l).abs() <= std::f64::consts::FRAC_PI_8;
            if !faces && (vanishes || from.distance(to) >= min_width) {
                return false;
            }
        } else if vanishes {
            return false;
        }
        self.is_inside(edge, from, to)
    }

    /// Whether an edge lies in the area. It never crosses an outline.
    fn is_inside(&self, edge: EdgeId, from: DVec2, to: DVec2) -> bool {
        for half in [edge, edge.twin()] {
            if let Source::Segment(i) = self.diagram.edge_source(half) {
                let s = self.outlines[i];
                let side = |p: DVec2| s.vector().as_f64().perp_dot(p - s.a.as_f64());
                let (a, b) = (side(from), side(to));
                return if a.abs() > b.abs() { a > 0.0 } else { b > 0.0 };
            }
        }
        self.index().contains(Point::from_f64(from.midpoint(to)))
    }

    // Orca: MedialAxis.cpp::MedialAxis::build
    fn trace(&self, min_width: f64, max_width: f64) -> Vec<ThickPolyline> {
        let mut unused: Vec<bool> =
            self.diagram.undirected_edges().map(|e| self.is_center_line(e, min_width, max_width)).collect();
        let mut lines = Vec::new();
        for edge in self.diagram.undirected_edges() {
            if !std::mem::take(&mut unused[edge.undirected()]) {
                continue;
            }
            let mut line = ThickPolyline::default();
            // Backwards from the start of the edge, then turn around.
            let start = self.diagram.origin(edge).expect("center lines are bounded");
            self.push(self.diagram.position(start), edge, &mut line);
            line.free_end = self.grow(edge.twin(), &mut unused, &mut line);
            line.reverse();
            self.push_edge(edge, &mut line);
            line.free_end = self.grow(edge, &mut unused, &mut line);
            if line.points.len() < 2 {
                continue;
            }
            if line.is_loop() {
                (line.free_start, line.free_end) = (false, false);
            }
            lines.push(line);
        }
        lines
    }

    fn push(&self, at: DVec2, edge: EdgeId, line: &mut ThickPolyline) {
        line.push(Point::from_f64(at), self.width_at(at, self.diagram.edge_source(edge)));
    }

    /// Appends an edge whose start is already there. Curves around corners are followed closely: the reference cuts them
    /// short, which makes the line too wide next to the corner.
    fn push_edge(&self, edge: EdgeId, line: &mut ThickPolyline) {
        /// Greatest distance between a curve and its chords, 5 µm.
        const CHORD_ERROR: f64 = 500.0;

        let [start, end] = self.diagram.ends(edge).expect("center lines are bounded");
        let sources = [edge, edge.twin()].map(|e| self.diagram.edge_source(e));
        let curve = match sources {
            [Source::Segment(s), point] | [point, Source::Segment(s)] if self.diagram.is_curved(edge) => {
                self.corner(point).map(|focus| (focus, self.outlines[s]))
            }
            _ => None,
        };
        if let Some((focus, directrix)) = curve {
            let step = (8.0 * CHORD_ERROR * directrix.line_distance(focus)).sqrt().max(CHORD_ERROR);
            let points = discretize_parabola(focus, directrix, start, end, step, None);
            for &p in &points[1..points.len() - 1] {
                self.push(p, edge, line);
            }
        }
        self.push(end, edge, line);
    }

    fn corner(&self, source: Source) -> Option<Point> {
        match source {
            Source::SegmentStart(i) => Some(self.outlines[i].a),
            Source::SegmentEnd(i) => Some(self.outlines[i].b),
            _ => None,
        }
    }

    /// Follows the line beyond the end of `edge` to the next junction. Returns whether it is a dead end instead.
    fn grow(&self, mut edge: EdgeId, unused: &mut [bool], line: &mut ThickPolyline) -> bool {
        loop {
            let vertex = self.diagram.target(edge).expect("center lines are bounded");
            let mut onward = self.diagram.vertex_edges(vertex).filter(|e| unused[e.undirected()]);
            let Some(next) = onward.next() else { return true };
            if onward.next().is_some() {
                return false;
            }
            drop(onward);
            unused[next.undirected()] = false;
            self.push_edge(next, line);
            edge = next;
        }
    }

    /// Extends dead ends to the outline, drops stubs and joins what they separated.
    fn finish_ends(&self, lines: &mut Vec<ThickPolyline>, max_width: f64) {
        let widest = lines.iter().flat_map(|l| &l.widths).fold(0.0f64, |a, &b| a.max(b));
        let mut dropped = false;
        lines.retain_mut(|line| {
            for _ in 0..2 {
                if line.free_end
                    && let Some(end) = self.extended(line, max_width)
                {
                    *line.points.last_mut().expect("a line has points") = end;
                }
                line.reverse();
            }
            // Extension reaches up to half the width, so the length means something only now.
            let keep = !(line.free_start || line.free_end) || line.length() >= 2.0 * widest;
            dropped |= !keep;
            keep
        });
        if dropped {
            join(lines);
        }
    }

    /// Where the line would leave the area if its last segment went on.
    fn extended(&self, line: &ThickPolyline, max_width: f64) -> Option<Point> {
        let [.., before, end] = line.points[..] else { return None };
        if self.index().nearest(end)?.distance <= f64::from(EPSILON) {
            return None;
        }
        let ray = Segment::new(end, end + (end - before).with_length(max_width));
        self.index().crossings(ray).first().map(|hit| hit.point)
    }
}

/// Connects lines that end in the same point, now that fewer meet there. Where still more than two do, any pair will do:
/// the path planner would travel between them at no cost anyway.
fn join(lines: &mut Vec<ThickPolyline>) {
    let mut at: FxHashMap<Point, Vec<usize>> = FxHashMap::default();
    for (i, line) in lines.iter().enumerate() {
        for end in [line.points[0], line.points[line.points.len() - 1]] {
            at.entry(end).or_default().push(i);
        }
    }
    for i in 0..lines.len() {
        while !lines[i].points.is_empty() && !(lines[i].free_start && lines[i].free_end) {
            let (start, end) = (lines[i].points[0], lines[i].points[lines[i].points.len() - 1]);
            let candidates = [start, end].into_iter().filter_map(|p| at.get(&p)).flatten();
            let Some(&other) = candidates.filter(|&&j| j > i && !lines[j].points.is_empty()).min() else {
                break;
            };
            let mut other = std::mem::take(&mut lines[other]);
            let line = &mut lines[i];
            if other.points[0] != end && other.points[other.points.len() - 1] != end {
                line.reverse();
            }
            if other.points[0] != line.points[line.points.len() - 1] {
                other.reverse();
            }
            line.points.extend_from_slice(&other.points[1..]);
            line.widths.extend_from_slice(&other.widths[1..]);
            line.free_end = other.free_end;
        }
    }
    lines.retain(|line| !line.points.is_empty());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ExPolygon, Polygon};

    const MM: f64 = 100_000.0;

    fn polygon(coords: &[(f64, f64)]) -> Polygon {
        coords.iter().map(|&(x, y)| Point::from_mm(DVec2::new(x, y))).collect()
    }

    fn axis(area: &ExPolygon, min: f64, max: f64) -> Vec<ThickPolyline> {
        let lines = medial_axis(area.as_ref(), min * MM, max * MM);
        for line in &lines {
            assert_eq!(line.points.len(), line.widths.len());
            assert!(line.points.windows(2).all(|w| w[0] != w[1]));
        }
        lines
    }

    // Slic3r: t/thin.t, which the reference no longer runs.
    #[test]
    fn rectangle_gives_one_line_to_both_ends() {
        let lines = axis(&polygon(&[(0.0, 0.0), (20.0, 0.0), (20.0, 1.0), (0.0, 1.0)]).into(), 0.5, 2.0);
        assert_eq!(lines.len(), 1);
        assert!((lines[0].length() - 20.0 * MM).abs() < 2.0, "{}", lines[0].length());
        assert!(lines[0].free_start && lines[0].free_end);
        assert!(lines[0].widths.iter().all(|w| (w - MM).abs() < 1.0));
    }

    #[test]
    fn width_limits() {
        let bar = polygon(&[(0.0, 0.0), (20.0, 0.0), (20.0, 1.0), (0.0, 1.0)]).into();
        assert!(axis(&bar, 1.1, 2.0).is_empty());
        assert!(axis(&bar, 0.2, 0.0).is_empty());
        let square = polygon(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)]).into();
        assert!(axis(&square, 0.5, 2.0).is_empty(), "corners are not thin walls");
    }

    #[test]
    fn ring_gives_a_loop() {
        let mut area = ExPolygon::new(Polygon::circle(10.0 * MM, 500.0));
        let mut hole = Polygon::circle(9.0 * MM, 500.0);
        hole.reverse();
        area.push_hole(&hole);
        let lines = axis(&area, 0.5, 2.0);
        assert_eq!(lines.len(), 1);
        assert!(lines[0].is_loop() && !lines[0].free_start && !lines[0].free_end);
        assert!((lines[0].length() / MM - 19.0 * std::f64::consts::PI).abs() < 0.1);
    }

    #[test]
    fn tapered_and_branched_shapes() {
        let taper = polygon(&[(0.0, 0.0), (20.0, 0.4), (20.0, 0.6), (0.0, 1.0)]).into();
        let lines = axis(&taper, 0.1, 2.0);
        assert_eq!(lines.len(), 1);
        let (first, last) = (lines[0].widths[0], lines[0].widths[lines[0].widths.len() - 1]);
        assert!((first.max(last) - MM).abs() < 0.1 * MM && first.min(last) < 0.25 * MM);

        let tee = [
            (0.0, 0.0),
            (20.0, 0.0),
            (20.0, 1.0),
            (10.5, 1.0),
            (10.5, 10.0),
            (9.5, 10.0),
            (9.5, 1.0),
            (0.0, 1.0),
        ];
        let lines = axis(&polygon(&tee).into(), 0.5, 3.0);
        let total: f64 = lines.iter().map(ThickPolyline::length).sum();
        // Two of the three branches are joined into one line, as in the reference.
        assert_eq!(lines.len(), 2);
        assert!((total / MM - 29.5).abs() < 0.5, "{}", total / MM);
    }

    #[test]
    fn touching_outlines_are_repaired() {
        // A hole whose corner lies on the contour.
        let mut area = ExPolygon::new(polygon(&[(0.0, 0.0), (20.0, 0.0), (20.0, 3.0), (0.0, 3.0)]));
        area.push_hole(&polygon(&[(5.0, 1.0), (10.0, 3.0), (15.0, 1.0)]));
        assert!(!axis(&area, 0.2, 2.0).is_empty());
    }
}
