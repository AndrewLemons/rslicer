use std::sync::OnceLock;

use rayon::prelude::*;
use rslicer_geometry::glam::{DAffine3, DMat3, DVec3, Vec3};
use rslicer_geometry::{Aabb, TransformExt};
use rustc_hash::FxHashMap;

use crate::topology::{NONE, Topology};
use crate::{MeshBuilder, MeshError};

/// An indexed triangle mesh in millimetres. Triangles are counter-clockwise seen from outside.
///
/// Immutable: share it through an [`Arc`](std::sync::Arc) and build a new one to change it. All indices are in range and all
/// coordinates finite, but nothing else is promised: the surface may be open, inside out or intersect itself. See
/// [`Mesh::stats`] and [`repair`](crate::repair).
#[derive(Clone, Default)]
pub struct Mesh {
    vertices: Box<[Vec3]>,
    triangles: Box<[[u32; 3]]>,
    bounds: OnceLock<Aabb<Vec3>>,
    stats: OnceLock<Stats>,
    open_edges: OnceLock<usize>,
}

/// Facts about a mesh that take a pass over it to find out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stats {
    /// Negative for a mesh that is inside out, and meaningless for an open one.
    pub volume: f64,
    pub area: f64,
    /// Number of bodies connected across edges.
    pub bodies: usize,
    /// Triangle edges with no neighbor.
    pub open_edges: usize,
    /// Triangle edges shared by more than two triangles.
    pub crowded_edges: usize,
}

/// How the volume of a solid is distributed.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MassProperties {
    pub volume: f64,
    pub center: DVec3,
    /// Covariance of the volume about its center, in mm².
    pub spread: DMat3,
}

impl Stats {
    pub fn is_manifold(&self) -> bool {
        self.open_edges == 0 && self.crowded_edges == 0
    }
}

impl std::fmt::Debug for Mesh {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Mesh({} vertices, {} triangles)", self.vertices.len(), self.triangles.len())
    }
}

impl PartialEq for Mesh {
    fn eq(&self, other: &Self) -> bool {
        self.vertices == other.vertices && self.triangles == other.triangles
    }
}

impl Mesh {
    pub fn new(vertices: Vec<Vec3>, triangles: Vec<[u32; 3]>) -> Result<Self, MeshError> {
        // Half-edges are numbered with 32 bits, and the last number is reserved.
        if vertices.len() >= NONE as usize || triangles.len() >= (NONE / 3) as usize {
            return Err(MeshError::TooLarge);
        }
        if let Some(vertex) = vertices.iter().position(|v| !v.is_finite()) {
            return Err(MeshError::NotFinite { vertex });
        }
        let count = vertices.len() as u32;
        if let Some(triangle) = triangles.iter().position(|t| t.iter().any(|&v| v >= count)) {
            return Err(MeshError::IndexOutOfRange { triangle });
        }
        Ok(Self::from_valid(vertices, triangles))
    }

    /// For results whose indices and coordinates are right by construction.
    pub(crate) fn from_valid(vertices: Vec<Vec3>, triangles: Vec<[u32; 3]>) -> Self {
        debug_assert!(triangles.as_flattened().iter().all(|&v| (v as usize) < vertices.len()));
        Self {
            vertices: vertices.into_boxed_slice(),
            triangles: triangles.into_boxed_slice(),
            bounds: OnceLock::new(),
            stats: OnceLock::new(),
            open_edges: OnceLock::new(),
        }
    }

    /// Builds a mesh from loose triangles, joining corners at exactly the same position.
    pub fn from_soup(corners: &[[Vec3; 3]]) -> Result<Self, MeshError> {
        let mut builder = MeshBuilder::with_capacity(corners.len());
        for &triangle in corners {
            builder.triangle(triangle);
        }
        builder.build()
    }

    pub fn vertices(&self) -> &[Vec3] {
        &self.vertices
    }

    pub fn triangles(&self) -> &[[u32; 3]] {
        &self.triangles
    }

