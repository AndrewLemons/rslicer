use std::fmt;

use rslicer_primitives::Point;
use rslicer_primitives::glam::DVec2;

use crate::beach::NONE;
use crate::circle::TOLERANCE;
use crate::site::{SiteRecord, SiteRef};

macro_rules! id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        #[repr(transparent)]
        pub struct $name(pub(crate) u32);

        impl $name {
            /// The id as an index, for arrays kept beside the diagram.
            #[inline]
            pub const fn index(self) -> usize {
                self.0 as usize
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}({})", stringify!($name), self.0)
            }
        }
    };
}

id! {
    /// A half-edge. The two halves of an edge have consecutive ids.
    EdgeId
}
id! {
    /// A Voronoi vertex.
    VertexId
}
id! {
    /// The cell of one site.
    CellId
}

impl EdgeId {
    /// The other half: same curve, opposite direction, in the neighbouring cell.
    #[inline]
    pub const fn twin(self) -> Self {
        Self(self.0 ^ 1)
    }

    /// The same edge regardless of direction, numbered densely from zero.
    #[inline]
    pub const fn undirected(self) -> usize {
        self.0 as usize / 2
    }
}

/// The input that owns a cell. Numbers index the points or segments given to the builder.
///
/// Inputs that share a position share a cell. It is attributed to a point if there is one, then to a segment start, then to
/// a segment end, and among equals to the one with the lowest index.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    Point(usize),
    SegmentStart(usize),
    SegmentEnd(usize),
    /// The open interior of a segment.
    Segment(usize),
}

impl Source {
    const INDEX_BITS: u32 = 30;

    pub(crate) fn pack(self) -> u32 {
        let (kind, index) = match self {
            Self::Point(i) => (0, i),
            Self::SegmentStart(i) => (1, i),
            Self::SegmentEnd(i) => (2, i),
            Self::Segment(i) => (3, i),
        };
        kind << Self::INDEX_BITS | index as u32
    }

    fn unpack(packed: u32) -> Self {
        let index = (packed & ((1 << Self::INDEX_BITS) - 1)) as usize;
        match packed >> Self::INDEX_BITS {
            0 => Self::Point(index),
            1 => Self::SegmentStart(index),
            2 => Self::SegmentEnd(index),
            _ => Self::Segment(index),
        }
    }

    #[inline]
    pub fn is_segment(self) -> bool {
        matches!(self, Self::Segment(_))
    }
}

const LINEAR: u32 = 1 << 30;
const PRIMARY: u32 = 1 << 31;
const CELL_MASK: u32 = LINEAR - 1;

#[derive(Clone, Copy, Debug)]
struct HalfEdge {
    /// Cell id and flags.
    cell: u32,
    /// Origin; [`NONE`] at infinity.
    origin: u32,
    next: u32,
    prev: u32,
}

#[derive(Clone, Copy, Debug)]
struct Cell {
    source: u32,
    edge: u32,
}

/// A Voronoi diagram of points and segments: which input is nearest, everywhere in the plane.
///
/// A half-edge structure in flat arrays: 32 bytes per edge, 20 per vertex, 8 per cell. Cells lie to the left of their
/// half-edges, so [`next`](Self::next) runs counter-clockwise around a cell. Keep marks and other attributes in your own
/// arrays, indexed by [`EdgeId::index`] and friends.
///
/// A segment gives three cells: one for each end and one for its interior. Edges between a segment and its own end are
/// *secondary* and rarely interesting; the others are *primary*. Edges between a point and a segment are parabolic arcs.
/// Unbounded edges have no vertex at one or both ends; `next` and `prev` connect them across infinity.
#[derive(Clone, Default)]
pub struct Diagram {
    vertices: Vec<DVec2>,
    /// One outgoing half-edge for each vertex.
    vertex_edges: Vec<u32>,
    edges: Vec<HalfEdge>,
    cells: Vec<Cell>,
}

impl fmt::Debug for Diagram {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Diagram")
            .field("cells", &self.cells.len())
            .field("edges", &(self.edges.len() / 2))
            .field("vertices", &self.vertices.len())
            .finish()
    }
}

impl Diagram {
    #[inline]
    pub fn cell_count(&self) -> usize {
        self.cells.len()
    }

    /// The number of half-edges, twice the number of edges.
    #[inline]
    pub fn edge_count(&self) -> usize {
        self.edges.len()
    }

    #[inline]
    pub fn vertex_count(&self) -> usize {
        self.vertices.len()
    }

