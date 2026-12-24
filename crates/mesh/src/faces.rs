use rslicer_geometry::glam::DVec3;

use crate::Mesh;
use crate::topology::{NONE, Topology};

/// The flat faces that the triangles of a mesh make up.
pub(crate) struct Faces {
    topology: Topology,
    /// For each triangle.
    face_of: Vec<u32>,
    /// Grouped by face, each in ascending order.
    triangles: Vec<u32>,
    starts: Vec<u32>,
    pub normals: Vec<DVec3>,
}

/// How much the components of two normals in a face may differ.
const SAME_NORMAL: f64 = 1e-3;

impl Faces {
    // Orca: Measure.cpp::update_planes
    pub fn new(mesh: &Mesh) -> Self {
        let topology = Topology::new(mesh);
        let count = mesh.triangles().len();
        let normal = |t: u32| mesh.area_vector(t as usize).normalize_or_zero();
        let mut face_of = vec![NONE; count];
        let (mut triangles, mut starts, mut normals) = (Vec::with_capacity(count), vec![0], Vec::new());
        let mut stack = Vec::new();
        for seed in 0..count as u32 {
            if face_of[seed as usize] != NONE {
                continue;
            }
            let face = normals.len() as u32;
            let wanted = normal(seed);
            let first = triangles.len();
            face_of[seed as usize] = face;
            stack.push(seed);
            while let Some(t) = stack.pop() {
                triangles.push(t);
                for n in topology.neighbors()[t as usize] {
                    if n != NONE
                        && face_of[n as usize] == NONE
                        && (normal(n) - wanted).abs().max_element() < SAME_NORMAL
                    {
                        face_of[n as usize] = face;
                        stack.push(n);
                    }
                }
            }
            triangles[first..].sort_unstable();
            starts.push(triangles.len() as u32);
            normals.push(wanted);
        }
        Self { topology, face_of, triangles, starts, normals }
    }

    pub fn of(&self, triangle: u32) -> u32 {
        self.face_of[triangle as usize]
    }

    pub fn triangles(&self, face: u32) -> &[u32] {
        &self.triangles[self.starts[face as usize] as usize..self.starts[face as usize + 1] as usize]
    }

    /// The loops around a face, counter-clockwise from outside, and around its holes. None at all if the mesh is open or
    /// broken there.
    pub fn borders(&self, mesh: &Mesh, face: u32) -> Vec<Vec<DVec3>> {
        let triangles = self.triangles(face);
        let is_border = |t: u32, e: usize| {
            let n = self.topology.neighbors()[t as usize][e];
            n == NONE || self.of(n) != face
        };
        let mut done = vec![[false; 3]; triangles.len()];
        let mut borders = Vec::new();
        for (i, &seed) in triangles.iter().enumerate() {
            for first in 0..3 {
                if done[i][first] || !is_border(seed, first) {
                    continue;
                }
                let mut points = Vec::new();
                let (mut t, mut e) = (seed, first);
                loop {
                    let Ok(at) = triangles.binary_search(&t) else { return Vec::new() };
                    if self.topology.neighbors()[t as usize][e] == NONE || done[at][e] {
                        return Vec::new();
                    }
                    done[at][e] = true;
                    let corners = mesh.triangles()[t as usize];
                    points.push(mesh.vertices()[corners[e] as usize].as_dvec3());
                    // Around the end of this edge to the next one on the border.
                    let pivot = corners[(e + 1) % 3];
                    e = (e + 1) % 3;
                    let mut turns = 0;
                    while !is_border(t, e) {
                        t = self.topology.neighbors()[t as usize][e];
                        let corner = mesh.triangles()[t as usize].iter().position(|&v| v == pivot);
                        turns += 1;
                        let Some(corner) = corner.filter(|_| turns <= triangles.len()) else {
                            return Vec::new();
                        };
                        e = corner;
                    }
                    if (t, e) == (seed, first) {
                        break;
                    }
                }
                borders.push(points);
            }
        }
        borders
    }
}
