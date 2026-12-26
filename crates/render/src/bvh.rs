use glam::Vec3;
use rayon::prelude::*;

use crate::Aabb;

/// A half-line. `direction` need not be normalized; hit distances are in its units.
#[derive(Clone, Copy, Debug)]
pub struct Ray {
    pub origin: Vec3,
    pub direction: Vec3,
}

impl Ray {
    pub fn at(&self, t: f32) -> Vec3 {
        self.origin + self.direction * t
    }

    /// Where the ray crosses the plane through `point`, unless it is nearly parallel.
    pub fn plane(&self, point: Vec3, normal: Vec3) -> Option<Vec3> {
        let along = self.direction.dot(normal);
        (along.abs() > 1e-6).then(|| self.at((point - self.origin).dot(normal) / along))
    }

    /// Entry distance into `bounds`, clamped to the origin.
    pub fn enters(&self, bounds: &Aabb) -> Option<f32> {
        // Nudged off zero, or an origin exactly on a face would give 0 × ∞.
        let inverse = self.direction.map(|d| if d.abs() < 1e-20 { 1e20 } else { d.recip() });
        let a = (bounds.min - self.origin) * inverse;
        let b = (bounds.max - self.origin) * inverse;
        let near = a.min(b).max_element().max(0.0);
        (near <= a.max(b).min_element()).then_some(near)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    pub t: f32,
    pub triangle: u32,
}

#[derive(Default)]
struct Node {
    min: [f32; 3],
    /// Leaf: first entry in `order`. Branch: index of the right child; the left child follows its parent.
    start: u32,
    max: [f32; 3],
    /// Triangles in a leaf, 0 for a branch.
    count: u32,
}

/// Bounding volume hierarchy for picking. It stores no geometry: pass the same mesh to [`Bvh::cast`] as to [`Bvh::build`].
pub struct Bvh {
    nodes: Box<[Node]>,
    order: Box<[u32]>,
}

/// Triangles in a leaf at most. Trees of large meshes would take as much memory as the mesh with fewer.
const LEAF: usize = 8;
const LARGE_LEAF: usize = 32;
const LARGE: usize = 1 << 20;
/// Parts with fewer triangles are not split in parallel.
const SERIAL: usize = 1 << 14;

/// A triangle while the tree is built. Its center is on a grid over the mesh, which is precise enough to split by.
#[derive(Clone, Copy, Default)]
struct Entry {
    triangle: u32,
    center: [u16; 3],
}

impl Bvh {
    pub fn build(vertices: &[Vec3], triangles: &[[u32; 3]]) -> Self {
        if triangles.is_empty() {
            return Self { nodes: Box::default(), order: Box::default() };
        }
        let whole = Aabb::from_points(vertices.iter().copied());
        // Of the sum of three corners.
        let scale =
            Vec3::splat(f32::from(u16::MAX)) / (whole.size() * 3.0).max(Vec3::splat(f32::MIN_POSITIVE));
        let mut entries: Vec<Entry> = triangles
            .par_iter()
            .enumerate()
            .map(|(i, t)| {
                let sum: Vec3 = t.iter().map(|&v| vertices[v as usize] - whole.min).sum();
                Entry { triangle: i as u32, center: (sum * scale).to_array().map(|c| c as u16) }
            })
            .collect();
        let leaf = if triangles.len() > LARGE { LARGE_LEAF } else { LEAF };
        let mut nodes = Vec::new();
        nodes.resize_with(count_nodes(entries.len(), leaf).0, Node::default);
        Builder { vertices, triangles, leaf, step: whole.size().into() }.split(
            &mut entries,
            0,
            &mut nodes,
            0,
        );
        Self { nodes: nodes.into(), order: entries.iter().map(|e| e.triangle).collect() }
    }

