//! Polygons of any number of corners as triangles.

use rslicer_geometry::Point;
use rslicer_geometry::glam::{DVec2, DVec3, Vec3};
use rslicer_mesh::triangulate_loops;

/// Calls `add` with the numbers of the corners of each triangle.
pub(crate) fn triangles(count: usize, point: impl Fn(usize) -> Vec3, mut add: impl FnMut([usize; 3])) {
    if count < 3 {
        return;
    }
    let normal = normal(count, &point);
    let corner = |i: usize| {
        let [a, b, c] = [(i + count - 1) % count, i, (i + 1) % count].map(|i| point(i).as_dvec3());
        (b - a).cross(c - b).dot(normal)
    };
    if count <= 4 || count > 10_000 || (0..count).all(|i| corner(i) >= 0.0) {
        // The reference divides four corners in the same way, even if one is a dent.
        (2..count).for_each(|i| add([0, i - 1, i]));
        return;
    }
    let (x, y) = normal.normalize_or(DVec3::Z).any_orthonormal_pair();
    // As fine a grid as fits, whatever the size.
    let first = point(0).as_dvec3();
    let flat: Vec<DVec2> = (0..count)
        .map(|i| {
            let p = point(i).as_dvec3() - first;
            DVec2::new(p.dot(x), p.dot(y))
        })
        .collect();
    let size = flat.iter().fold(0.0, |size: f64, p| size.max(p.abs().max_element()));
    if !(size > 0.0 && size.is_finite()) {
        return;
    }
    let place = |i: u32| {
        let p = (flat[i as usize] / size * 1e8).round();
        Point::new(p.x as i32, p.y as i32)
    };
    let outline: Vec<u32> = (0..count as u32).collect();
    for triangle in triangulate_loops(&[outline], place) {
        add(triangle.map(|i| i as usize));
    }
}

/// Points to where the polygon faces, and is twice as long as its area is large.
fn normal(count: usize, point: impl Fn(usize) -> Vec3) -> DVec3 {
    let first = point(0).as_dvec3();
    let edge = |i: usize| point(i).as_dvec3() - first;
    (2..count).map(|i| edge(i - 1).cross(edge(i))).sum()
}
