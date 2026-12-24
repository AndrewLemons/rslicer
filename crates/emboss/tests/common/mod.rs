#![allow(dead_code)]

use std::path::Path;
use std::sync::Arc;

use rslicer_emboss::{Drawing, Font, Piece, Surface};
use rslicer_geometry::glam::{DAffine3, DVec2, Vec3};
use rslicer_geometry::{MultiPolygon, Point, Polygon, UNITS_PER_MM};
use rslicer_mesh::{Mesh, Monitor};

pub fn font_path() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../ui/assets/fonts/AtkinsonHyperlegibleNext-Regular.ttf")
}

pub fn font() -> Font {
    Font::open(&font_path(), 0, &[]).unwrap()
}

pub fn surface(mesh: Mesh) -> Surface {
    Surface::new([(Arc::new(mesh), DAffine3::IDENTITY)], Monitor::NONE).unwrap()
}

/// A drawing with one piece for each ring, in mm.
pub fn drawing(rings: &[&[(f64, f64)]]) -> Drawing {
    let piece = |ring: &&[(f64, f64)]| {
        let mut area = MultiPolygon::default();
        let points = ring.iter().map(|&(x, y)| Point::from_mm(DVec2::new(x, y))).collect();
        area.push_rings([&*Polygon::new(points)]);
        Piece { area, line: 0 }
    };
    Drawing { pieces: rings.iter().map(piece).collect(), lines: vec![0.0] }
}

pub fn square(x: f64, y: f64, half: f64) -> [(f64, f64); 4] {
    [(x - half, y - half), (x + half, y - half), (x + half, y + half), (x - half, y + half)]
}

pub fn mm2(area: &MultiPolygon) -> f64 {
    area.area() / (UNITS_PER_MM * UNITS_PER_MM)
}

/// A grid of heights over a square, closed below at `floor`.
pub fn terrain(half: f32, cells: u32, floor: f32, height: impl Fn(f32, f32) -> f32) -> Mesh {
    let n = cells + 1;
    let at = |i: u32| (i as f32 / cells as f32 * 2.0 - 1.0) * half;
    let mut vertices = Vec::new();
    for top in [true, false] {
        for j in 0..n {
            for i in 0..n {
                let (x, y) = (at(i), at(j));
                vertices.push(Vec3::new(x, y, if top { height(x, y) } else { floor }));
            }
        }
    }
    let mut triangles = Vec::new();
    let id = |i: u32, j: u32| j * n + i;
    for j in 0..cells {
        for i in 0..cells {
            let (a, b, c, d) = (id(i, j), id(i + 1, j), id(i + 1, j + 1), id(i, j + 1));
            triangles.extend([[a, b, c], [a, c, d]]);
            triangles.extend([[a, c, b], [a, d, c]].map(|t| t.map(|v| v + n * n)));
        }
    }
    let around: Vec<u32> = (0..cells)
        .map(|i| id(i, 0))
        .chain((0..cells).map(|j| id(cells, j)))
        .chain((1..n).rev().map(|i| id(i, cells)))
        .chain((1..n).rev().map(|j| id(0, j)))
        .collect();
    for (i, &a) in around.iter().enumerate() {
        let b = around[(i + 1) % around.len()];
        triangles.extend([[a, a + n * n, b + n * n], [a, b + n * n, b]]);
    }
    let mesh = Mesh::new(vertices, triangles).unwrap();
    assert!(mesh.stats().is_manifold() && mesh.volume() > 0.0);
    mesh
}

pub fn assert_closed(mesh: &Mesh) {
    let stats = mesh.stats();
    assert_eq!(stats.open_edges, 0, "open edges in {mesh:?}");
}
