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

    /// Bounds after a transform. Cheap once the hull is known.
    pub fn extent(&self, by: &DAffine3) -> Aabb<DVec3> {
        self.extreme_points().iter().map(|p| by.transform_point3(p.as_dvec3())).collect()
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
