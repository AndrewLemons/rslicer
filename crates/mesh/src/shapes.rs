//! Ready-made solids. Sizes are in millimetres; round shapes take the number of sides of their circles.

use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, PI, TAU};

use rslicer_geometry::glam::{DVec2, Vec3};

use crate::Mesh;
use crate::topology::NONE;

/// Sides of a circle whose corners are at most `angle` radians apart.
pub fn sides(angle: f64) -> usize {
    ((TAU / angle).ceil() as usize).max(3)
}

/// A box from the origin to `(x, y, z)`.
// Orca: TriangleMesh.cpp::its_make_cube
pub fn cuboid(x: f64, y: f64, z: f64) -> Mesh {
    let (x, y, z) = (x as f32, y as f32, z as f32);
    Mesh::from_valid(
        [[x, y, 0.], [x, 0., 0.], [0., 0., 0.], [0., y, 0.], [x, y, z], [0., y, z], [0., 0., z], [x, 0., z]]
            .map(Vec3::from)
            .to_vec(),
        vec![
            [0, 1, 2],
            [0, 2, 3],
            [4, 5, 6],
            [4, 6, 7],
            [0, 4, 7],
            [0, 7, 1],
            [1, 7, 6],
            [1, 6, 2],
            [2, 6, 5],
            [2, 5, 3],
            [4, 0, 3],
            [4, 3, 5],
        ],
    )
}

/// A roof with its ridge along Y, centered on the origin and standing on it.
// Orca: TriangleMesh.cpp::its_make_prism
pub fn prism(width: f64, length: f64, height: f64) -> Mesh {
    let (x, y, z) = (width as f32 / 2.0, length as f32 / 2.0, height as f32);
    Mesh::from_valid(
        [[-x, -y, 0.], [x, -y, 0.], [0., -y, z], [-x, y, 0.], [x, y, 0.], [0., y, z]]
            .map(Vec3::from)
            .to_vec(),
        vec![[0, 1, 2], [4, 3, 5], [1, 4, 2], [2, 4, 5], [0, 2, 5], [0, 5, 3], [3, 4, 1], [3, 1, 0]],
    )
}

/// Four-sided pyramid centered on the origin and standing on it.
pub fn pyramid(base: f64, height: f64) -> Mesh {
    let a = base as f32 / 2.0;
    Mesh::from_valid(
        [[-a, -a, 0.], [a, -a, 0.], [a, a, 0.], [-a, a, 0.], [0., 0., height as f32]]
            .map(Vec3::from)
            .to_vec(),
        vec![[0, 2, 1], [0, 3, 2], [0, 1, 4], [1, 2, 4], [2, 3, 4], [3, 0, 4]],
    )
}

/// Stands on the origin.
pub fn cylinder(radius: f64, height: f64, sides: usize) -> Mesh {
    revolve(&[(0.0, 0.0), (radius, 0.0), (radius, height), (0.0, height)], sides, FRAC_PI_2)
}

/// A cylinder that narrows to half its radius at the top.
// Orca: TriangleMesh.cpp::its_make_frustum
pub fn frustum(radius: f64, height: f64, sides: usize) -> Mesh {
    revolve(&[(0.0, 0.0), (radius, 0.0), (radius * 0.5, height), (0.0, height)], sides, FRAC_PI_2)
}

/// Stands on the origin.
pub fn cone(radius: f64, height: f64, sides: usize) -> Mesh {
    revolve(&[(0.0, 0.0), (radius, 0.0), (0.0, height)], sides, 0.0)
}

/// Two cones joined at their base, centered on the origin and `2 * height` tall: a dowel that fits from both sides.
// Orca: TriangleMesh.cpp::its_make_frustum_dowel
pub fn double_cone(radius: f64, height: f64, sides: usize) -> Mesh {
    revolve(&[(0.0, -height), (radius, 0.0), (0.0, height)], sides, FRAC_PI_4)
}

/// Centered on the origin.
pub fn sphere(radius: f64, sides: usize) -> Mesh {
    let stacks = sides.div_ceil(2).max(2);
    let profile: Vec<_> = (0..=stacks)
        .map(|i| {
            if i == 0 || i == stacks {
                return (0.0, if i == 0 { -radius } else { radius });
            }
            let (sin, cos) = (PI * i as f64 / stacks as f64 - FRAC_PI_2).sin_cos();
            (radius * cos, radius * sin)
        })
        .collect();
    revolve(&profile, sides, 0.0)
}

