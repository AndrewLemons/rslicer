use std::f32::consts::TAU;
use std::sync::Arc;

use glam::Vec3;

use crate::engine::{Mesh, Shape};

pub fn shape(shape: Shape) -> Arc<Mesh> {
    match shape {
        Shape::Cube => cube(Vec3::splat(20.0)),
        Shape::Cylinder => lathe(&[(0.0, 0.0), (10.0, 0.0), (10.0, 20.0), (0.0, 20.0)], 96),
        Shape::Cone => lathe(&[(0.0, 0.0), (10.0, 0.0), (0.0, 20.0)], 96),
        Shape::Disc => lathe(&[(0.0, 0.0), (15.0, 0.0), (15.0, 0.4), (0.0, 0.4)], 96),
        Shape::Sphere => {
            let half = |i: usize| (i as f32 / 48.0 - 0.5) * std::f32::consts::PI;
            let mut profile: Vec<_> =
                (0..=48).map(|i| (10.0 * half(i).cos(), 10.0 * half(i).sin())).collect();
            (profile[0].0, profile[48].0) = (0.0, 0.0);
            lathe(&profile, 96)
        }
        Shape::Torus => {
            let ring: Vec<_> = (0..=48)
                .map(|i| (i % 48) as f32 / 48.0 * TAU)
                .map(|a| (12.0 + 4.0 * a.cos(), 4.0 * a.sin()))
                .collect();
            lathe(&ring, 96)
        }
    }
}

pub fn cube(size: Vec3) -> Arc<Mesh> {
    let corner = |i: usize| [i & 1, i >> 1 & 1, i >> 2 & 1];
    let vertices = (0..8)
        .map(|i| {
            let [x, y, z] = corner(i).map(|c| c as f32);
            (Vec3::new(x, y, z) * size).to_array()
        })
        .collect();
    let quads = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
    let triangles = quads.iter().flat_map(|q| [[q[0], q[1], q[2]], [q[0], q[2], q[3]]]).collect();
    Arc::new(Mesh::new(vertices, triangles))
}

/// Revolves a profile of (radius, z), bottom to top with the solid on its left, around Z. Points on the axis become poles.
pub fn lathe(profile: &[(f32, f32)], steps: u32) -> Arc<Mesh> {
    let (mut vertices, mut rows): (Vec<[f32; 3]>, Vec<(u32, bool)>) = (Vec::new(), Vec::new());
    let closed = profile.first() == profile.last();
    for &(r, z) in &profile[..profile.len() - closed as usize] {
        rows.push((vertices.len() as u32, r == 0.0));
        let points = if r == 0.0 { 1 } else { steps };
        vertices.extend((0..points).map(|i| {
            let (s, c) = (i as f32 / steps as f32 * TAU).sin_cos();
            [r * c, r * s, z]
        }));
    }
    let mut triangles = Vec::new();
    for i in 0..profile.len() - 1 {
        let ((a, a_pole), (b, b_pole)) = (rows[i], rows[(i + 1) % rows.len()]);
        for s in 0..steps {
            let t = (s + 1) % steps;
            if !a_pole {
                triangles.push([a + s, a + t, if b_pole { b } else { b + t }]);
            }
            if !b_pole {
                triangles.push([if a_pole { a } else { a + s }, b + t, b + s]);
            }
        }
    }
    Arc::new(Mesh::new(vertices, triangles))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes_are_closed_and_face_outwards() {
        for kind in Shape::ALL {
            let mesh = shape(kind);
            let mut edges = std::collections::HashMap::new();
            for t in mesh.triangles() {
                for i in 0..3 {
                    *edges.entry((t[i], t[(i + 1) % 3])).or_insert(0) += 1;
                }
            }
            assert!(edges.iter().all(|(&(a, b), &n)| n == 1 && edges.contains_key(&(b, a))), "{kind:?}");
            let signed: f32 = (0..mesh.triangles().len())
                .map(|i| {
                    let [a, b, c] = mesh.corners(i);
                    a.dot(b.cross(c)) / 6.0
                })
                .sum();
            assert!(signed > 0.0, "{kind:?} is inside out");
        }
        assert!((shape(Shape::Cube).volume() - 8000.0).abs() < 0.1);
        assert!((shape(Shape::Sphere).volume() - 4188.8).abs() < 30.0);
    }
}
