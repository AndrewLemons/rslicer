use rayon::prelude::*;

use crate::Mesh;

/// Marks a missing triangle or vertex.
pub const NONE: u32 = u32::MAX;

/// Which triangle lies across each edge.
///
/// Edge `e` of a triangle runs from its corner `e` to corner `(e + 1) % 3`. Neighbors traverse a shared edge in opposite
/// directions; triangles wound against each other are not neighbors. Where more than two triangles meet at an edge, they
/// are paired in index order, which keeps solids that merely touch along an edge apart.
#[derive(Clone, Debug)]
pub struct Topology {
    neighbors: Box<[[u32; 3]]>,
    /// Edges of triangles without a neighbor.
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
        // Looking through the edges of both ends is fastest, unless very many meet in one place.
        let looks: usize = edges.starts.windows(2).map(|w| ((w[1] - w[0]) as usize).pow(2)).sum();
        if looks > 100 * edges.edges.len() {
            Self::by_sorting(triangles)
        } else {
            Self::by_looking(edges, triangles)
        }
    }

    /// The same as [`Self::by_looking`], in a time that does not depend on how many edges a vertex has.
    fn by_sorting(triangles: &[[u32; 3]]) -> Self {
        let mut sides: Vec<([u32; 2], bool, u32)> = triangles
            .as_flattened()
            .par_iter()
            .enumerate()
            .filter_map(|(edge, &from)| {
                let to = triangles[edge / 3][(edge % 3 + 1) % 3];
                (from != to).then(|| ([from.min(to), from.max(to)], from > to, edge as u32))
            })
            .collect();
        sides.par_sort_unstable();
        let mut neighbors = vec![[NONE; 3]; triangles.len()].into_boxed_slice();
        let mut open_edges = triangles.len() * 3;
        let mut crowded_edges = 0;
        for same in sides.chunk_by(|a, b| a.0 == b.0) {
            let (there, back) = same.split_at(same.partition_point(|side| !side.1));
            for (&(.., a), &(.., b)) in there.iter().zip(back) {
                neighbors.as_flattened_mut()[a as usize] = b / 3;
                neighbors.as_flattened_mut()[b as usize] = a / 3;
                open_edges -= 2;
            }
            if same.len() > 2 {
                crowded_edges += same.len();
            }
        }
        // An edge from a vertex to itself counts twice in the search.
        let loops =
            |t: &[u32; 3]| (0..3).filter(|&e| t[e] == t[(e + 1) % 3]).map(|e| t[e]).collect::<Vec<_>>();
        let mut own: Vec<u32> = triangles.iter().flat_map(loops).collect();
        own.sort_unstable();
        crowded_edges += own.chunk_by(|a, b| a == b).filter(|c| c.len() > 1).map(<[u32]>::len).sum::<usize>();
        Self { neighbors, open_edges, crowded_edges }
    }

    fn by_looking(edges: &VertexEdges, triangles: &[[u32; 3]]) -> Self {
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

    /// [`neighbors`](Self::neighbors) without a copy.
    pub(crate) fn into_neighbors(self) -> Vec<[u32; 3]> {
        self.neighbors.into_vec()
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_ways_to_find_neighbors_agree() {
        let mut seed = 1u64;
        let mut random = |below: u64| {
            seed = seed.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(0x1405_7b7e_f767_814f);
            ((seed >> 33) % below) as u32
        };
        for round in 0..200 {
            let vertices = 3 + round % 20;
            let count = 1 + random(60);
            let triangles: Vec<[u32; 3]> = (0..count).map(|_| [0; 3].map(|_| random(vertices))).collect();
            let edges = VertexEdges::new(vertices as usize, &triangles);
            let (a, b) = (Topology::by_looking(&edges, &triangles), Topology::by_sorting(&triangles));
            assert_eq!(a.neighbors, b.neighbors);
            assert_eq!((a.open_edges, a.crowded_edges), (b.open_edges, b.crowded_edges));
        }
    }

    #[test]
    fn a_vertex_can_have_a_million_edges() {
        let count = 1 << 20;
        let triangles: Vec<[u32; 3]> = (1..count).map(|i| [0, i, i + 1]).collect();
        assert_eq!(Topology::of(count as usize + 1, &triangles).open_edges, count as usize + 1);
    }
}