    /// All cells, ordered by the position of their site.
    pub fn cells(&self) -> impl ExactSizeIterator<Item = CellId> + DoubleEndedIterator + use<> {
        (0..self.cells.len() as u32).map(CellId)
    }

    /// All half-edges.
    pub fn edges(&self) -> impl ExactSizeIterator<Item = EdgeId> + DoubleEndedIterator + use<> {
        (0..self.edges.len() as u32).map(EdgeId)
    }

    /// One half of every edge.
    pub fn undirected_edges(&self) -> impl ExactSizeIterator<Item = EdgeId> + DoubleEndedIterator + use<> {
        (0..self.edges.len() as u32 / 2).map(|i| EdgeId(2 * i))
    }

    pub fn vertices(&self) -> impl ExactSizeIterator<Item = VertexId> + DoubleEndedIterator + use<> {
        (0..self.vertices.len() as u32).map(VertexId)
    }

    /// Position of a vertex in units.
    #[inline]
    pub fn position(&self, vertex: VertexId) -> DVec2 {
        self.vertices[vertex.index()]
    }

    /// Positions of all vertices in units, indexed by [`VertexId::index`].
    #[inline]
    pub fn positions(&self) -> &[DVec2] {
        &self.vertices
    }

    #[inline]
    fn half(&self, edge: EdgeId) -> &HalfEdge {
        &self.edges[edge.index()]
    }

    /// The next half-edge counter-clockwise around the cell.
    #[inline]
    pub fn next(&self, edge: EdgeId) -> EdgeId {
        EdgeId(self.half(edge).next)
    }

    /// The previous half-edge around the cell.
    #[inline]
    pub fn prev(&self, edge: EdgeId) -> EdgeId {
        EdgeId(self.half(edge).prev)
    }

    /// The next half-edge counter-clockwise around the origin of this one.
    #[inline]
    pub fn rot_next(&self, edge: EdgeId) -> EdgeId {
        self.prev(edge).twin()
    }

    /// The next half-edge clockwise around the origin of this one.
    #[inline]
    pub fn rot_prev(&self, edge: EdgeId) -> EdgeId {
        self.next(edge.twin())
    }

    /// The vertex where the half-edge starts; `None` if it comes from infinity.
    #[inline]
    pub fn origin(&self, edge: EdgeId) -> Option<VertexId> {
        let origin = self.half(edge).origin;
        (origin != NONE).then_some(VertexId(origin))
    }

    /// The vertex where the half-edge ends; `None` if it leads to infinity.
    #[inline]
    pub fn target(&self, edge: EdgeId) -> Option<VertexId> {
        self.origin(edge.twin())
    }

    /// Both end positions of a bounded edge.
    #[inline]
    pub fn ends(&self, edge: EdgeId) -> Option<[DVec2; 2]> {
        Some([self.position(self.origin(edge)?), self.position(self.target(edge)?)])
    }

    #[inline]
    pub fn is_finite(&self, edge: EdgeId) -> bool {
        self.origin(edge).is_some() && self.target(edge).is_some()
    }

    /// The cell on the left of the half-edge.
    #[inline]
    pub fn cell(&self, edge: EdgeId) -> CellId {
        CellId(self.half(edge).cell & CELL_MASK)
    }

    /// False for edges between a segment and its own end.
    #[inline]
    pub fn is_primary(&self, edge: EdgeId) -> bool {
        self.half(edge).cell & PRIMARY != 0
    }

    /// True for parabolic arcs, whose focus is the point site and whose directrix is the segment.
    #[inline]
    pub fn is_curved(&self, edge: EdgeId) -> bool {
        self.half(edge).cell & LINEAR == 0
    }

    /// The input that owns the cell.
    #[inline]
    pub fn source(&self, cell: CellId) -> Source {
        Source::unpack(self.cells[cell.index()].source)
    }

    /// The input nearest to the points just left of the half-edge.
    #[inline]
    pub fn edge_source(&self, edge: EdgeId) -> Source {
        self.source(self.cell(edge))
    }

    /// Some half-edge of the cell; `None` for the only cell of a diagram with a single site.
    #[inline]
    pub fn cell_edge(&self, cell: CellId) -> Option<EdgeId> {
        let edge = self.cells[cell.index()].edge;
        (edge != NONE).then_some(EdgeId(edge))
    }

    /// Some half-edge that starts at the vertex.
    #[inline]
    pub fn vertex_edge(&self, vertex: VertexId) -> EdgeId {
        EdgeId(self.vertex_edges[vertex.index()])
    }

