use rayon::prelude::*;

use crate::Mesh;

/// Marks a missing triangle or vertex.
pub const NONE: u32 = u32::MAX;

/// Which triangle lies across each edge.
///
/// Edge `e` of a triangle runs from its corner `e` to corner `(e + 1) % 3`. Neighbours traverse a shared edge in opposite
/// directions; triangles wound against each other are not neighbours. Where more than two triangles meet at an edge, they
/// are paired in index order, which keeps solids that merely touch along an edge apart.
#[derive(Clone, Debug)]
pub struct Topology {
    neighbors: Box<[[u32; 3]]>,
    /// Edges of triangles without a neighbour.
    pub open_edges: usize,
    /// Edges of triangles that share their edge with more than one other triangle.
    pub crowded_edges: usize,
}

/// Half-edges (`triangle * 3 + edge`) grouped by the vertex they start at.
pub(crate) struct VertexEdges {
    starts: Vec<u32>,
    edges: Vec<u32>,
}

impl VertexEdges {
    pub fn new(vertex_count: usize, triangles: &[[u32; 3]]) -> Self {
        let mut starts = vec![0u32; vertex_count + 1];
        for v in triangles.as_flattened() {
            starts[*v as usize + 1] += 1;
        }
        for i in 0..vertex_count {
            starts[i + 1] += starts[i];
        }
        // Filled from the back, so that `starts` ends up where it began.
        let mut edges = vec![0u32; triangles.len() * 3];
        let mut ends: Vec<u32> = starts[1..].to_vec();
        for (edge, v) in triangles.as_flattened().iter().enumerate().rev() {
            let end = &mut ends[*v as usize];
            *end -= 1;
            edges[*end as usize] = edge as u32;
        }
        Self { starts, edges }
    }

    /// Where the edges of each vertex start, with the total at the end, and the edges.
    pub fn into_parts(self) -> (Vec<u32>, Vec<u32>) {
        (self.starts, self.edges)
    }

    #[inline]
    pub fn of(&self, vertex: u32) -> &[u32] {
        let v = vertex as usize;
        &self.edges[self.starts[v] as usize..self.starts[v + 1] as usize]
    }
}

impl Topology {
    pub fn new(mesh: &Mesh) -> Self {
        Self::of(mesh.vertices().len(), mesh.triangles())
    }

    pub(crate) fn of(vertex_count: usize, triangles: &[[u32; 3]]) -> Self {
        Self::with_edges(&VertexEdges::new(vertex_count, triangles), triangles)
    }

    pub(crate) fn with_edges(edges: &VertexEdges, triangles: &[[u32; 3]]) -> Self {
        let end = |edge: u32| triangles[edge as usize / 3][(edge as usize % 3 + 1) % 3];
        let neighbors: Box<[[u32; 3]]> = (0..triangles.len() as u32)
            .into_par_iter()
            .with_min_len(4096)
            .map(|t| {
                [0, 1, 2].map(|e| {
                    let edge = t * 3 + e;
                    let from = triangles[t as usize][e as usize];
                    let to = end(edge);
                    if from == to {
                        return NONE;
                    }
                    let rank =
                        edges.of(from).iter().take_while(|&&o| o != edge).filter(|&&o| end(o) == to).count();
                    edges.of(to).iter().filter(|&&o| end(o) == from).nth(rank).map_or(NONE, |&o| o / 3)
                })
            })
            .collect();
        let open_edges = neighbors.as_flattened().iter().filter(|&&n| n == NONE).count();
        let crowded_edges = (0..triangles.len() as u32 * 3)
            .into_par_iter()
            .with_min_len(4096)
            .filter(|&edge| {
                let (from, to) = (triangles[edge as usize / 3][edge as usize % 3], end(edge));
                let same = edges.of(from).iter().filter(|&&o| end(o) == to).count();
                same + edges.of(to).iter().filter(|&&o| end(o) == from).count() > 2
            })
            .count();
        Self { neighbors, open_edges, crowded_edges }
    }

    /// The triangles across the three edges of each triangle, or [`NONE`].
    pub fn neighbors(&self) -> &[[u32; 3]] {
        &self.neighbors
    }

    /// Whether every edge joins exactly two triangles of consistent winding.
    pub fn is_manifold(&self) -> bool {
        self.open_edges == 0 && self.crowded_edges == 0
    }

    /// Numbers the bodies connected across edges, in order of their first triangle: the body of each triangle, and how
    /// many bodies there are.
    pub fn bodies(&self) -> (Vec<u32>, usize) {
        let mut body = vec![NONE; self.neighbors.len()];
        let mut count = 0;
        let mut stack = Vec::new();
        for seed in 0..self.neighbors.len() {
            if body[seed] != NONE {
                continue;
            }
            body[seed] = count;
            stack.push(seed as u32);
            while let Some(t) = stack.pop() {
                for n in self.neighbors[t as usize] {
                    if n != NONE && body[n as usize] == NONE {
                        body[n as usize] = count;
                        stack.push(n);
                    }
                }
            }
            count += 1;
        }
        (body, count as usize)
    }
}