    /// The nearest triangle along `ray`, both sides.
    pub fn cast(&self, vertices: &[Vec3], triangles: &[[u32; 3]], ray: &Ray) -> Option<Hit> {
        let mut best: Option<Hit> = None;
        let mut stack = vec![0u32];
        while let Some(index) = stack.pop() {
            let Some(node) = self.nodes.get(index as usize) else { continue };
            let bounds = Aabb::new(node.min.into(), node.max.into());
            if ray.enters(&bounds).is_none_or(|t| best.is_some_and(|b| t > b.t)) {
                continue;
            }
            if node.count == 0 {
                stack.push(node.start);
                stack.push(index + 1);
                continue;
            }
            for &triangle in &self.order[node.start as usize..(node.start + node.count) as usize] {
                let corners = triangles[triangle as usize].map(|i| vertices[i as usize]);
                if let Some(t) = intersect(ray, corners).filter(|t| best.is_none_or(|b| *t < b.t)) {
                    best = Some(Hit { t, triangle });
                }
            }
        }
        best
    }

    pub fn memory(&self) -> usize {
        std::mem::size_of_val(&*self.nodes) + std::mem::size_of_val(&*self.order)
    }
}

/// Nodes of a tree with this many triangles, and with one more.
fn count_nodes(triangles: usize, leaf: usize) -> (usize, usize) {
    if triangles < leaf {
        return (1, 1);
    }
    // Parts of the same depth have at most two sizes, one apart.
    let (half, more) = count_nodes(triangles / 2, leaf);
    let (even, odd) = (1 + 2 * half, 1 + half + more);
    let (this, next) = if triangles.is_multiple_of(2) { (even, odd) } else { (odd, 1 + 2 * more) };
    (if triangles == leaf { 1 } else { this }, next)
}

struct Builder<'a> {
    vertices: &'a [Vec3],
    triangles: &'a [[u32; 3]],
    leaf: usize,
    /// Of the grid of centers, up to a factor.
    step: [f32; 3],
}

impl Builder<'_> {
    /// Fills `nodes`, which start at number `index` of the tree, with those of `entries`, which start at `offset`.
    fn split(&self, entries: &mut [Entry], offset: u32, nodes: &mut [Node], index: u32) {
        let Some((node, below)) = nodes.split_first_mut() else { return };
        let count = entries.len();
        if count <= self.leaf {
            let corners = entries.iter().flat_map(|e| self.triangles[e.triangle as usize]);
            let bounds = Aabb::from_points(corners.map(|i| self.vertices[i as usize]));
            *node =
                Node { min: bounds.min.into(), start: offset, max: bounds.max.into(), count: count as u32 };
            return;
        }
        let (mut low, mut high) = ([u16::MAX; 3], [0; 3]);
        for e in &*entries {
            for axis in 0..3 {
                low[axis] = low[axis].min(e.center[axis]);
                high[axis] = high[axis].max(e.center[axis]);
            }
        }
        let spread = |axis: usize| f32::from(high[axis] - low[axis]) * self.step[axis];
        let axis = (1..3).fold(0, |best, axis| if spread(axis) > spread(best) { axis } else { best });
        // A median split needs no cost model, always terminates, and is plenty for a few rays per frame.
        let middle = count / 2;
        entries.select_nth_unstable_by_key(middle, |e| e.center[axis]);
        let (left, right) = entries.split_at_mut(middle);
        let left_nodes = count_nodes(middle, self.leaf).0;
        let (nodes_left, nodes_right) = below.split_at_mut(left_nodes);
        let right_index = index + 1 + left_nodes as u32;
        let mut go_left = || self.split(left, offset, nodes_left, index + 1);
        let mut go_right = || self.split(right, offset + middle as u32, nodes_right, right_index);
        if count > SERIAL {
            rayon::join(go_left, go_right);
        } else {
            go_left();
            go_right();
        }
        // The left child is next, the other one comes after everything below that.
        let (left, right) = (&below[0], &below[left_nodes]);
        *node = Node {
            min: Vec3::from(left.min).min(right.min.into()).into(),
            start: right_index,
            max: Vec3::from(left.max).max(right.max.into()).into(),
            count: 0,
        };
    }
}

