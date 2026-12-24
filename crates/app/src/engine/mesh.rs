use std::sync::{Arc, OnceLock};

use glam::{Mat4, Vec3};
use rslicer_render::{Aabb, Bvh, Hit, Ray};
use serde::{Deserialize, Serialize};

/// Triangles in millimetres. Immutable and shared: the document, its undo history, the engine and the viewport hold the
/// same [`Arc`]. The layout matches `rslicer-mesh`, whose type replaces this one together with the mock engine.
#[derive(Serialize, Deserialize)]
#[serde(from = "Raw")]
pub struct Mesh {
    vertices: Box<[[f32; 3]]>,
    triangles: Box<[[u32; 3]]>,
    #[serde(skip)]
    bounds: Aabb,
    #[serde(skip)]
    bvh: OnceLock<Bvh>,
}

#[derive(Deserialize)]
struct Raw {
    vertices: Vec<[f32; 3]>,
    triangles: Vec<[u32; 3]>,
}

impl From<Raw> for Mesh {
    fn from(raw: Raw) -> Self {
        Self::new(raw.vertices, raw.triangles)
    }
}

impl Mesh {
    /// Triangles that point past the vertices or hold non-finite numbers are dropped.
    pub fn new(vertices: Vec<[f32; 3]>, mut triangles: Vec<[u32; 3]>) -> Self {
        triangles.retain(|t| {
            t.iter().all(|&i| vertices.get(i as usize).is_some_and(|v| v.iter().all(|c| c.is_finite())))
        });
        let bounds = Aabb::from_points(triangles.iter().flatten().map(|&i| Vec3::from(vertices[i as usize])));
        Self { vertices: vertices.into(), triangles: triangles.into(), bounds, bvh: OnceLock::new() }
    }

    pub fn vertices(&self) -> &[[f32; 3]] {
        &self.vertices
    }

    pub fn triangles(&self) -> &[[u32; 3]] {
        &self.triangles
    }

    pub fn bounds(&self) -> Aabb {
        self.bounds
    }

    pub fn is_empty(&self) -> bool {
        self.triangles.is_empty()
    }

    pub fn corners(&self, triangle: usize) -> [Vec3; 3] {
        self.triangles[triangle].map(|i| Vec3::from(self.vertices[i as usize]))
    }

    /// Bounds after `matrix`, exact rather than the box of the box.
    pub fn bounds_in(&self, matrix: &Mat4) -> Aabb {
        Aabb::from_points(self.vertices.iter().map(|&v| matrix.transform_point3(v.into())))
    }

    /// First triangle under `ray`, which is in the mesh's own space.
    pub fn cast(&self, ray: &Ray) -> Option<Hit> {
        self.bvh().cast(&self.vertices, &self.triangles, ray)
    }

    /// Builds the picking tree. Import does it on a worker so that the first click does not.
    pub fn bvh(&self) -> &Bvh {
        self.bvh.get_or_init(|| Bvh::build(&self.vertices, &self.triangles))
    }

    pub fn volume(&self) -> f32 {
        let volume: f64 = (0..self.triangles.len())
            .map(|i| {
                let [a, b, c] = self.corners(i).map(|v| v.as_dvec3());
                a.dot(b.cross(c)) / 6.0
            })
            .sum();
        volume.abs() as f32
    }

    pub fn memory(&self) -> usize {
        size_of_val(&*self.vertices)
            + size_of_val(&*self.triangles)
            + self.bvh.get().map_or(0, |bvh| bvh.memory())
    }

    /// Splits into connected bodies. Returns one mesh, this one, when there is nothing to split.
    pub fn bodies(self: &Arc<Self>) -> Vec<Arc<Mesh>> {
        let mut parent: Vec<u32> = (0..self.vertices.len() as u32).collect();
        fn root(parent: &mut [u32], mut i: u32) -> u32 {
            while parent[i as usize] != i {
                parent[i as usize] = parent[parent[i as usize] as usize];
                i = parent[i as usize];
            }
            i
        }
        for t in &self.triangles {
            let a = root(&mut parent, t[0]);
            for &i in &t[1..] {
                let b = root(&mut parent, i);
                parent[b as usize] = a;
            }
        }
        let mut groups: Vec<(u32, Vec<[u32; 3]>)> = Vec::new();
        let mut index = std::collections::HashMap::new();
        for t in &self.triangles {
            let body = root(&mut parent, t[0]);
            let at = *index.entry(body).or_insert_with(|| {
                groups.push((body, Vec::new()));
                groups.len() - 1
            });
            groups[at].1.push(*t);
        }
        if groups.len() < 2 {
            return vec![self.clone()];
        }
        groups
            .into_iter()
            .map(|(_, triangles)| {
                let mut used = std::collections::HashMap::new();
                let mut vertices = Vec::new();
                let triangles = triangles
                    .into_iter()
                    .map(|t| {
                        t.map(|i| {
                            *used.entry(i).or_insert_with(|| {
                                vertices.push(self.vertices[i as usize]);
                                vertices.len() as u32 - 1
                            })
                        })
                    })
                    .collect();
                Arc::new(Mesh::new(vertices, triangles))
            })
            .collect()
    }
}

impl std::fmt::Debug for Mesh {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Mesh({} triangles)", self.triangles.len())
    }
}
