//! The skeleton of an area: its medial axis, with ribs that divide the area into quads.

use rslicer_geometry::glam::DVec2;
use rslicer_geometry::{Point, Segment, UNITS_PER_MM, discretize_parabola};
use rslicer_voronoi::{Builder, CellId, Diagram, Source, VertexId};

pub const NONE: u32 = u32::MAX;

/// Edges of the skeleton are cut into pieces of about this length.
const STEP: f64 = 0.8 * UNITS_PER_MM;

#[derive(Clone, Copy, Debug)]
pub struct Node {
    pub p: DVec2,
    /// Distance to the outline in units. Whole, so that places equally far from it compare equal.
    pub radius: i32,
    /// An edge that starts here.
    pub edge: u32,
    /// The number of beads across the area, or -1 if not known.
    pub beads: i32,
    /// How far the transition from `beads` to one more has come.
    pub transition: f64,
    /// Where the radius is constant around the node, the length of the way to the nearest edge on which it grows.
    pub climb: f64,
}

/// A half-edge. `next` and `prev` run along the quad to its left; a quad begins and ends on the outline.
#[derive(Clone, Copy, Debug)]
pub struct Edge {
    pub from: u32,
    pub to: u32,
    pub twin: u32,
    pub next: u32,
    pub prev: u32,
    /// Part of the medial axis proper, where beads from both sides meet.
    pub central: bool,
    /// Runs from the skeleton to the outline rather than along the skeleton.
    pub rib: bool,
}

/// Half-edges and nodes are numbered. Removed ones stay in place, with `twin` and `edge` set to [`NONE`].
#[derive(Debug, Default)]
pub struct Graph {
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    /// For each Voronoi edge, the last piece made for the side visited first.
    pieces: Vec<u32>,
    /// The node of each Voronoi vertex.
    vertices: Vec<u32>,
    outline: Vec<[Point; 2]>,
    /// For every point of the outline, the one before.
    previous: Vec<u32>,
}

impl Graph {
    pub fn length(&self, edge: u32) -> f64 {
        self.vector(edge).length()
    }

    pub fn vector(&self, edge: u32) -> DVec2 {
        let edge = self.edges[edge as usize];
        self.nodes[edge.to as usize].p - self.nodes[edge.from as usize].p
    }

    pub fn from(&self, edge: u32) -> &Node {
        &self.nodes[self.edges[edge as usize].from as usize]
    }

    pub fn to(&self, edge: u32) -> &Node {
        &self.nodes[self.edges[edge as usize].to as usize]
    }

    pub fn to_mut(&mut self, edge: u32) -> &mut Node {
        &mut self.nodes[self.edges[edge as usize].to as usize]
    }

    pub fn is_central(&self, edge: u32) -> bool {
        self.edges[edge as usize].central
    }

    pub fn set_central(&mut self, edge: u32) {
        let twin = self.edges[edge as usize].twin;
        self.edges[edge as usize].central = true;
        self.edges[twin as usize].central = true;
    }

    pub fn edge_ids(&self) -> std::ops::Range<u32> {
        0..self.edges.len() as u32
    }

