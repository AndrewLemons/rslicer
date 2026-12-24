use std::ops::ControlFlow;

use glam::{DVec3, Vec3};

use crate::{
    Aabb,
    bvh::{Bvh, just_above_square},
};

/// A borrowed indexed triangle mesh.
#[derive(Clone, Copy, Debug)]
pub struct Mesh<'a> {
    pub vertices: &'a [Vec3],
    pub triangles: &'a [[u32; 3]],
}

/// A static index over the triangles of a mesh. It does not keep the mesh: pass the same one to every query.
// Orca: AABBTreeIndirect.hpp
#[derive(Clone, Debug)]
pub struct TriangleTree {
    bvh: Bvh<Aabb<Vec3>>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RayHit {
    pub triangle: usize,
    /// Distance along the ray in multiples of its direction vector.
    pub t: f64,
    /// Barycentric weights of the second and third corner.
    pub uv: [f64; 2],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NearestTriangle {
    pub triangle: usize,
    pub point: DVec3,
    pub distance: f64,
}

impl Mesh<'_> {
    #[inline]
    pub fn corners(&self, triangle: usize) -> [DVec3; 3] {
        self.triangles[triangle].map(|i| self.vertices[i as usize].as_dvec3())
    }

    fn triangle_bounds(&self, triangle: usize) -> Aabb<Vec3> {
        self.triangles[triangle].iter().map(|&i| self.vertices[i as usize]).collect()
    }
}

impl TriangleTree {
    pub fn new(mesh: Mesh<'_>) -> Self {
        let bounds: Vec<_> = (0..mesh.triangles.len()).map(|i| mesh.triangle_bounds(i)).collect();
        Self { bvh: Bvh::build(&bounds) }
    }

    pub fn bounds(&self) -> Aabb<Vec3> {
        self.bvh.volume()
    }

    /// The first triangle hit at `t >= 0`, from either side.
    pub fn cast_ray(&self, mesh: Mesh<'_>, origin: DVec3, direction: DVec3) -> Option<RayHit> {
        let inverse = direction.recip();
        let mut best: Option<RayHit> = None;
        self.bvh.descend(
            f64::INFINITY,
            |b| ray_enters(b, origin, inverse).unwrap_or(f64::INFINITY),
            |slot, limit| {
                let triangle = self.bvh.item(slot) as usize;
                match ray_triangle(mesh.corners(triangle), origin, direction) {
                    Some((t, uv)) if t < limit => {
                        best = Some(RayHit { triangle, t, uv });
                        t
                    }
                    _ => limit,
                }
            },
        );
        best
    }

    /// All hits at `t >= 0` in order. A ray through a shared edge reports both triangles.
    pub fn cast_ray_all(&self, mesh: Mesh<'_>, origin: DVec3, direction: DVec3) -> Vec<RayHit> {
        let inverse = direction.recip();
        let mut hits = Vec::new();
        let _ = self.bvh.visit(
            |b| ray_enters(b, origin, inverse).is_some(),
            |slot| {
                let triangle = self.bvh.item(slot) as usize;
                hits.extend(ray_triangle(mesh.corners(triangle), origin, direction).map(|(t, uv)| RayHit {
                    triangle,
                    t,
                    uv,
                }));
                ControlFlow::Continue(())
            },
        );
        hits.sort_unstable_by(|a, b| a.t.total_cmp(&b.t).then(a.triangle.cmp(&b.triangle)));
        hits
    }

    pub fn nearest(&self, mesh: Mesh<'_>, p: DVec3) -> Option<NearestTriangle> {
        self.nearest_within(mesh, p, f64::INFINITY)
    }

    /// The nearest point of the surface no farther than `max_distance`.
    pub fn nearest_within(&self, mesh: Mesh<'_>, p: DVec3, max_distance: f64) -> Option<NearestTriangle> {
        let mut best = None;
        self.bvh.descend(
            just_above_square(max_distance),
            |b| p.distance_squared(p.clamp(b.min.as_dvec3(), b.max.as_dvec3())),
            |slot, limit| {
                let triangle = self.bvh.item(slot) as usize;
                let point = closest_on_triangle(mesh.corners(triangle), p);
                let distance_sq = p.distance_squared(point);
                if distance_sq < limit {
                    best = Some(NearestTriangle { triangle, point, distance: distance_sq.sqrt() });
                    distance_sq
                } else {
                    limit
                }
            },
        );
        best
    }