    pub fn into_parts(self) -> (Vec<Vec3>, Vec<[u32; 3]>) {
        (self.vertices.into_vec(), self.triangles.into_vec())
    }

    /// Whether there are no triangles.
    pub fn is_empty(&self) -> bool {
        self.triangles.is_empty()
    }

    /// The borrowed form that `rslicer_geometry` works on, such as its `TriangleTree`.
    pub fn view(&self) -> rslicer_geometry::Mesh<'_> {
        rslicer_geometry::Mesh { vertices: &self.vertices, triangles: &self.triangles }
    }

    #[inline]
    pub fn corners(&self, triangle: usize) -> [Vec3; 3] {
        self.triangles[triangle].map(|v| self.vertices[v as usize])
    }

    /// Twice the area of a triangle along its outward normal.
    #[inline]
    pub fn area_vector(&self, triangle: usize) -> DVec3 {
        let [a, b, c] = self.corners(triangle).map(Vec3::as_dvec3);
        (b - a).cross(c - a)
    }

    /// Unit outward normal, or zero for a triangle without area.
    #[inline]
    pub fn normal(&self, triangle: usize) -> Vec3 {
        self.area_vector(triangle).normalize_or_zero().as_vec3()
    }

    pub fn normals(&self) -> Vec<Vec3> {
        (0..self.triangles.len()).into_par_iter().with_min_len(4096).map(|t| self.normal(t)).collect()
    }

    /// Bounds of all vertices.
    pub fn bounds(&self) -> Aabb<Vec3> {
        *self.bounds.get_or_init(|| self.vertices.iter().copied().collect())
    }

    /// Exact bounds after a transform that turns nothing, at no cost. `None` for others.
    pub fn bounds_unturned(&self, by: &DAffine3) -> Option<Aabb<DVec3>> {
        let DMat3 { x_axis, y_axis, z_axis } = by.matrix3;
        let keeps_axes = by.matrix3 == DMat3::from_diagonal(DVec3::new(x_axis.x, y_axis.y, z_axis.z));
        let bounds = self.bounds();
        // Each axis keeps its order or reverses it, and rounds the corners like the vertices that they come from.
        (keeps_axes && !bounds.is_empty()).then(|| {
            let [a, b] = [bounds.min, bounds.max].map(|p| by.transform_point3(p.as_dvec3()));
            Aabb::new(a, b)
        })
    }

    /// Exact bounds after a transform, tighter than transforming [`bounds`](Self::bounds).
    pub fn bounds_transformed(&self, by: &DAffine3) -> Aabb<DVec3> {
        if let Some(bounds) = self.bounds_unturned(by) {
            return bounds;
        }
        self.vertices
            .par_chunks(1 << 14)
            .map(|chunk| chunk.iter().map(|v| by.transform_point3(v.as_dvec3())).collect::<Aabb<DVec3>>())
            .reduce(Aabb::default, Aabb::union)
    }

    /// Bounds of the part of the transformed surface at or above `z`.
    // Orca: TriangleMesh.cpp::its_convex_hull_2d_above and transformed_bounding_box(trafo, world_min_z)
    pub fn bounds_above(&self, by: &DAffine3, z: f64) -> Aabb<DVec3> {
        self.points_above(by, z).collect()
    }

    /// Vertices of the transformed mesh at or above `z`, and the points where edges cross that height.
    pub fn points_above<'a>(&'a self, by: &'a DAffine3, z: f64) -> impl Iterator<Item = DVec3> + 'a {
        let point = move |v: u32| by.transform_point3(self.vertices[v as usize].as_dvec3());
        self.triangles.iter().flat_map(move |t| {
            let p = t.map(point);
            (0..3).flat_map(move |i| {
                let (a, b) = (p[i], p[(i + 1) % 3]);
                let crossing = ((a.z < z) != (b.z < z)).then(|| a.lerp(b, (z - a.z) / (b.z - a.z)).with_z(z));
                (a.z >= z).then_some(a).into_iter().chain(crossing)
            })
        })
    }

    /// Computed on first use and kept.
    pub fn stats(&self) -> &Stats {
        self.stats.get_or_init(|| {
            let topology = Topology::new(self);
            Stats {
                volume: self.volume(),
                area: (0..self.triangles.len()).map(|t| self.area_vector(t).length()).sum::<f64>() * 0.5,
                bodies: topology.bodies().1,
                open_edges: topology.open_edges,
                crowded_edges: topology.crowded_edges,
            }
        })
    }

    /// As in [`Stats`], for those who need nothing else. Computed on first use and kept.
    pub fn open_edges(&self) -> usize {
        *self.open_edges.get_or_init(|| match self.stats.get() {
            Some(stats) => stats.open_edges,
            None => Topology::new(self).open_edges,
        })
    }

    /// Enclosed volume, negative when the mesh is inside out.
    pub fn volume(&self) -> f64 {
        // Tetrahedra fanned from a vertex rather than the origin stay precise far from it.
        let Some(origin) = self.vertices.first().map(|v| v.as_dvec3()) else { return 0.0 };
        // Summed per block so that the result does not depend on the number of threads.
        let blocks: Vec<f64> = self
            .triangles
            .par_chunks(1 << 14)
            .map(|block| {
                block
                    .iter()
                    .map(|t| {
                        let [a, b, c] = t.map(|v| self.vertices[v as usize].as_dvec3() - origin);
                        a.dot(b.cross(c))
                    })
                    .sum()
            })
            .collect();
        blocks.iter().sum::<f64>() / 6.0
    }

    /// Zero for a mesh without volume.
    // Orca: TriangleMesh.cpp::its_mass_properties
    pub fn mass_properties(&self) -> MassProperties {
        let Some(origin) = self.vertices.first().map(|v| v.as_dvec3()) else {
            return MassProperties::default();
        };
        let (mut volume, mut moment, mut second) = (0.0, DVec3::ZERO, DMat3::ZERO);
        let square = |v: DVec3| DMat3::from_cols(v * v.x, v * v.y, v * v.z);
        for t in &self.triangles {
            let [a, b, c] = t.map(|v| self.vertices[v as usize].as_dvec3() - origin);
            let s = a + b + c;
            let v = a.dot(b.cross(c));
            volume += v;
            moment += v * s;
            second += (square(a) + square(b) + square(c) + square(s)) * v;
        }
        if volume == 0.0 {
            return MassProperties::default();
        }
        let center = moment / (4.0 * volume);
        MassProperties {
            volume: volume.abs() / 6.0,
            center: origin + center,
            spread: second * (1.0 / (20.0 * volume)) - square(center),
        }
    }

    /// Applies a transform. A mirroring one also flips the triangles, so that the outside stays outside.
    ///
    /// Fails if a coordinate leaves the range of `f32`.
    pub fn transformed(&self, by: &DAffine3) -> Result<Self, MeshError> {
        let vertices: Vec<Vec3> = self
            .vertices
            .par_iter()
            .with_min_len(4096)
            .map(|v| by.transform_point3(v.as_dvec3()).as_vec3())
            .collect();
        if let Some(vertex) = vertices.iter().position(|v| !v.is_finite()) {
            return Err(MeshError::NotFinite { vertex });
        }
        let mut triangles = self.triangles.to_vec();
        if by.is_mirrored() {
            flip(&mut triangles);
        }
        Ok(Self::from_valid(vertices, triangles))
    }

    pub fn translated(&self, by: DVec3) -> Result<Self, MeshError> {
        self.transformed(&DAffine3::from_translation(by))
    }

    /// Turns the mesh inside out.
    pub fn flipped(&self) -> Self {
        let mut triangles = self.triangles.to_vec();
        flip(&mut triangles);
        Self::from_valid(self.vertices.to_vec(), triangles)
    }

    /// Puts meshes side by side, without joining anything.
    pub fn merged<'a>(meshes: impl IntoIterator<Item = &'a Mesh>) -> Result<Self, MeshError> {
        let (mut vertices, mut triangles) = (Vec::new(), Vec::new());
        for mesh in meshes {
            let offset = u32::try_from(vertices.len()).map_err(|_| MeshError::TooLarge)?;
            if (offset as usize + mesh.vertices.len()) >= NONE as usize
                || triangles.len() + mesh.triangles.len() >= (NONE / 3) as usize
            {
                return Err(MeshError::TooLarge);
            }
            vertices.extend_from_slice(&mesh.vertices);
            triangles.extend(mesh.triangles.iter().map(|t| t.map(|v| v + offset)));
        }
        Ok(Self::from_valid(vertices, triangles))
    }

    /// The given triangles with only the vertices they use, in order of first use.
    pub fn subset(&self, triangles: impl IntoIterator<Item = u32>) -> Self {
        let mut remap = FxHashMap::default();
        let mut vertices = Vec::new();
        let triangles = triangles
            .into_iter()
            .map(|t| {
                self.triangles[t as usize].map(|v| {
                    *remap.entry(v).or_insert_with(|| {
                        vertices.push(self.vertices[v as usize]);
                        vertices.len() as u32 - 1
                    })
                })
            })
            .collect();
        Self::from_valid(vertices, triangles)
    }

    /// Joins vertices at exactly the same position and drops unused ones and triangles that collapse.
    pub fn welded(&self) -> Self {
        let mut builder = MeshBuilder::with_capacity(self.triangles.len());
        for i in 0..self.triangles.len() {
            builder.triangle(self.corners(i));
        }
        let (vertices, mut triangles) = builder.into_parts();
        triangles.retain(|t| t[0] != t[1] && t[1] != t[2] && t[2] != t[0]);
        Self::from_valid(vertices, triangles)
    }

    /// One mesh for each body connected across edges, in order of their first triangle.
    // Orca: MeshSplitImpl.hpp::its_split
    pub fn split(&self) -> Vec<Self> {
        let (body, count) = Topology::new(self).bodies();
        if count == 1 {
            return vec![self.subset(0..self.triangles.len() as u32)];
        }
        let mut starts = vec![0u32; count + 1];
        for &b in &body {
            starts[b as usize + 1] += 1;
        }
        for i in 0..count {
            starts[i + 1] += starts[i];
        }
        let mut sorted = vec![0u32; body.len()];
        let mut next = starts.clone();
        for (t, &b) in body.iter().enumerate() {
            sorted[next[b as usize] as usize] = t as u32;
            next[b as usize] += 1;
        }
        starts
            .par_windows(2)
            .map(|range| self.subset(sorted[range[0] as usize..range[1] as usize].iter().copied()))
            .collect()
    }

    /// Normals for shading, three per triangle: the average over the triangles around a vertex that are within
    /// `max_angle` radians of the triangle's own, weighted by area.
    // Orca: TriangleMesh.cpp::its_corner_normals
    pub fn corner_normals(&self, max_angle: f64) -> Vec<[Vec3; 3]> {
        let edges = crate::topology::VertexEdges::new(self.vertices.len(), &self.triangles);
        let limit = max_angle.cos();
        (0..self.triangles.len())
            .into_par_iter()
            .with_min_len(1024)
            .map(|t| {
                let own = self.area_vector(t).normalize_or_zero();
                self.triangles[t].map(|v| {
                    let sum: DVec3 = edges
                        .of(v)
                        .iter()
                        .map(|&e| self.area_vector(e as usize / 3))
                        .filter(|n| n.dot(own) >= limit * n.length())
                        .sum();
                    sum.normalize_or(own).as_vec3()
                })
            })
            .collect()
    }
}

impl MassProperties {
    pub fn transformed(&self, by: &DAffine3) -> Self {
        let m = by.matrix3;
        Self {
            volume: self.volume * m.determinant().abs(),
            center: by.transform_point3(self.center),
            spread: m * self.spread * m.transpose(),
        }
    }
}

pub(crate) fn flip(triangles: &mut [[u32; 3]]) {
    for t in triangles {
        t.swap(1, 2);
    }
}