    fn around(&self, first: u32, stop: u32) -> impl Iterator<Item = u32> + '_ {
        let mut at = first;
        std::iter::from_fn(move || {
            let edge = at;
            if edge == NONE || edge == stop {
                return None;
            }
            at = self.edges[self.edges[edge as usize].twin as usize].next;
            Some(edge)
        })
    }

    /// The edges on from the end of `edge`, without the way back.
    pub fn onward(&self, edge: u32) -> impl Iterator<Item = u32> + '_ {
        let edge = self.edges[edge as usize];
        self.around(edge.next, edge.twin)
    }

    /// All edges that start at a node.
    pub fn outgoing(&self, node: u32) -> impl Iterator<Item = u32> + '_ {
        let first = self.nodes[node as usize].edge;
        let second = self.edges[self.edges[first as usize].twin as usize].next;
        std::iter::once(first).chain(self.around(second, first))
    }

    /// Whether the area gets wider along the edge. On a plateau, whether it leads to where it does.
    // Orca: SkeletalTrapezoidationGraph.cpp::STHalfEdge::isUpward
    pub fn is_upward(&self, edge: u32) -> bool {
        let (from, to) = (self.from(edge), self.to(edge));
        let level = to.radius.cmp(&from.radius).then(from.climb.total_cmp(&to.climb));
        level.then(from.p.x.total_cmp(&to.p.x)).then(from.p.y.total_cmp(&to.p.y)).is_gt()
    }

    /// Whether the area is nowhere wider around the node. With `strict`, it has to get narrower everywhere.
    pub fn is_peak(&self, node: u32, strict: bool) -> bool {
        let Node { radius, climb, .. } = self.nodes[node as usize];
        radius > 0
            && climb == f64::INFINITY
            && self.outgoing(node).all(|e| self.to(e).radius < radius + i32::from(!strict))
    }

    /// Replaces the graph by the skeleton of an area. Its rings must not have straight corners. False if that fails.
    // Orca: SkeletalTrapezoidation.cpp::constructFromPolygons
    pub fn build<'a>(
        &mut self,
        builder: &mut Builder,
        rings: impl Iterator<Item = &'a [Point]>,
        angle: f64,
    ) -> bool {
        self.nodes.clear();
        self.edges.clear();
        self.outline.clear();
        self.previous.clear();
        for ring in rings {
            let start = self.outline.len() as u32;
            let n = ring.len();
            self.outline.extend((0..n).map(|i| [ring[i], ring[(i + 1) % n]]));
            self.previous.extend((0..n).map(|i| start + ((i + n - 1) % n) as u32));
        }
        let diagram = match builder.build([], self.outline.iter().copied()) {
            Ok(diagram) => diagram,
            Err(error) => {
                tracing::warn!(%error, "no skeleton of an area");
                return false;
            }
        };
        self.pieces.clear();
        self.pieces.resize(diagram.edge_count() / 2, NONE);
        self.vertices.clear();
        self.vertices.resize(diagram.vertex_count(), NONE);
        for cell in diagram.cells() {
            self.add_cell(&diagram, cell, angle);
        }
        if self.edges.iter().any(|e| e.twin == NONE) {
            tracing::warn!("the skeleton of an area has holes");
            return false;
        }
        self.separate_corners();
        self.collapse_points();
        self.drop_removed();
        self.measure_climbs();
        true
    }

    fn add_cell(&mut self, diagram: &Diagram, cell: CellId, angle: f64) {
        let corner = |i: usize| {
            let p = self.outline[i][0];
            let before = self.outline[self.previous[i] as usize][0];
            let after = self.outline[i][1];
            // Only corners that point inwards have a cell inside.
            rslicer_geometry::cross3(before, p, after) < 0
        };
        let point_cell = |p: Point| {
            let ends_here = |&e: &_| diagram.target(e).is_some_and(|v| diagram.position(v) == p.as_f64());
            let last = diagram.cell_edges(cell).find(ends_here)?;
            Some((diagram.next(last), last, [p, p]))
        };
        let found = match diagram.source(cell) {
            Source::Segment(i) => {
                let [a, b] = self.outline[i];
                diagram.segment_side(cell, a, b).map(|(first, last)| (first, last, [b, a]))
            }
            Source::SegmentStart(i) if corner(i) => point_cell(self.outline[i][0]),
            _ => None,
        };
        let Some((first, last, source)) = found else { return };
        let mut previous = NONE;
        let mut edge = first;
        loop {
            previous = self.add_voronoi_edge(diagram, edge, previous, source, angle);
            if edge == last {
                break;
            }
            if previous != NONE {
                previous = self.add_rib(previous, source);
            }
            edge = diagram.next(edge);
        }
        if previous != NONE {
            let end = self.edges[previous as usize].to;
            self.nodes[end as usize].radius = 0;
        }
    }

    fn add_node(&mut self, p: DVec2, radius: i32) -> u32 {
        self.nodes.push(Node { p, radius, edge: NONE, beads: -1, transition: 0.0, climb: f64::INFINITY });
        self.nodes.len() as u32 - 1
    }

    fn vertex(&mut self, diagram: &Diagram, vertex: VertexId) -> u32 {
        if self.vertices[vertex.index()] == NONE {
            self.vertices[vertex.index()] = self.add_node(diagram.position(vertex), 0);
        }
        self.vertices[vertex.index()]
    }

    fn add_edge(&mut self, from: u32, to: u32, twin: u32, prev: u32, rib: bool) -> u32 {
        let edge = self.edges.len() as u32;
        self.edges.push(Edge { from, to, twin, next: NONE, prev, central: false, rib });
        self.nodes[from as usize].edge = edge;
        if prev != NONE {
            self.edges[prev as usize].next = edge;
        }
        edge
    }

    /// Adds the pieces of a Voronoi edge with ribs between them. Returns the last piece.
    fn add_voronoi_edge(
        &mut self,
        diagram: &Diagram,
        edge: rslicer_voronoi::EdgeId,
        mut previous: u32,
        source: [Point; 2],
        angle: f64,
    ) -> u32 {
        let twin = self.pieces[edge.undirected()];
        if twin != NONE {
            // The other side is there already: follow it backwards.
            let end = diagram.target(edge).map_or(NONE, |v| self.vertices[v.index()]);
            let mut twin = twin;
            loop {
                let Edge { from, to, prev, .. } = self.edges[twin as usize];
                previous = self.add_edge(to, from, twin, previous, false);
                self.edges[twin as usize].twin = previous;
                if from == end || prev == NONE {
                    return previous;
                }
                twin = self.edges[self.edges[prev as usize].twin as usize].prev;
                previous = self.add_rib(previous, source);
            }
        }
        let (Some(first), Some(last)) = (diagram.origin(edge), diagram.target(edge)) else {
            return previous; // Cannot happen inside an area. `build` notices the missing twin.
        };
        let points = self.divide(diagram, edge, angle);
        let mut from = self.vertex(diagram, first);
        for (i, &p) in points.iter().enumerate().skip(1) {
            let is_last = i + 1 == points.len();
            let to = if is_last { self.vertex(diagram, last) } else { self.add_node(p, 0) };
            previous = self.add_edge(from, to, NONE, previous, false);
            if !is_last {
                previous = self.add_rib(previous, source);
            }
            from = to;
        }
        self.pieces[edge.undirected()] = previous;
        previous
    }

    /// The points at which a Voronoi edge is cut. Those halfway between two points, or a point and a line, are not as
    /// far from the outline as straight interpolation says, and may be central in the middle but not further out.
    // Orca: SkeletalTrapezoidation.cpp::discretize
    fn divide(&self, diagram: &Diagram, edge: rslicer_voronoi::EdgeId, angle: f64) -> Vec<DVec2> {
        let [start, end] = diagram.ends(edge).unwrap_or_default();
        let (left, right) = (diagram.edge_source(edge), diagram.edge_source(edge.twin()));
        let point = |source| match source {
            Source::SegmentStart(i) => Some(self.outline[i][0]),
            Source::SegmentEnd(i) => Some(self.outline[i][1]),
            _ => None,
        };
        let line = |source| match source {
            Source::Segment(i) => self.outline[i],
            _ => unreachable!("neither a point nor a segment"),
        };
        if !diagram.is_primary(edge) {
            return vec![start, end];
        }
        let curve = |focus, [a, b]: [Point; 2]| {
            discretize_parabola(focus, Segment::new(a, b), start, end, STEP, Some((0.5 * angle).atan()))
        };
        let (a, b) = match (point(left), point(right)) {
            (None, None) => return vec![start, end],
            (Some(p), None) => return curve(p, line(right)),
            (None, Some(p)) => return curve(p, line(left)),
            (Some(a), Some(b)) => (a.as_f64(), b.as_f64()),
        };
        let length = start.distance(end);
        let along = (end - start).normalize_or_zero();
        // Where the edge crosses the line between the points, and how far from there it stops being central.
        let middle = ((a + b) / 2.0 - start).dot(along);
        let reach = 0.5 * a.distance(b) * (0.5 * angle).tan();
        let steps = 2.0 * (length / STEP / 2.0).round().max(0.5);
        let mut stops: Vec<f64> = (1..steps.ceil() as u32).map(|i| length * f64::from(i) / steps).collect();
        stops
            .extend([middle - reach, middle + reach].into_iter().filter(|s| (1.0..length - 1.0).contains(s)));
        stops.sort_by(f64::total_cmp);
        stops.dedup_by(|b, a| *b - *a < 1.0);
        let inner = stops.into_iter().map(|s| start + along * s);
        std::iter::once(start).chain(inner).chain([end]).collect()
    }

    /// Adds a rib from the end of `previous` to the nearest point of the outline. Returns the half on the next quad.
    fn add_rib(&mut self, previous: u32, [a, b]: [Point; 2]) -> u32 {
        let from = self.edges[previous as usize].to;
        let p = self.nodes[from as usize].p;
        let (a, b) = (a.as_f64(), b.as_f64());
        let along = (b - a).normalize_or_zero();
        let foot = a + along * (p - a).dot(along);
        self.nodes[from as usize].radius = p.distance(foot).round() as i32;
        let to = self.add_node(foot, 0);
        self.link_rib(from, to, previous)
    }

    fn link_rib(&mut self, from: u32, to: u32, previous: u32) -> u32 {
        let there = self.add_edge(from, to, NONE, previous, true);
        let back = self.add_edge(to, from, there, NONE, true);
        self.edges[there as usize].twin = back;
        back
    }

    /// Gives every quad that starts in a corner of the outline a corner of its own.
    fn separate_corners(&mut self) {
        for i in 0..self.edges.len() {
            let Edge { from, prev, twin, .. } = self.edges[i];
            if prev != NONE {
                continue;
            }
            if self.nodes[from as usize].edge == i as u32 {
                continue;
            }
            let node = self.nodes[from as usize];
            self.nodes.push(Node { edge: i as u32, ..node });
            let own = self.nodes.len() as u32 - 1;
            self.edges[i].from = own;
            self.edges[twin as usize].to = own;
        }
    }

    /// Merges nodes at the same point, which Voronoi diagrams have where more than three cells meet.
    // Orca: SkeletalTrapezoidationGraph.cpp::collapseSmallEdges
    fn collapse_points(&mut self) {
        for start in 0..self.edges.len() as u32 {
            if self.edges[start as usize].prev != NONE || self.edges[start as usize].twin == NONE {
                continue;
            }
            let middle = self.edges[start as usize].next;
            let mut end = middle;
            while self.edges[end as usize].next != NONE {
                end = self.edges[end as usize].next;
            }
            if middle != end && self.length(middle) < 1.0 {
                self.collapse_middle(middle, end);
            }
            let touching = |a: u32, b: u32| self.nodes[a as usize].p.distance(self.nodes[b as usize].p) < 1.0;
            let (first, last) = (self.edges[start as usize], self.edges[end as usize]);
            if first.next == end && touching(first.from, last.to) && touching(first.to, last.from) {
                // The quad has become a line.
                let (left, right) = (first.twin, last.twin);
                self.edges[left as usize].to = last.to;
                self.edges[left as usize].twin = right;
                self.edges[right as usize].twin = left;
                self.nodes[last.to as usize].edge = right;
                self.leave(last.from, end);
                self.nodes[first.from as usize].edge = NONE;
                self.edges[start as usize].twin = NONE;
                self.edges[end as usize].twin = NONE;
            }
        }
    }

    /// Makes sure that the node does not refer to an edge about to be removed.
    fn leave(&mut self, node: u32, edge: u32) {
        if self.nodes[node as usize].edge == edge {
            let Edge { twin, prev, .. } = self.edges[edge as usize];
            let other = self.edges[twin as usize].next;
            self.nodes[node as usize].edge =
                if other == NONE { self.edges[prev as usize].twin } else { other };
        }
    }

    fn collapse_middle(&mut self, middle: u32, end: u32) {
        let Edge { from, to, twin, next, prev, .. } = self.edges[middle as usize];
        let mut edge = end;
        while edge != NONE && edge != twin {
            let back = self.edges[edge as usize].twin;
            self.edges[edge as usize].from = from;
            self.edges[back as usize].to = from;
            edge = self.edges[back as usize].next;
        }
        self.leave(from, middle);
        self.nodes[to as usize].edge = NONE;
        let other = self.edges[twin as usize];
        for (a, b) in [(prev, next), (other.prev, other.next)] {
            self.edges[a as usize].next = b;
            self.edges[b as usize].prev = a;
        }
        self.edges[middle as usize].twin = NONE;
        self.edges[twin as usize].twin = NONE;
    }

    /// Closes the gaps that removed edges and nodes leave.
    fn drop_removed(&mut self) {
        fn number(alive: impl Iterator<Item = bool>) -> Vec<u32> {
            let mut count = 0;
            let id = |alive| {
                count += u32::from(alive);
                if alive { count - 1 } else { NONE }
            };
            alive.map(id).collect()
        }
        let edges = number(self.edges.iter().map(|e| e.twin != NONE));
        let nodes = number(self.nodes.iter().map(|n| n.edge != NONE));
        self.edges.retain(|e| e.twin != NONE);
        self.nodes.retain(|n| n.edge != NONE);
        let edge = |id: &mut u32| {
            if *id != NONE {
                *id = edges[*id as usize];
            }
        };
        for e in &mut self.edges {
            [&mut e.twin, &mut e.next, &mut e.prev].into_iter().for_each(edge);
            e.from = nodes[e.from as usize];
            e.to = nodes[e.to as usize];
        }
        for n in &mut self.nodes {
            edge(&mut n.edge);
        }
        // Going around a node on the outline only works from the start of its quad.
        for i in 0..self.edges.len() {
            if self.edges[i].prev == NONE {
                self.nodes[self.edges[i].from as usize].edge = i as u32;
            }
        }
    }

    // Orca: SkeletalTrapezoidationGraph.cpp::STHalfEdge::distToGoUp searches the plateau every time.
    fn measure_climbs(&mut self) {
        let mut open = std::collections::BinaryHeap::new();
        for i in 0..self.edges.len() {
            let (from, to) = (self.from(i as u32), self.to(i as u32));
            if from.radius < to.radius && from.radius > 0 {
                let node = self.edges[i].from;
                if self.nodes[node as usize].climb != 0.0 {
                    self.nodes[node as usize].climb = 0.0;
                    open.push((std::cmp::Reverse(0_i64), node));
                }
            }
        }
        while let Some((std::cmp::Reverse(climb), node)) = open.pop() {
            let radius = self.nodes[node as usize].radius;
            if self.nodes[node as usize].climb < climb as f64 {
                continue;
            }
            let first = self.nodes[node as usize].edge;
            let mut edge = first;
            loop {
                let Edge { to, twin, .. } = self.edges[edge as usize];
                let climb = climb + (self.length(edge).round() as i64).max(1);
                let neighbour = &mut self.nodes[to as usize];
                if neighbour.radius == radius && (climb as f64) < neighbour.climb {
                    neighbour.climb = climb as f64;
                    open.push((std::cmp::Reverse(climb), to));
                }
                edge = self.edges[twin as usize].next;
                if edge == first || edge == NONE {
                    break;
                }
            }
        }
    }

    /// Splits an edge at `distance` from its start, with ribs to both sides. Returns the second part.
    // Orca: SkeletalTrapezoidationGraph.cpp::insertNode
    pub fn split(&mut self, edge: u32, distance: f64, beads: i32) -> u32 {
        let twin = self.edges[edge as usize].twin;
        let (from, to) = (*self.from(edge), *self.to(edge));
        let t = distance / self.length(edge);
        let radius = f64::from(from.radius) + t * f64::from(to.radius - from.radius);
        let middle = self.add_node(from.p.lerp(to.p, t), radius.round() as i32);
        self.nodes[middle as usize].beads = beads;
        self.nodes[middle as usize].climb = if from.radius != to.radius {
            0.0
        } else {
            let length = self.length(edge);
            (from.climb + distance).min(to.climb + length - distance)
        };
        let second = self.split_side(edge, middle);
        let second_twin = self.split_side(twin, middle);
        for (a, b) in [(edge, second_twin), (twin, second)] {
            self.edges[a as usize].twin = b;
            self.edges[b as usize].twin = a;
        }
        second
    }

    fn split_side(&mut self, edge: u32, middle: u32) -> u32 {
        let [a, b] = self.source(edge);
        let p = self.nodes[middle as usize].p;
        let along = b - a;
        let t = if along == DVec2::ZERO { 0.0 } else { (p - a).dot(along) / along.length_squared() };
        let foot = self.add_node(a + along * t.clamp(0.0, 1.0), 0);
        let Edge { to, next, .. } = self.edges[edge as usize];
        self.edges[edge as usize].to = middle;
        let back = self.link_rib(middle, foot, edge);
        let second = self.add_edge(middle, to, NONE, back, false);
        self.edges[second as usize].next = next;
        if next != NONE {
            self.edges[next as usize].prev = second;
        }
        for half in [edge, second] {
            self.edges[half as usize].central = true;
        }
        second
    }

    /// The side of the quad that lies on the outline.
    fn source(&self, edge: u32) -> [DVec2; 2] {
        let mut first = edge;
        while self.edges[first as usize].prev != NONE {
            first = self.edges[first as usize].prev;
        }
        [self.from(first).p, self.to(self.last(edge)).p]
    }

    /// The last edge of the quad.
    pub fn last(&self, mut edge: u32) -> u32 {
        while self.edges[edge as usize].next != NONE {
            edge = self.edges[edge as usize].next;
        }
        edge
    }
}