    /// Calls `visit` with each triangle whose bounds touch `bounds`, until it breaks.
    pub fn visit_in_box(
        &self,
        mesh: Mesh<'_>,
        bounds: &Aabb<Vec3>,
        mut visit: impl FnMut(usize) -> ControlFlow<()>,
    ) -> ControlFlow<()> {
        self.bvh.visit(
            |b| b.intersects(bounds),
            |slot| {
                let triangle = self.bvh.item(slot) as usize;
                if mesh.triangle_bounds(triangle).intersects(bounds) {
                    visit(triangle)
                } else {
                    ControlFlow::Continue(())
                }
            },
        )
    }
}

/// Where a ray enters a box, if it does at `t >= 0`.
#[inline]
fn ray_enters(b: &Aabb<Vec3>, origin: DVec3, inverse: DVec3) -> Option<f64> {
    let (mut enter, mut exit) = (0.0f64, f64::INFINITY);
    for axis in 0..3 {
        if inverse[axis].is_infinite() {
            // Parallel to the slab, where the products below could be NaN.
            if origin[axis] < f64::from(b.min[axis]) || origin[axis] > f64::from(b.max[axis]) {
                return None;
            }
            continue;
        }
        let near = (f64::from(b.min[axis]) - origin[axis]) * inverse[axis];
        let far = (f64::from(b.max[axis]) - origin[axis]) * inverse[axis];
        enter = enter.max(near.min(far));
        exit = exit.min(near.max(far));
    }
    // Slack so that rounding never loses a triangle lying in a face of its box.
    (enter <= exit * (1.0 + 1e-12)).then_some(enter)
}

/// Möller-Trumbore, both sides, borders included.
fn ray_triangle([a, b, c]: [DVec3; 3], origin: DVec3, direction: DVec3) -> Option<(f64, [f64; 2])> {
    const SLACK: f64 = 1e-12;
    let (ab, ac) = (b - a, c - a);
    let p = direction.cross(ac);
    let determinant = ab.dot(p);
    if determinant == 0.0 {
        return None;
    }
    let from_a = origin - a;
    let u = from_a.dot(p) / determinant;
    let q = from_a.cross(ab);
    let v = direction.dot(q) / determinant;
    let t = ac.dot(q) / determinant;
    (u >= -SLACK && v >= -SLACK && u + v <= 1.0 + SLACK && t >= 0.0).then_some((t, [u, v]))
}

/// Nearest point of a triangle by Voronoi region (Ericson, Real-Time Collision Detection, 5.1.5).
fn closest_on_triangle([a, b, c]: [DVec3; 3], p: DVec3) -> DVec3 {
    let (ab, ac) = (b - a, c - a);
    let ap = p - a;
    let (d1, d2) = (ab.dot(ap), ac.dot(ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return a;
    }
    let bp = p - b;
    let (d3, d4) = (ab.dot(bp), ac.dot(bp));
    if d3 >= 0.0 && d4 <= d3 {
        return b;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        return a + ab * (d1 / (d1 - d3));
    }
    let cp = p - c;
    let (d5, d6) = (ab.dot(cp), ac.dot(cp));
    if d6 >= 0.0 && d5 <= d6 {
        return c;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        return a + ac * (d2 / (d2 - d6));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && d4 >= d3 && d5 >= d6 {
        return b + (c - b) * ((d4 - d3) / ((d4 - d3) + (d5 - d6)));
    }
    let scale = 1.0 / (va + vb + vc);
    a + ab * (vb * scale) + ac * (vc * scale)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sphere of quads split into triangles.
    fn sphere(n: u32) -> (Vec<Vec3>, Vec<[u32; 3]>) {
        let mut vertices = Vec::new();
        let mut triangles = Vec::new();
        for i in 0..=n {
            let polar = std::f32::consts::PI * i as f32 / n as f32;
            for j in 0..n {
                let around = std::f32::consts::TAU * j as f32 / n as f32;
                vertices.push(
                    10.0 * Vec3::new(polar.sin() * around.cos(), polar.sin() * around.sin(), polar.cos()),
                );
                if i < n {
                    let (k, right) = (i * n + j, i * n + (j + 1) % n);
                    triangles.push([k, k + n, right]);
                    triangles.push([right, k + n, right + n]);
                }
            }
        }
        (vertices, triangles)
    }

    // Orca: test_aabbindirect.cpp "Building a tree over a box, ray caster and closest query".
    #[test]
    fn box_queries() {
        let vertices: Vec<Vec3> =
            (0..8).map(|i| Vec3::new((i & 1) as f32, (i >> 1 & 1) as f32, (i >> 2) as f32)).collect();
        let triangles = [
            [0, 2, 1],
            [1, 2, 3],
            [4, 5, 6],
            [5, 7, 6],
            [0, 1, 4],
            [1, 5, 4],
            [2, 6, 3],
            [3, 6, 7],
            [0, 4, 2],
            [2, 4, 6],
            [1, 3, 5],
            [3, 7, 5],
        ];
        let mesh = Mesh { vertices: &vertices, triangles: &triangles };
        let tree = TriangleTree::new(mesh);
        assert_eq!(tree.bounds().max, Vec3::ONE);
        let hit = tree.cast_ray(mesh, DVec3::new(0.5, 0.4, -5.0), DVec3::Z).unwrap();
        assert_eq!((hit.t, mesh.corners(hit.triangle).map(|c| c.z)), (5.0, [0.0; 3]));
        assert_eq!(tree.cast_ray_all(mesh, DVec3::new(0.3, 0.5, -5.0), DVec3::Z).len(), 2);
        assert_eq!(tree.cast_ray(mesh, DVec3::new(1.5, 0.5, -5.0), DVec3::Z), None);
        assert_eq!(tree.cast_ray(mesh, DVec3::new(0.5, 0.5, 5.0), DVec3::Z), None);
        let near = tree.nearest(mesh, DVec3::new(0.3, 0.5, -5.0)).unwrap();
        assert_eq!((near.point, near.distance), (DVec3::new(0.3, 0.5, 0.0), 5.0));
        assert_eq!(tree.nearest_within(mesh, DVec3::new(0.3, 0.5, -5.0), 4.9), None);
    }

    #[test]
    fn matches_brute_force_on_a_sphere() {
        let (vertices, triangles) = sphere(24);
        let mesh = Mesh { vertices: &vertices, triangles: &triangles };
        let tree = TriangleTree::new(mesh);
        for i in 0..200 {
            let k = f64::from(i);
            let origin = DVec3::new((k * 0.7).sin(), (k * 1.3).cos(), (k * 0.31).sin()) * (k * 0.1);
            let direction = DVec3::new((k * 2.1).cos(), (k * 0.9).sin(), (k * 1.7).cos());
            let hits = triangles.iter().enumerate();
            let brute = hits
                .filter_map(|(t, _)| ray_triangle(mesh.corners(t), origin, direction).map(|(t, _)| t))
                .fold(f64::INFINITY, f64::min);
            assert_eq!(tree.cast_ray(mesh, origin, direction).map_or(f64::INFINITY, |h| h.t), brute);
            let brute = (0..triangles.len())
                .map(|t| closest_on_triangle(mesh.corners(t), origin).distance_squared(origin))
                .fold(f64::INFINITY, f64::min);
            assert_eq!(tree.nearest(mesh, origin).unwrap().distance, brute.sqrt());
        }
        let mut count = 0;
        let _ = tree.visit_in_box(mesh, &Aabb::new(Vec3::ZERO, Vec3::splat(20.0)), |_| {
            count += 1;
            ControlFlow::Continue(())
        });
        assert!(count > triangles.len() / 9 && count < triangles.len() / 4);
    }
}