    /// The boundary of a cell, counter-clockwise.
    pub fn cell_edges(&self, cell: CellId) -> impl Iterator<Item = EdgeId> + '_ {
        cycle(self.cell_edge(cell), |e| self.next(e))
    }

    /// The half-edges that start at a vertex, counter-clockwise.
    pub fn vertex_edges(&self, vertex: VertexId) -> impl Iterator<Item = EdgeId> + '_ {
        cycle(Some(self.vertex_edge(vertex)), |e| self.rot_next(e))
    }

    /// The part of a segment's cell on the left of the segment, seen from `from` towards `to`: the edges from the one that
    /// starts in `to` through the one that ends in `from`, connected by [`next`](Self::next).
    ///
    /// `None` if the cell has no vertex at one of the ends: where no other segment is attached, or the only one continues
    /// in a straight line.
    // Orca: Geometry/VoronoiUtils.cpp::compute_segment_cell_range
    pub fn segment_side(&self, cell: CellId, from: Point, to: Point) -> Option<(EdgeId, EdgeId)> {
        let at = |v: Option<VertexId>, p: Point| v.is_some_and(|v| self.position(v) == p.as_f64());
        let first = self.cell_edges(cell).find(|&e| at(self.origin(e), to))?;
        let last = cycle(Some(first), |e| self.next(e)).find(|&e| at(self.target(e), from))?;
        Some((first, last))
    }

    /// Bytes held on the heap.
    pub fn memory(&self) -> usize {
        self.vertices.capacity() * size_of::<DVec2>()
            + self.vertex_edges.capacity() * size_of::<u32>()
            + self.edges.capacity() * size_of::<HalfEdge>()
            + self.cells.capacity() * size_of::<Cell>()
    }
}

fn cycle(first: Option<EdgeId>, step: impl Fn(EdgeId) -> EdgeId) -> impl Iterator<Item = EdgeId> {
    std::iter::successors(first, move |&e| Some(step(e)).filter(|&e| Some(e) != first))
}

/// Builds a [`Diagram`] from the events of the sweep.
#[derive(Default)]
pub struct Assembler {
    diagram: Diagram,
}

impl Assembler {
    pub fn new(sites: &[SiteRecord]) -> Self {
        let mut diagram = Diagram::default();
        diagram.cells.extend(sites.iter().map(|s| Cell { source: s.source, edge: NONE }));
        // A planar graph with n faces has at most 3n edges and 2n vertices.
        diagram.edges.reserve(sites.len() * 6);
        diagram.vertices.reserve(sites.len() * 2);
        Self { diagram }
    }

    /// Adds an edge without ends between two cells. The returned half belongs to `left`, its twin to `right`.
    pub fn add_bisector(&mut self, sites: &[SiteRecord], left: SiteRef, right: SiteRef) -> u32 {
        let (l, r) = (&sites[left.index() as usize], &sites[right.index() as usize]);
        let touch = |s: &SiteRecord, p: &SiteRecord| s.start == p.start || s.end == p.start;
        let flags = match (l.is_segment(), r.is_segment()) {
            (true, false) if touch(l, r) => LINEAR,
            (false, true) if touch(r, l) => LINEAR,
            (a, b) if a != b => PRIMARY,
            _ => PRIMARY | LINEAR,
        };
        let half = |s: SiteRef| HalfEdge { cell: s.index() | flags, origin: NONE, next: NONE, prev: NONE };
        let id = self.diagram.edges.len() as u32;
        self.diagram.edges.extend([half(left), half(right)]);
        id
    }

    /// Ends the edges `e12` and `e23` in a new vertex, where an edge between cells 1 and 3 begins.
    pub fn join(
        &mut self,
        sites: &[SiteRecord],
        s1: SiteRef,
        s3: SiteRef,
        center: DVec2,
        e12: u32,
        e23: u32,
    ) -> u32 {
        let vertex = self.diagram.vertices.len() as u32;
        self.diagram.vertices.push(center);
        let e13 = self.add_bisector(sites, s1, s3);
        for e in [e12, e23, e13 ^ 1] {
            self.diagram.edges[e as usize].origin = vertex;
        }
        self.link(e13, e12);
        self.link(e12 ^ 1, e23);
        self.link(e23 ^ 1, e13 ^ 1);
        e13
    }

    fn link(&mut self, before: u32, after: u32) {
        self.diagram.edges[before as usize].next = after;
        self.diagram.edges[after as usize].prev = before;
    }