/// Möller–Trumbore.
fn intersect(ray: &Ray, [a, b, c]: [Vec3; 3]) -> Option<f32> {
    let (ab, ac) = (b - a, c - a);
    let p = ray.direction.cross(ac);
    let det = ab.dot(p);
    if det.abs() < 1e-12 {
        return None;
    }
    let s = (ray.origin - a) / det;
    let u = s.dot(p);
    let q = s.cross(ab);
    let v = ray.direction.dot(q);
    let t = ac.dot(q);
    (u >= 0.0 && v >= 0.0 && u + v <= 1.0 && t > 0.0).then_some(t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::vec3;

    #[test]
    fn matches_brute_force() {
        // A bumpy grid with enough triangles for several levels.
        let n = 24u32;
        let vertices: Vec<Vec3> = (0..n * n)
            .map(|i| {
                let (x, y) = ((i % n) as f32, (i / n) as f32);
                vec3(x, y, (x * 0.9).sin() * (y * 0.7).cos() * 2.0)
            })
            .collect();
        let triangles: Vec<[u32; 3]> = (0..(n - 1) * (n - 1))
            .flat_map(|i| {
                let a = i / (n - 1) * n + i % (n - 1);
                [[a, a + 1, a + n], [a + 1, a + n + 1, a + n]]
            })
            .collect();
        let bvh = Bvh::build(&vertices, &triangles);
        let mut hits = 0;
        for i in 0..400 {
            let f = i as f32;
            let origin = vec3((f * 0.37) % 23.0, (f * 0.73) % 23.0, 10.0);
            let ray = Ray { origin, direction: vec3((f * 1.3).sin() * 0.6, (f * 2.1).cos() * 0.6, -1.0) };
            let brute = triangles
                .iter()
                .filter_map(|t| intersect(&ray, t.map(|i| vertices[i as usize])))
                .min_by(f32::total_cmp);
            assert_eq!(bvh.cast(&vertices, &triangles, &ray).map(|h| h.t), brute);
            hits += usize::from(brute.is_some());
        }
        assert!(hits > 100);
    }

    #[test]
    fn large_trees_find_the_same() {
        // A wavy sheet of over a million triangles, larger leaves and split in parallel.
        let n = 800u32;
        let height = |x: f32, y: f32| (x * 0.05).sin() * (y * 0.07).cos() * 5.0;
        let vertices: Vec<Vec3> = (0..n * n)
            .map(|i| ((i % n) as f32, (i / n) as f32))
            .map(|(x, y)| vec3(x, y, height(x, y)))
            .collect();
        let triangles: Vec<[u32; 3]> = (0..(n - 1) * (n - 1))
            .flat_map(|i| {
                let a = i / (n - 1) * n + i % (n - 1);
                [[a, a + 1, a + n], [a + 1, a + n + 1, a + n]]
            })
            .collect();
        assert!(triangles.len() > LARGE);
        let bvh = Bvh::build(&vertices, &triangles);
        assert!(bvh.memory() < triangles.len() * 8, "{} bytes", bvh.memory());
        for i in 0..500 {
            let at = vec3((i as f32 * 37.13) % 798.0, (i as f32 * 91.7) % 798.0, 20.0);
            let hit = bvh.cast(&vertices, &triangles, &Ray { origin: at, direction: Vec3::NEG_Z });
            let hit = hit.expect("the sheet is everywhere");
            assert!((20.0 - hit.t - height(at.x, at.y)).abs() < 0.05);
            let corners = triangles[hit.triangle as usize].map(|v| vertices[v as usize]);
            assert!(corners.iter().all(|c| (*c - at).truncate().length() < 1.5));
        }
    }

    #[test]
    fn nodes_are_counted_right() {
        fn slow(n: usize, leaf: usize) -> usize {
            if n <= leaf { 1 } else { 1 + slow(n / 2, leaf) + slow(n - n / 2, leaf) }
        }
        for leaf in [8, 32] {
            (1..2000).for_each(|n| assert_eq!(count_nodes(n, leaf), (slow(n, leaf), slow(n + 1, leaf))));
        }
    }

    #[test]
    fn empty_mesh_is_never_hit() {
        let ray = Ray { origin: Vec3::ZERO, direction: Vec3::Z };
        assert_eq!(Bvh::build(&[], &[]).cast(&[], &[], &ray), None);
    }
}
