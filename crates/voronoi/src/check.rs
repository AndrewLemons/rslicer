//! Proof that the sweep produced a Voronoi diagram, in linear time.
//!
//! The sweep decides everything about valid input exactly, but accepts segments that cross, for which its result makes no
//! sense. These conditions together hold only for a correct diagram: every cell has one boundary, the boundaries fit together
//! to a plane, every vertex is equidistant from its sites, every boundary runs counter-clockwise around its site, and the cell
//! of a segment covers all of it.

use rslicer_primitives::glam::DVec2;

use crate::circle::TOLERANCE;
use crate::diagram::Diagram;
use crate::site::SiteRecord;

/// How much an error may exceed that of a single vertex: vertices have been merged, and distances add rounding.
const SLACK: f64 = 32.0;

pub fn is_sound(diagram: &Diagram, sites: &[SiteRecord]) -> bool {
    if sites.len() < 2 {
        return diagram.edge_count() == 0;
    }
    let faces = sites.len() + diagram.vertex_count();
    if faces != diagram.edge_count() / 2 + 1 {
        return false;
    }
    let mut radii = vec![f64::NAN; diagram.vertex_count()];
    let mut edges = 0;
    for (cell, site) in diagram.cells().zip(sites) {
        let Some(first) = diagram.cell_edge(cell) else { return false };
        let frame = Frame::new(site);
        let mut edge = first;
        let mut origin = diagram.origin(edge).map(|v| frame.locate(diagram.position(v)));
        // How much of the segment its cell covers.
        let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
        loop {
            edges += 1;
            if edges > diagram.edge_count() {
                return false;
            }
            if let (Some(vertex), Some(at)) = (diagram.origin(edge), &origin) {
                let radius = &mut radii[vertex.index()];
                if radius.is_nan() {
                    *radius = at.distance;
                }
                // Written so that NaN fails.
                let equidistant = (*radius - at.distance).abs() <= at.tolerance;
                if !(equidistant && frame.reaches(at)) {
                    return false;
                }
                low = low.min(at.p.x - at.tolerance);
                high = high.max(at.p.x + at.tolerance);
            }
            let target = diagram.target(edge).map(|v| frame.locate(diagram.position(v)));
            // Around its focus, a parabola may turn by more than half a circle. The segment's cell checks it.
            let checkable = frame.is_segment || !diagram.is_curved(edge);
            if checkable
                && let (Some(from), Some(to)) = (&origin, &target)
                && !frame.runs_forward(from, to)
            {
                return false;
            }
            // Segments end, so far away only points are nearest: a segment's cell reaches infinity only beside its own ends.
            let bounded = origin.is_some() && target.is_some();
            if frame.is_segment && !bounded {
                if diagram.is_primary(edge) {
                    return false;
                }
                let end = sites[diagram.cell(edge.twin()).index()].start;
                if end == site.start { low = 0.0 } else { high = frame.length }
            }
            origin = target;
            edge = diagram.next(edge);
            if edge == first {
                break;
            }
        }
        if frame.is_segment && !(low <= 0.0 && high >= frame.length) {
            return false;
        }
    }
    edges == diagram.edge_count()
}

/// Coordinates in which the site is the origin, or lies on the x axis from zero to `length`.
struct Frame {
    origin: DVec2,
    axis: DVec2,
    length: f64,
    is_segment: bool,
}

struct Located {
    p: DVec2,
    distance: f64,
    tolerance: f64,
}

impl Frame {
    fn new(site: &SiteRecord) -> Self {
        let d = (site.end - site.start).as_f64();
        let length = d.length();
        let is_segment = site.is_segment();
        let axis = if is_segment { d / length } else { DVec2::X };
        Self { origin: site.start.as_f64(), axis, length, is_segment }
    }

    fn locate(&self, vertex: DVec2) -> Located {
        let d = vertex - self.origin;
        let p = if self.is_segment { DVec2::new(self.axis.dot(d), self.axis.perp_dot(d)) } else { d };
        let distance = if self.is_segment { p.y.abs() } else { p.length() };
        let far = vertex.abs().max_element().max(d.abs().max_element());
        let tolerance = SLACK * TOLERANCE.max(far * 64.0 * f64::EPSILON);
        Located { p, distance, tolerance }
    }

    /// Whether the vertex lies in the strip where the interior of the segment can be nearest.
    fn reaches(&self, at: &Located) -> bool {
        !self.is_segment || (at.p.x >= -at.tolerance && at.p.x <= self.length + at.tolerance)
    }

    fn runs_forward(&self, from: &Located, to: &Located) -> bool {
        let tolerance = from.tolerance.max(to.tolerance);
        if self.is_segment {
            // An edge beyond the axis would leave the cell through the site.
            let crosses = from.p.y.min(to.p.y) < -tolerance && from.p.y.max(to.p.y) > tolerance;
            let advance = (to.p.x - from.p.x) * (from.p.y + to.p.y).signum();
            advance <= tolerance && (!crosses || (to.p.x - from.p.x).abs() <= tolerance)
        } else {
            from.p.perp_dot(to.p) >= -tolerance * (from.distance + to.distance)
        }
    }
}
