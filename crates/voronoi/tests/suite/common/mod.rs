//! Checks a diagram against the definition of a Voronoi diagram, by brute force.
#![allow(dead_code)]

use rslicer_primitives::glam::DVec2;
use rslicer_primitives::{Point, segments_intersect};
use rslicer_voronoi::{Builder, CellId, Diagram, Error, Source};

pub struct Input {
    pub points: Vec<Point>,
    pub segments: Vec<[Point; 2]>,
}

/// Small deterministic generator (xorshift*).
pub struct Random(pub u64);

impl Random {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    pub fn below(&mut self, n: i32) -> i32 {
        (((self.next() >> 32) * n as u64) >> 32) as i32
    }

    pub fn within(&mut self, r: i32) -> i32 {
        (((self.next() >> 32) as i64 * (2 * i64::from(r) + 1)) >> 32) as i32 - r
    }

    pub fn point(&mut self, r: i32) -> Point {
        Point::new(self.within(r), self.within(r))
    }
}

impl Input {
    pub fn rings(rings: &[&[(i32, i32)]]) -> Self {
        let segments = rings
            .iter()
            .flat_map(|ring| {
                let p = |i: usize| Point::new(ring[i % ring.len()].0, ring[i % ring.len()].1);
                (0..ring.len()).map(move |i| [p(i), p(i + 1)])
            })
            .collect();
        Self { points: Vec::new(), segments }
    }

    pub fn build(&self) -> Result<Diagram, Error> {
        Builder::new().build(self.points.iter().copied(), self.segments.iter().copied())
    }

    /// Whether everything is disjoint except for shared ends and repetition.
    pub fn is_valid(&self) -> bool {
        let same = |a: &[Point; 2], b: &[Point; 2]| a == b || (a[0] == b[1] && a[1] == b[0]);
        let points = self.points.iter().map(|&p| [p, p]);
        let all: Vec<_> = points.chain(self.segments.iter().copied()).collect();
        all.iter().enumerate().all(|(i, a)| all[..i].iter().all(|b| same(a, b) || touch_only_at_ends(a, b)))
    }

    fn site(&self, source: Source) -> [Point; 2] {
        match source {
            Source::Point(i) => [self.points[i]; 2],
            Source::SegmentStart(i) => [self.segments[i][0]; 2],
            Source::SegmentEnd(i) => [self.segments[i][1]; 2],
            Source::Segment(i) => self.segments[i],
        }
    }

    pub fn check(&self, d: &Diagram) {
        self.check_structure(d);
        self.check_geometry(d);
        if self.is_valid() {
            self.check_joints(d);
        }
    }

    fn check_structure(&self, d: &Diagram) {
        let mut sites: Vec<[Point; 2]> = self.points.iter().map(|&p| [p, p]).collect();
        for &[a, b] in &self.segments {
            sites.extend([[a, a], [b, b], [Ord::min(a, b), Ord::max(a, b)]]);
        }
        sites.sort_unstable();
        sites.dedup();
        assert_eq!(d.cell_count(), sites.len());
        if sites.len() < 2 {
            assert_eq!((d.edge_count(), d.vertex_count()), (0, 0));
            return;
        }
        assert_eq!(d.cell_count() + d.vertex_count(), d.edge_count() / 2 + 1, "Euler");

        let mut in_cells = 0;
        for c in d.cells() {
            for e in d.cell_edges(c) {
                in_cells += 1;
                assert!(in_cells <= d.edge_count());
                assert_eq!(d.cell(e), c);
            }
        }
        assert_eq!(in_cells, d.edge_count());
        let mut at_vertices = 0;
        for v in d.vertices() {
            let edges = d.vertex_edges(v).inspect(|&e| assert_eq!(d.origin(e), Some(v)));
            let degree = edges.take(d.edge_count() + 1).count();
            assert!(degree >= 3, "vertex of degree {degree}");
            at_vertices += degree;
        }
        assert_eq!(at_vertices, d.edges().filter(|&e| d.origin(e).is_some()).count());
        for e in d.edges() {
            assert_eq!(d.prev(d.next(e)), e);
            assert_eq!(d.next(d.prev(e)), e);
            assert_eq!(e.twin().twin(), e);
            assert_eq!(d.target(e), d.origin(d.next(e)));
            assert_ne!(d.cell(e), d.cell(e.twin()));
        }
    }

