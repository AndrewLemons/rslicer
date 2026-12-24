use glam::Vec3;

use crate::Aabb;

/// A half-line. `direction` need not be normalised; hit distances are in its units.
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

const LEAF: usize = 8;

impl Bvh {
    pub fn build(vertices: &[[f32; 3]], triangles: &[[u32; 3]]) -> Self {
        let centers: Vec<Vec3> = triangles
            .iter()
            .map(|t| t.iter().map(|&i| Vec3::from(vertices[i as usize])).sum::<Vec3>() / 3.0)
            .collect();
        let mut order: Vec<u32> = (0..triangles.len() as u32).collect();
        let mut nodes = Vec::with_capacity(triangles.len() / (LEAF / 2) + 1);
        if !order.is_empty() {
            split(vertices, triangles, &centers, &mut order, 0, &mut nodes);
        }
        Self { nodes: nodes.into(), order: order.into() }
    }

    /// The nearest triangle along `ray`, both sides.
    pub fn cast(&self, vertices: &[[f32; 3]], triangles: &[[u32; 3]], ray: &Ray) -> Option<Hit> {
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
                let corners = triangles[triangle as usize].map(|i| Vec3::from(vertices[i as usize]));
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

fn split(
    vertices: &[[f32; 3]],
    triangles: &[[u32; 3]],
    centers: &[Vec3],
    order: &mut [u32],
    offset: u32,
    nodes: &mut Vec<Node>,
) {
    let bounds = Aabb::from_points(
        order.iter().flat_map(|&t| triangles[t as usize]).map(|i| Vec3::from(vertices[i as usize])),
    );
    let index = nodes.len();
    let (min, max) = (bounds.min.into(), bounds.max.into());
    nodes.push(Node { min, start: offset, max, count: order.len() as u32 });
    if order.len() <= LEAF {
        return;
    }
    let spread = Aabb::from_points(order.iter().map(|&t| centers[t as usize])).size();
    let axis = spread.max_position();
    // A median split needs no cost model, always terminates, and is plenty for a few rays per frame.
    let middle = order.len() / 2;
    order.select_nth_unstable_by(middle, |&a, &b| {
        centers[a as usize][axis].total_cmp(&centers[b as usize][axis])
    });
    let (left, right) = order.split_at_mut(middle);
    split(vertices, triangles, centers, left, offset, nodes);
    nodes[index].start = nodes.len() as u32;
    nodes[index].count = 0;
    split(vertices, triangles, centers, right, offset + middle as u32, nodes);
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
        let vertices: Vec<[f32; 3]> = (0..n * n)
            .map(|i| {
                let (x, y) = ((i % n) as f32, (i / n) as f32);
                [x, y, (x * 0.9).sin() * (y * 0.7).cos() * 2.0]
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
                .filter_map(|t| intersect(&ray, t.map(|i| vertices[i as usize].into())))
                .min_by(f32::total_cmp);
            assert_eq!(bvh.cast(&vertices, &triangles, &ray).map(|h| h.t), brute);
            hits += usize::from(brute.is_some());
        }
        assert!(hits > 100);
    }

    #[test]
    fn empty_mesh_is_never_hit() {
        let ray = Ray { origin: Vec3::ZERO, direction: Vec3::Z };
        assert_eq!(Bvh::build(&[], &[]).cast(&[], &[], &ray), None);
    }
}
