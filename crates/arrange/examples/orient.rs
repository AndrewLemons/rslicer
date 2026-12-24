//! Orients meshes, reports the ratings and writes the turned meshes, to be compared with those that OrcaSlicer chooses
//! (`tests/oracle/orient.cpp`).
//!
//! ```sh
//! cargo run --profile fast -p rslicer-arrange --example orient -- out model.stl model.obj ...
//! ```

use std::fmt::Write;
use std::path::Path;
use std::time::Instant;

use rslicer_arrange::Monitor;
use rslicer_arrange::orient::*;
use rslicer_geometry::glam::{DAffine3, Vec3};
use rslicer_mesh::Mesh;

/// Reads binary STL, or OBJ with convex faces.
fn load(path: &Path) -> Mesh {
    let bytes = std::fs::read(path).unwrap();
    if path.extension().is_some_and(|e| e == "stl") {
        let float = |b: &[u8]| f32::from_le_bytes(b.try_into().unwrap());
        let corner = |b: &[u8]| Vec3::new(float(&b[..4]), float(&b[4..8]), float(&b[8..12]));
        let soup: Vec<_> = bytes[84..]
            .as_chunks::<50>()
            .0
            .iter()
            .map(|t| [corner(&t[12..]), corner(&t[24..]), corner(&t[36..])])
            .collect();
        return Mesh::from_soup(&soup).unwrap();
    }
    let text = String::from_utf8(bytes).unwrap();
    let words =
        |tag: &'static str| text.lines().filter_map(move |l| Some(l.strip_prefix(tag)?.split_whitespace()));
    let vertices =
        words("v ").map(|w| Vec3::from_slice(&w.take(3).map(|n| n.parse().unwrap()).collect::<Vec<f32>>()));
    let faces = words("f ").flat_map(|w| {
        let f: Vec<u32> = w.map(|n| n.split('/').next().unwrap().parse::<u32>().unwrap() - 1).collect();
        (1..f.len() - 1).map(move |i| [f[0], f[i], f[i + 1]]).collect::<Vec<_>>()
    });
    Mesh::new(vertices.collect(), faces.collect()).unwrap()
}

fn save(path: &Path, mesh: &Mesh) {
    let floor = mesh.bounds().min.z;
    let mut text = String::from("solid\n");
    for t in 0..mesh.triangles().len() {
        text.push_str("facet normal 0 0 0\nouter loop\n");
        for v in mesh.corners(t) {
            let _ = writeln!(text, "vertex {} {} {}", v.x, v.y, v.z - floor);
        }
        text.push_str("endloop\nendfacet\n");
    }
    text.push_str("endsolid\n");
    std::fs::write(path, text).unwrap();
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    for path in args[1..].iter().map(Path::new) {
        let mesh = load(path);
        let name = path.file_stem().unwrap().to_str().unwrap();
        let bounds = mesh.bounds().size();
        println!("{name}: {} triangles, {bounds:.1}", mesh.triangles().len());
        // As the command line of the reference has it.
        for (label, prefer) in [("area", Prefer::LeastArea), ("volume", Prefer::LeastVolume)] {
            let options = OrientOptions { support_angle: 60.0, prefer, cooling: None };
            let start = Instant::now();
            let result = orient(&mesh, None, &options, Monitor::NONE).unwrap();
            let ms = start.elapsed().as_secs_f64() * 1e3;
            let up = (result.rotation.inverse() * rslicer_geometry::glam::DVec3::Z).as_vec3();
            let r = |r: Rating| {
                format!(
                    "overhang {:.0}, contact {:.0}, base {:.0}, terraces {:.0}, cost {:.4}",
                    r.overhang, r.contact, r.base, r.terraces, r.cost
                )
            };
            println!("  {label:6} {ms:5.1} ms, up {up:.3}: {} (was {})", r(result.rating), r(result.before));
            let turned = mesh.transformed(&DAffine3::from_quat(result.rotation)).unwrap();
            save(&Path::new(&args[0]).join(format!("{name}-{label}.stl")), &turned);
        }
    }
}