    fn check_geometry(&self, d: &Diagram) {
        let all: Vec<[Point; 2]> =
            self.points.iter().map(|&p| [p, p]).chain(self.segments.iter().copied()).collect();
        let nearest = |q: DVec2| all.iter().map(|s| distance(s, q)).fold(f64::INFINITY, f64::min);
        let own = |c: CellId, q: DVec2| distance(&self.site(d.source(c)), q);
        let tolerance = |q: DVec2| 1e-4_f64.max(q.abs().max_element() * 1e-12);

        for v in d.vertices() {
            let q = d.position(v);
            let clearance = nearest(q);
            for e in d.vertex_edges(v) {
                let distance = own(d.cell(e), q);
                assert!(
                    (distance - clearance).abs() <= tolerance(q),
                    "vertex {q}: {distance} for {clearance}"
                );
            }
        }
        // Points on every edge are nearest to both cells beside it.
        for e in d.undirected_edges() {
            let (left, right) = (self.site(d.edge_source(e)), self.site(d.edge_source(e.twin())));
            let Some([a, b]) = d.ends(e) else {
                if left[0] == left[1] && right[0] == right[1] {
                    // The left cell is on the left of the direction in which the edge runs.
                    let (l, r) = (left[0].as_f64(), right[0].as_f64());
                    let direction = (r - l).perp().normalize();
                    let from = (l + r) * 0.5;
                    let far = |p: DVec2| direction.dot(p - from).abs();
                    if d.origin(e).is_none() != d.target(e).is_none() {
                        let out = if d.target(e).is_none() { 1.0 } else { -1.0 };
                        let known = d.origin(e).or(d.target(e)).map(|v| d.position(v)).unwrap();
                        let q = known + direction * out * (1000.0 + far(known));
                        let error = own(d.cell(e), q) - nearest(q);
                        assert!(error <= tolerance(q) * 4.0, "ray at {q}: {error}");
                    }
                }
                continue;
            };
            for t in [0.25, 0.5, 0.75] {
                let q = if d.is_curved(e) {
                    let (point, line) = if left[0] == left[1] { (left[0], right) } else { (right[0], left) };
                    on_parabola(point, line, a, b, t)
                } else {
                    a.lerp(b, t)
                };
                let clearance = nearest(q);
                for c in [d.cell(e), d.cell(e.twin())] {
                    let distance = own(c, q);
                    // A parabola with the focus almost on the line is ill-conditioned in the direction across it.
                    let slack = tolerance(a).max(tolerance(b)).max(tolerance(q)) * 4.0;
                    assert!(distance - clearance <= slack, "edge at {q}: {distance} for {clearance}");
                }
            }
        }
    }

    /// Where segments of valid input meet, there is a vertex, unless one continues the other straight on.
    fn check_joints(&self, d: &Diagram) {
        for p in self.segments.iter().flatten() {
            let mut others: Vec<Point> = self
                .segments
                .iter()
                .filter(|s| s[0] != s[1] && s.contains(p))
                .map(|s| if s[0] == *p { s[1] } else { s[0] })
                .collect();
            others.sort_unstable();
            others.dedup();
            let straight = others.len() == 2 && (others[0] - *p).cross(*p - others[1]) == 0;
            if others.len() >= 2 && !straight {
                assert!(d.positions().contains(&p.as_f64()), "no vertex at {p:?}");
            }
        }
    }
}

fn touch_only_at_ends(a: &[Point; 2], b: &[Point; 2]) -> bool {
    if !segments_intersect(a[0], a[1], b[0], b[1]) {
        return true;
    }
    // They touch: fine if that is a shared end, and neither has another point of the other.
    let on = |p: Point, s: &[Point; 2]| (s[1] - s[0]).cross(p - s[0]) == 0 && (s[0] - p).dot(s[1] - p) <= 0;
    let shared = |p: Point| a.contains(&p) && b.contains(&p);
    let ends_ok = a.iter().all(|&p| !on(p, b) || shared(p)) && b.iter().all(|&p| !on(p, a) || shared(p));
    ends_ok && a.iter().any(|&p| shared(p))
}

pub fn distance(s: &[Point; 2], q: DVec2) -> f64 {
    let (d, w) = ((s[1] - s[0]).as_f64(), q - s[0].as_f64());
    let t = d.dot(w);
    if t <= 0.0 {
        w.length()
    } else if t >= d.length_squared() {
        q.distance(s[1].as_f64())
    } else {
        d.perp_dot(w).abs() / d.length()
    }
}

fn on_parabola(focus: Point, line: [Point; 2], a: DVec2, b: DVec2, t: f64) -> DVec2 {
    let origin = line[0].as_f64();
    let axis = (line[1] - line[0]).as_f64().normalize();
    let local = |p: DVec2| DVec2::new(axis.dot(p - origin), axis.perp_dot(p - origin));
    let f = local(focus.as_f64());
    let x = local(a).x + (local(b).x - local(a).x) * t;
    let y = if f.y == 0.0 { 0.0 } else { ((x - f.x).powi(2) + f.y * f.y) / (2.0 * f.y) };
    origin + axis * x + axis.perp() * y
}
