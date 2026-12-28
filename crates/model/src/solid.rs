use std::fmt;
use std::ops::Deref;
use std::sync::{Arc, OnceLock};

use rslicer_geometry::Aabb;
use rslicer_geometry::glam::{DAffine3, DVec3, Vec3};
use rslicer_mesh::Mesh;

use crate::shared::unique;

/// A mesh with what the document needs to know about it again and again.
#[derive(Clone)]
pub struct SharedMesh(Arc<Data>);

struct Data {
    mesh: Arc<Mesh>,
    version: u64,
    hull: OnceLock<Mesh>,
}

impl SharedMesh {
    pub fn new(mesh: impl Into<Arc<Mesh>>) -> Self {
        Self(Arc::new(Data { mesh: mesh.into(), version: unique(), hull: OnceLock::new() }))
    }

    pub fn mesh(&self) -> &Arc<Mesh> {
        &self.0.mesh
    }

    /// Identifies the mesh for as long as the process runs. An address could be used again for another mesh.
    pub fn version(&self) -> u64 {
        self.0.version
    }

    /// Whether both are the same mesh in memory.
    pub fn is_same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0.mesh, &other.0.mesh)
    }

    /// The convex hull, or an empty mesh for a flat one. That of a large mesh leaves out what sticks out by a few
    /// thousandths of a millimetre at most, see [`Mesh::convex_hull`].
    pub fn hull(&self) -> &Mesh {
        self.0.hull.get_or_init(|| self.0.mesh.convex_hull())
    }

    /// Few points with the same bounds in every direction as the whole mesh, as closely as those of the hull.
    pub fn extreme_points(&self) -> &[Vec3] {
        let hull = self.hull().vertices();
        if hull.is_empty() { self.vertices() } else { hull }
    }

    /// Bounds after a transform, as closely as those of the hull. If the transform turns the mesh, this is cheap once the hull
    /// is known, but making it takes long: for a single look, use [`Mesh::bounds_transformed`].
    pub fn extent(&self, by: &DAffine3) -> Aabb<DVec3> {
        // The hull has the outermost points along each axis.
        self.bounds_unturned(by).unwrap_or_else(|| {
            self.extreme_points().iter().map(|p| by.transform_point3(p.as_dvec3())).collect()
        })
    }
}

impl Deref for SharedMesh {
    type Target = Mesh;

    fn deref(&self) -> &Mesh {
        &self.0.mesh
    }
}

impl From<Mesh> for SharedMesh {
    fn from(mesh: Mesh) -> Self {
        Self::new(mesh)
    }
}

impl From<Arc<Mesh>> for SharedMesh {
    fn from(mesh: Arc<Mesh>) -> Self {
        Self::new(mesh)
    }
}

impl PartialEq for SharedMesh {
    fn eq(&self, other: &Self) -> bool {
        self.is_same(other) || self.0.mesh == other.0.mesh
    }
}

impl fmt::Debug for SharedMesh {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.mesh.fmt(f)
    }
}

#[cfg(test)]
mod tests {
    use rslicer_mesh::shapes;

    use super::*;
    use crate::{Object, Part};

    #[test]
    fn an_object_is_made_without_a_hull() {
        let turned = DAffine3::from_rotation_x(0.3);
        let object = Object::new("ball", [Part::new("ball", shapes::sphere(5.0, 20)).with_transform(turned)]);
        let part = &object.parts[0];
        assert!(part.mesh.0.hull.get().is_none());
        assert!(part.mesh.extent(&part.transform).min.z.abs() < 1e-9);
    }

    #[test]
    fn bounds_of_what_is_not_turned_need_no_hull() {
        // So many vertices that the hull leaves some out.
        let ball = SharedMesh::new(shapes::sphere(5.0, 500));
        assert!(ball.vertices().len() > 100_000);
        let scale = |x, y, z| DAffine3::from_scale(rslicer_geometry::glam::DVec3::new(x, y, z));
        let transforms = [DAffine3::IDENTITY, scale(0.3, 7.0, 1.0), scale(-1.0, 1.1, -3.0)];
        let quick = transforms.map(|by| ball.extent(&by));
        assert!(ball.0.hull.get().is_none());
        let hull = ball.hull().vertices();
        assert!(hull.len() < ball.vertices().len());
        let slow = transforms.map(|by| hull.iter().map(|p| by.transform_point3(p.as_dvec3())).collect());
        assert_eq!(quick, slow);
    }
}