/// Lies in the XY plane, centered on the origin.
pub fn torus(radius: f64, tube_radius: f64, sides: usize, tube_sides: usize) -> Mesh {
    let (n, m) = (sides.max(3), tube_sides.max(3));
    let mut vertices = Vec::with_capacity(n * m);
    let mut triangles = Vec::with_capacity(2 * n * m);
    for i in 0..n {
        let around = DVec2::from_angle(TAU * i as f64 / n as f64);
        for j in 0..m {
            let tube = DVec2::from_angle(TAU * j as f64 / m as f64) * tube_radius;
            vertices.push((around * (radius + tube.x)).extend(tube.y).as_vec3());
            let index = |i: usize, j: usize| ((i % n) * m + j % m) as u32;
            let [a, b, c, d] = [index(i, j), index(i + 1, j), index(i + 1, j + 1), index(i, j + 1)];
            triangles.extend([[a, b, c], [a, c, d]]);
        }
    }
    Mesh::from_valid(vertices, triangles)
}

/// A flat disc in the XY plane facing up. Not a solid.
pub fn disc(radius: f64, sides: usize) -> Mesh {
    revolve(&[(radius, 0.0), (0.0, 0.0)], sides, 0.0)
}

/// The surface swept by turning a profile of `(radius, z)` points, listed from bottom to top on the outside, about Z.
/// Points with radius 0 become a single vertex. The first corner is at angle `phase`.
pub fn revolve(profile: &[(f64, f64)], sides: usize, phase: f64) -> Mesh {
    let n = sides.max(3);
    let directions: Vec<_> = (0..n).map(|i| DVec2::from_angle(phase + TAU * i as f64 / n as f64)).collect();
    let mut vertices = Vec::with_capacity(profile.len() * n);
    let mut triangles = Vec::with_capacity(profile.len() * 2 * n);
    let mut below: Option<(u32, bool)> = None;
    for &(radius, z) in profile {
        let start = vertices.len() as u32;
        let pole = radius == 0.0;
        if pole {
            vertices.push(Vec3::new(0.0, 0.0, z as f32));
        } else {
            vertices.extend(directions.iter().map(|&d| (d * radius).extend(z).as_vec3()));
        }
        if let Some((below, below_pole)) = below {
            for i in 0..n as u32 {
                let next = (i + 1) % n as u32;
                if !below_pole {
                    triangles.push([below + i, below + next, if pole { start } else { start + next }]);
                }
                if !pole {
                    triangles.push([if below_pole { below } else { below + i }, start + next, start + i]);
                }
            }
        }
        below = Some((start, pole));
    }
    Mesh::from_valid(vertices, triangles)
}

/// A split pin that bulges at half height: two D-shaped halves with a gap of `2 * gap * radius` between them. It stands on
/// the origin and narrows to half its radius at the top.
///
/// `gap` and `bulge` are fractions of the radius. `gap` must be below 0.5, where nothing would be left of the top.
// Orca: TriangleMesh.cpp::its_make_snap
pub fn snap(radius: f64, height: f64, gap: f64, bulge: f64) -> Mesh {
    const SIDES: usize = 20;
    let gap = gap.clamp(0.0, 0.49);
    let bottom_angle = gap.acos();
    let top_angle = (gap / 0.5).acos();
    let flattening = {
        let widest = (1.0 + bulge) * radius;
        1.0 - (radius - widest) / widest
    };
    let middle_radius = |angle: f64| {
        let sin_sq = angle.sin().powi(2);
        radius / (1.0 + (1.0 / flattening.powi(2) - 1.0) * sin_sq).sqrt()
    };
    let mut vertices = Vec::new();
    let mut triangles: Vec<[u32; 3]> = Vec::new();
    for (side, middle) in [(-1.0, PI), (1.0, 0.0)] {
        let first = vertices.len() as u32;
        let center = side * gap * radius;
        vertices.extend([Vec3::new(center as f32, 0.0, 0.0), Vec3::new(center as f32, 0.0, height as f32)]);
        let mut last = NONE;
        for i in 0..=SIDES {
            let t = 2.0 * i as f64 / SIDES as f64 - 1.0;
            let (bottom, top) = (middle + t * bottom_angle, middle + t * top_angle);
            let id = vertices.len() as u32;
            // The ellipse is measured from the Y axis, which runs along the gap.
            for (r, angle, z) in [
                (radius, bottom, 0.0),
                (middle_radius(bottom - FRAC_PI_2), bottom, 0.5 * height),
                (0.5 * radius, top, height),
            ] {
                vertices.push((DVec2::from_angle(angle) * r).extend(z).as_vec3());
            }
            if last == NONE {
                triangles.extend([[first, id, id + 1], [first, id + 1, id + 2], [first, id + 2, first + 1]]);
            } else {
                triangles.extend([
                    [first, id, last],
                    [id, id + 1, last],
                    [id + 1, last + 1, last],
                    [last + 1, id + 1, id + 2],
                    [id + 2, last + 2, last + 1],
                    [id + 2, first + 1, last + 2],
                ]);
            }
            last = id;
        }
        triangles.extend([
            [first, first + 1, last + 2],
            [first, last + 2, last + 1],
            [first, last + 1, last],
        ]);
    }
    Mesh::from_valid(vertices, triangles)
}