    pub fn finish(mut self) -> Diagram {
        self.contract_short_edges();
        self.drop_unused_vertices();
        self.close_unbounded_cells();
        let d = &mut self.diagram;
        for (i, e) in d.edges.iter().enumerate() {
            d.cells[(e.cell & CELL_MASK) as usize].edge = i as u32;
        }
        d.vertices.shrink_to_fit();
        d.edges.shrink_to_fit();
        self.diagram
    }

    /// Merges vertices that coincide: where more than three cells meet, the sweep makes several vertices.
    fn contract_short_edges(&mut self) {
        let d = &mut self.diagram;
        let mut removed = false;
        for e in (0..d.edges.len()).step_by(2) {
            let (a, b) = (d.edges[e], d.edges[e + 1]);
            if a.origin == NONE || b.origin == NONE || a.origin == b.origin {
                continue;
            }
            let (p, q) = (d.vertices[a.origin as usize], d.vertices[b.origin as usize]);
            let tolerance = TOLERANCE.max(p.abs().max_element() * 256.0 * f64::EPSILON) * 4.0;
            let twin = e as u32 + 1;
            // A cell needs two edges, and a dead end cannot be spliced out.
            let needed = a.next == a.prev || b.next == b.prev || a.next == twin || a.prev == twin;
            if needed || (p - q).abs().max_element() > tolerance {
                continue;
            }
            // Vertices at the ends of segments stay exactly there.
            if q == q.round() {
                d.vertices[a.origin as usize] = q;
            }
            let mut spoke = b.prev ^ 1;
            while spoke != twin {
                d.edges[spoke as usize].origin = a.origin;
                spoke = d.edges[spoke as usize].prev ^ 1;
            }
            for half in [a, b] {
                d.edges[half.prev as usize].next = half.next;
                d.edges[half.next as usize].prev = half.prev;
            }
            d.edges[e].cell = NONE;
            removed = true;
        }
        if !removed {
            return;
        }

        let mut kept = 0;
        let new_ids: Vec<u32> = d
            .edges
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| if pair[0].cell == NONE { NONE } else { (kept, kept += 1).0 })
            .collect();
        let renamed = |e: u32| if e == NONE { NONE } else { (2 * new_ids[e as usize / 2]) | (e & 1) };
        for (old, &new) in new_ids.iter().enumerate().filter(|(_, new)| **new != NONE) {
            for side in 0..2 {
                let e = d.edges[2 * old + side];
                d.edges[2 * new as usize + side] =
                    HalfEdge { next: renamed(e.next), prev: renamed(e.prev), ..e };
            }
        }
        d.edges.truncate(2 * kept as usize);
    }

    fn drop_unused_vertices(&mut self) {
        let d = &mut self.diagram;
        d.vertex_edges = vec![NONE; d.vertices.len()];
        for (i, e) in d.edges.iter().enumerate().filter(|(_, e)| e.origin != NONE) {
            d.vertex_edges[e.origin as usize] = i as u32;
        }
        let mut kept = 0;
        for old in 0..d.vertices.len() {
            let first = d.vertex_edges[old];
            if first == NONE {
                continue;
            }
            if kept != old {
                d.vertices[kept] = d.vertices[old];
                d.vertex_edges[kept] = first;
                let mut spoke = first;
                loop {
                    d.edges[spoke as usize].origin = kept as u32;
                    spoke = d.edges[spoke as usize].prev ^ 1;
                    if spoke == first {
                        break;
                    }
                }
            }
            kept += 1;
        }
        d.vertices.truncate(kept);
        d.vertex_edges.truncate(kept);
        d.vertex_edges.shrink_to_fit();
    }

    /// Connects the open ends of the boundaries of unbounded cells.
    fn close_unbounded_cells(&mut self) {
        // One chain for each half-edge from infinity: (cell, first, last).
        let mut chains = Vec::new();
        for (i, e) in self.diagram.edges.iter().enumerate().filter(|(_, e)| e.prev == NONE) {
            let mut last = i as u32;
            while self.diagram.edges[last as usize].next != NONE {
                last = self.diagram.edges[last as usize].next;
            }
            chains.push((e.cell & CELL_MASK, i as u32, last));
        }
        chains.sort_unstable();
        // A cell has two chains if it is a strip between two parallel lines.
        for cell in chains.chunk_by(|a, b| a.0 == b.0) {
            for (i, &(_, _, last)) in cell.iter().enumerate() {
                self.link(last, cell[(i + 1) % cell.len()].1);
            }
        }
    }
}
