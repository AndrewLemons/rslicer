#![allow(dead_code)]

use std::path::PathBuf;

use rslicer_geometry::glam::{DAffine3, DVec3, Vec3};
use rslicer_mesh::Mesh;

pub fn at(mesh: &Mesh, x: f64, y: f64, z: f64) -> Mesh {
    mesh.translated(DVec3::new(x, y, z)).unwrap()
}

pub fn merge(meshes: &[&Mesh]) -> Mesh {
    Mesh::merged(meshes.iter().copied()).unwrap()
}

pub fn scaled(mesh: &Mesh, by: f64) -> Mesh {
    mesh.transformed(&DAffine3::from_scale(DVec3::splat(by))).unwrap()
}

#[track_caller]
pub fn assert_near(a: f64, b: f64, tolerance: f64) {
    assert!((a - b).abs() <= tolerance, "{a} is not {b} ± {tolerance}");
}

pub fn reference(path: &str) -> PathBuf {
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../.reference/orca-v2.5.4/tests/data")).join(path)
}

/// Loads a model from the reference's test data.
pub fn model(name: &str) -> Mesh {
    load(&reference(name))
}

/// Reads an OBJ file.
pub fn load(path: &std::path::Path) -> Mesh {
    let text = std::fs::read_to_string(path).unwrap();
    let (mut vertices, mut triangles) = (Vec::new(), Vec::new());
    for line in text.lines() {
        let mut words = line.split_ascii_whitespace();
        match words.next() {
            Some("v") => {
                let v: Vec<f32> = words.take(3).map(|w| w.parse().unwrap()).collect();
                vertices.push(Vec3::from_slice(&v));
            }
            Some("f") => {
                let face: Vec<u32> = words
                    .map(|w| w.split('/').next().unwrap().parse::<i64>().unwrap())
                    .map(|i| (if i < 0 { vertices.len() as i64 + i } else { i - 1 }) as u32)
                    .collect();
                triangles.extend(face.windows(2).skip(1).map(|w| [face[0], w[0], w[1]]));
            }
            _ => {}
        }
    }
    Mesh::new(vertices, triangles).unwrap()
}
