use manifold_rust::manifold::Manifold;
use rslicer_geometry::glam::{DVec3, Vec3};

use crate::Mesh;
use crate::boolean::from_kernel;

/// The convex hull of a set of points, or an empty mesh when they all lie in a plane.
// Orca: TriangleMesh.cpp::its_convex_hull
pub fn convex_hull(points: impl IntoIterator<Item = DVec3>) -> Mesh {
    let points: Vec<_> = points
        .into_iter()
        .filter(|p| p.is_finite())
        .map(|p| manifold_rust::linalg::Vec3::new(p.x, p.y, p.z))
        .collect();
    let hull = from_kernel(&Manifold::hull(&points));
    // Flat input gives a sheet with two sides.
    let size = hull.bounds().size().as_dvec3().max_element();
    if hull.is_empty() || hull.volume() <= 1e-9 * size.powi(3) { Mesh::default() } else { hull }
}

impl Mesh {
    pub fn convex_hull(&self) -> Mesh {
        convex_hull(self.vertices().iter().copied().map(Vec3::as_dvec3))
    }
}
