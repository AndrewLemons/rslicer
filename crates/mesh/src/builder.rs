use rslicer_geometry::glam::Vec3;
use rustc_hash::FxHashMap;

use crate::{Mesh, MeshError};

/// Collects loose triangles into a [`Mesh`], joining corners at exactly the same position.
#[derive(Default)]
pub struct MeshBuilder {
    index: FxHashMap<[u32; 3], u32>,
    vertices: Vec<Vec3>,
    triangles: Vec<[u32; 3]>,
}

impl MeshBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_capacity(triangles: usize) -> Self {
        // A closed mesh has about half as many vertices as triangles.
        Self {
            index: FxHashMap::with_capacity_and_hasher(triangles / 2, Default::default()),
            vertices: Vec::with_capacity(triangles / 2),
            triangles: Vec::with_capacity(triangles),
        }
    }

    /// The index of the vertex at `position`, added if there is none.
    pub fn vertex(&mut self, position: Vec3) -> u32 {
        // Adding zero turns -0 into 0, which compares equal but has other bits.
        let position = position + Vec3::ZERO;
        *self.index.entry(position.to_array().map(f32::to_bits)).or_insert_with(|| {
            self.vertices.push(position);
            (self.vertices.len() - 1) as u32
        })
    }

    pub fn triangle(&mut self, corners: [Vec3; 3]) {
        let triangle = corners.map(|c| self.vertex(c));
        self.triangles.push(triangle);
    }

    pub fn len(&self) -> usize {
        self.triangles.len()
    }

    pub fn is_empty(&self) -> bool {
        self.triangles.is_empty()
    }

    pub fn build(self) -> Result<Mesh, MeshError> {
        Mesh::new(self.vertices, self.triangles)
    }

    pub(crate) fn into_parts(self) -> (Vec<Vec3>, Vec<[u32; 3]>) {
        (self.vertices, self.triangles)
    }
}
