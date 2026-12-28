//! Comparisons with OrcaSlicer's own code, which `tools/oracle` compiles. Run with `--run-ignored all`.

use crate::common;

use std::process::Command;

use common::{load, reference};
use rslicer_clipper::{BooleanOp, Clipper, FillRule, Rings};
use rslicer_geometry::glam::{DAffine3, DVec2, DVec3};
use rslicer_geometry::{MultiPolygon, Point, Ring, mm_to_units_f64, rotation_from_euler};
use rslicer_mesh::*;

fn oracle(snippet: &str, args: &[String]) -> String {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let output = Command::new(format!("{root}/tools/oracle/run.sh"))
        .arg(format!("{}/tests/oracle/{snippet}", env!("CARGO_MANIFEST_DIR")))
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap()
}

fn rings(area: &MultiPolygon) -> impl Iterator<Item = &[Point]> + Clone {
    area.rings().map(|r| &**r)
}

/// Areas in mm²: what the two differ by after shrinking the difference by `tolerance` mm on each side, and the first.
fn difference(clipper: &mut Clipper, a: &MultiPolygon, b: &Rings, tolerance: f64) -> (f64, f64) {
    let (mut xor, mut shrunk) = (Rings::default(), Rings::default());
    clipper.boolean(BooleanOp::Xor, FillRule::NonZero, rings(a), b.iter(), &mut xor);
    clipper.offset(
        xor.iter(),
        -mm_to_units_f64(tolerance),
        rslicer_clipper::Join::Miter { limit: 3.0 },
        &mut shrunk,
    );
    let mm2 = mm_to_units_f64(1.0).powi(2);
    (shrunk.iter().map(|r| Ring::new(r).area()).sum::<f64>() / mm2, a.area() / mm2)
}

#[test]
#[ignore = "needs the reference and tools/oracle"]
fn slices_like_the_reference() {
    for (name, height) in [
        ("20mm_cube.obj", 0.2),
        ("A.obj", 0.2),
        ("V.obj", 0.2),
        ("bridge.obj", 0.2),
        ("cube_with_concave_hole_enlarged.obj", 0.2),
        ("cube_with_hole.obj", 0.2),
        ("extruder_idler.obj", 0.2),
        ("frog_legs.obj", 0.05),
        ("ipadstand.obj", 0.2),
        ("overhang.obj", 0.2),
        ("pyramid.obj", 0.2),
        ("simplification.obj", 0.2),
        ("sloping_hole.obj", 0.2),
        ("small_dorito.obj", 0.2),
        ("two_hollow_squares.obj", 0.2),
    ] {
        for angles in [DVec3::ZERO, DVec3::new(0.4, 0.3, 0.2)] {
            compare_slices(&reference(name), height, angles, false);
        }
    }
}

/// Holes in the mesh are bridged alike.
#[test]
#[ignore = "needs the reference and tools/oracle"]
fn slices_damaged_meshes_like_the_reference() {
    for (name, height) in [("extruder_idler.obj", 0.2), ("A.obj", 0.2), ("frog_legs.obj", 0.05)] {
        for every in [7, 50, 301] {
            let text = std::fs::read_to_string(reference(name)).unwrap();
            let mut face = 0;
            let kept: Vec<&str> = text
                .lines()
                .filter(|line| {
                    !line.starts_with("f ") || {
                        face += 1;
                        face % every != 0
                    }
                })
                .collect();
            let path = std::env::temp_dir().join(format!("rslicer-{}-{every}-{name}", std::process::id()));
            std::fs::write(&path, kept.join("\n")).unwrap();
            compare_slices(&path, height, DVec3::new(0.1, 0.2, 0.3), true);
            std::fs::remove_file(&path).unwrap();
        }
    }
}

fn compare_slices(path: &std::path::Path, height: f64, angles: DVec3, damaged: bool) {
    let mut clipper = Clipper::new();
    let args = [
        path.display().to_string(),
        "0.049".into(),
        height.to_string(),
        angles.x.to_string(),
        angles.y.to_string(),
        angles.z.to_string(),
    ];
    let mut zs = Vec::new();
    let mut expected: Vec<[Rings; 3]> = Vec::new();
    let mut kind = 0;
    for line in oracle("slice.cpp", &args).lines() {
        let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
        match word {
            "layer" => {
                zs.push(rest.parse::<f32>().unwrap());
                expected.push(Default::default());
                kind = 0;
            }
            "top" => kind = 1,
            "bottom" => kind = 2,
            _ => expected.last_mut().unwrap()[kind].push(rest.split(' ').map(|p| {
                let (x, y) = p.split_once(',').unwrap();
                Point::from_mm(DVec2::new(x.parse().unwrap(), y.parse().unwrap()))
            })),
        }
    }
    let mesh = load(path);
    let transform = DAffine3::from_mat3(rotation_from_euler(angles));
    let params = SliceParams { transform, closing_radius: 0.049, ..Default::default() };
    let layers = slice(&mesh, &zs, &params, Monitor::NONE).unwrap();
    let slabs = slice_slabs(&mesh, &zs, &transform, Monitor::NONE).unwrap();
    let mut points = [0, 0];
    let (mut total, mut total_wrong) = (0.0, 0.0);
    for (i, expected) in expected.iter().enumerate() {
        points[0] += layers[i].points().len();
        points[1] += expected[0].points().len();
        for (what, ours, theirs) in [
            ("layer", &layers[i], &expected[0]),
            ("top", &slabs.top[i], &expected[1]),
            ("bottom", &slabs.bottom[i], &expected[2]),
        ] {
            let (wrong, all) = difference(&mut clipper, ours, theirs, 2e-4);
            total_wrong += wrong;
            total += all;
            // Slivers one unit wide sometimes throw the reference's closing off.
            assert!(
                damaged || wrong <= 1e-3 * all.max(1.0),
                "{} {angles}, {what} {i} at {}: {wrong} of {all} mm² differ",
                path.display(),
                zs[i]
            );
        }
    }
    println!(
        "{} {angles}: {} layers, {} points against {}, {total_wrong:.1e} of {total:.0} mm² differ",
        path.display(),
        zs.len(),
        points[0],
        points[1]
    );
    assert!(total_wrong <= if damaged { 5e-2 } else { 1e-5 } * total);
}

#[test]
#[ignore = "needs the reference and tools/oracle"]
fn samples_seam_visibility_like_the_reference() {
    for (name, target) in
        [("frog_legs.obj", 4000), ("frog_legs.obj", 12_000), ("extruder_idler.obj", 1000), ("A.obj", 300)]
    {
        let path = reference(name);
        let output =
            oracle("seam_samples.cpp", &[path.display().to_string(), target.to_string(), "5000".to_string()]);
        let small = collapse_short_edges(&load(&path), target, Monitor::NONE).unwrap();
        let samples = sample_surface(&small, 5000);
        let numbers = |key: &str| {
            output
                .lines()
                .filter_map(|l| l.strip_prefix(key))
                .map(|l| l.split_whitespace().map(|w| w.parse().unwrap()).collect::<Vec<f64>>())
                .collect::<Vec<_>>()
        };
        let (vertices, triangles, points) = (numbers("v "), numbers("f "), numbers("s "));
        let same_vertices = small
            .vertices()
            .iter()
            .zip(&vertices)
            .take_while(|(a, b)| a.as_dvec3().distance(DVec3::from_slice(b)) < 1e-6);
        assert_eq!(
            (same_vertices.count(), small.triangles().len()),
            (vertices.len(), triangles.len()),
            "{name}"
        );
        let same = samples
            .positions
            .iter()
            .zip(&points)
            .filter(|(a, b)| a.as_dvec3().distance(DVec3::from_slice(b)) < 1e-4);
        // Rounding can move a sample across an edge.
        assert!(same.count() >= points.len() - 5, "{name}");
    }
}

#[test]
#[ignore = "needs the reference and tools/oracle"]
fn paints_like_the_reference() {
    for (name, radius) in
        [("frog_legs.obj", 1.0), ("20mm_cube.obj", 2.0), ("extruder_idler.obj", 2.5), ("A.obj", 0.3)]
    {
        for kind in ["ball", "disc"] {
            let path = reference(name);
            let mesh = std::sync::Arc::new(load(&path));
            let bounds = mesh.bounds();
            let center = ((bounds.min + bounds.max) * 0.5).as_dvec3();
            let mut painter = Painter::new(mesh.clone(), &Paint::default());
            let mut args = vec![path.display().to_string(), kind.to_string(), radius.to_string()];
            for i in 0..12u32 {
                let t = (i as usize * 7919) % mesh.triangles().len();
                let [a, b, c] = mesh.corners(t);
                let from = (a + b + c) / 3.0;
                let to = if i % 3 == 0 { from } else { from.lerp(a, 0.7) };
                args.push(t.to_string());
                args.extend([from, to].iter().flat_map(|p| p.to_array()).map(|c| format!("{c:.9}")));
                let eye = from.as_dvec3() + 3.0 * (from.as_dvec3() - center);
                let (from, to) = (from.as_dvec3(), to.as_dvec3());
                let brush = match kind {
                    "ball" => Brush::Ball { from, to, radius },
                    _ => Brush::Disc { from, to, eye, radius },
                };
                painter.stroke(t as u32, &Stroke::new(brush, DAffine3::IDENTITY), i as u8 + 1);
            }
            let mut theirs = Paint::default();
            for line in oracle("paint.cpp", &args).lines() {
                let (triangle, text) = line.split_once(' ').unwrap();
                theirs.set_hex(triangle.parse().unwrap(), text).unwrap();
            }
            let ours = painter.paint();
            let area = |paint: &Paint| -> Vec<f64> {
                paint
                    .patches(&mesh)
                    .iter()
                    .map(|p| {
                        (0..p.mesh.triangles().len()).map(|t| 0.5 * p.mesh.area_vector(t).length()).sum()
                    })
                    .collect()
            };
            if kind == "ball" {
                assert_eq!(ours, theirs, "{name}");
            }
            let (ours, theirs) = (area(&ours), area(&theirs));
            assert_eq!(ours.len(), theirs.len());
            for (a, b) in ours.iter().zip(&theirs) {
                // The reference misses some steep triangles under a disc, and does not get to those behind them.
                assert!(a - b > -0.01 * b, "{name}: {a} is not {b}");
            }
        }
    }
}
