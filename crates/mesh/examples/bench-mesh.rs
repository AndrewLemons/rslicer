//! Times the heavy operations on big meshes. Run each in its own process to read off peak memory:
//!
//! `cargo build -p rslicer-mesh --profile fast --example bench && /usr/bin/time -l target/fast/examples/bench slice`

use std::time::Instant;

use rslicer_geometry::glam::{DAffine3, DVec3, Vec3};
use rslicer_mesh::*;

/// A sphere with ripples, so that nothing is flat or aligned. Has `4 * n²` triangles.
fn blob(n: usize) -> Mesh {
    let ball = shapes::sphere(50.0, 2 * n);
    let (mut vertices, triangles) = ball.into_parts();
    for v in &mut vertices {
        let ripple = 1.0 + 0.03 * (v.x * 0.5).sin() * (v.y * 0.4).cos() * (v.z * 0.6).sin();
        *v *= Vec3::splat(ripple);
    }
    Mesh::new(vertices, triangles).unwrap()
}

fn time<T>(what: &str, mut work: impl FnMut() -> T) -> T {
    let mut best = f64::INFINITY;
    let mut result = None;
    for _ in 0..3 {
        drop(result.take());
        let start = Instant::now();
        result = Some(work());
        best = best.min(start.elapsed().as_secs_f64() * 1e3);
    }
    println!("{what}: {best:.1} ms");
    result.unwrap()
}

/// Reads an OBJ file of triangles and splits each into four, `levels` times, as `tests/oracle/slice.cpp` does.
fn load(path: &str, levels: usize) -> Mesh {
    let text = std::fs::read_to_string(path).unwrap();
    let numbers = |tag: &'static str| text.lines().filter_map(move |l| l.strip_prefix(tag));
    let vertices = numbers("v ").map(|l| {
        let v: Vec<f32> = l.split_whitespace().take(3).map(|w| w.parse().unwrap()).collect();
        Vec3::from_slice(&v)
    });
    let triangles = numbers("f ").map(|l| {
        let mut t = l.split_whitespace().map(|w| w.split('/').next().unwrap().parse::<u32>().unwrap() - 1);
        [(); 3].map(|_| t.next().unwrap())
    });
    let mut mesh = Mesh::new(vertices.collect(), triangles.collect()).unwrap();
    for _ in 0..levels {
        let mut builder = MeshBuilder::with_capacity(mesh.triangles().len() * 4);
        for t in 0..mesh.triangles().len() {
            let [a, b, c] = mesh.corners(t);
            let [ab, bc, ca] = [a.midpoint(b), b.midpoint(c), c.midpoint(a)];
            [[a, ab, ca], [ab, b, bc], [ca, bc, c], [ab, bc, ca]]
                .into_iter()
                .for_each(|t| builder.triangle(t));
        }
        mesh = builder.build().unwrap();
    }
    mesh
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args[..] {
        ["obj", path, levels, height] => {
            let mesh = load(path, levels.parse().unwrap());
            let (bounds, height) = (mesh.bounds(), height.parse::<f64>().unwrap());
            let zs: Vec<f32> = (0..)
                .map(|i| (bounds.min.z as f64 + (i as f64 + 0.5) * height) as f32)
                .take_while(|&z| z < bounds.max.z)
                .collect();
            let params = SliceParams { closing_radius: 0.049, ..Default::default() };
            time(&format!("slice {mesh:?} into {} layers", zs.len()), || {
                slice(&mesh, &zs, &params, Monitor::NONE).unwrap()
            });
        }
        ["simplify", path, levels, target] => {
            let mesh = load(path, levels.parse().unwrap());
            let limits = Simplify { triangles: target.parse().unwrap(), ..Default::default() };
            let (out, error) = time("simplify", || simplify(&mesh, limits, Monitor::NONE).unwrap());
            println!("{mesh:?} to {out:?}, error {error}, volume {} to {}", mesh.volume(), out.volume());
        }
        [name] => run(name),
        _ => println!(
            "bench <slice|slabs|...> | obj <path> <levels> <layer height> | simplify <path> <levels> <triangles>"
        ),
    }
}

fn run(name: &str) {
    let mesh = blob(550);
    let zs: Vec<f32> = (-250..250).map(|i| i as f32 * 0.2 + 0.1).collect();
    println!("{mesh:?}");
    match name {
        "nothing" => {}
        "stats" => {
            time("bounds and stats", || *mesh.translated(DVec3::ZERO).unwrap().stats());
        }
        "split" => {
            time("split", || mesh.split());
        }
        "slice" => {
            let params = SliceParams { closing_radius: 0.049, ..Default::default() };
            time("slice into 500 layers", || slice(&mesh, &zs, &params, Monitor::NONE).unwrap());
        }
        "loops" => {
            time("slice into 500 layers of loops", || {
                slice_loops(&mesh, &zs, &DAffine3::IDENTITY, Monitor::NONE).unwrap()
            });
        }
        "slabs" => {
            time("500 slabs", || slice_slabs(&mesh, &zs, &DAffine3::IDENTITY, Monitor::NONE).unwrap());
        }
        "boolean" => {
            let other = mesh.translated(DVec3::new(20.0, 5.0, 3.0)).unwrap();
            time("union", || boolean(BooleanOp::Union, &mesh, &other, Monitor::NONE).unwrap());
        }
        "hull" => {
            time("convex hull", || mesh.convex_hull());
        }
        "cut" => {
            let plane = Plane::through(DVec3::ZERO, DVec3::new(0.1, 0.2, 1.0));
            time("cut", || cut(&mesh, plane));
        }
        "repair" => {
            // A soup without every 128th triangle.
            let soup: Vec<Vec3> = (0..mesh.triangles().len()).flat_map(|t| mesh.corners(t)).collect();
            let triangles: Vec<[u32; 3]> = (0..soup.len() as u32 / 3)
                .filter(|t| t.wrapping_mul(2_654_435_761) >> 25 != 0)
                .map(|t| [3 * t, 3 * t + 1, 3 * t + 2])
                .collect();
            let soup = Mesh::new(soup, triangles).unwrap();
            let out = time("repair", || repair(&soup, Monitor::NONE).unwrap().unwrap());
            println!("{:?}", out.report);
        }
        "simplify" => {
            let limits = Simplify { triangles: mesh.triangles().len() / 10, ..Default::default() };
            time("simplify to a tenth", || simplify(&mesh, limits, Monitor::NONE).unwrap());
        }
        "samples" => {
            time("short edges and samples", || {
                let small = collapse_short_edges(&mesh, 16_000, Monitor::NONE).unwrap();
                sample_surface(&small, 30_000)
            });
        }
        "paint" => {
            let mesh = std::sync::Arc::new(mesh);
            let mut painter = time("start painting", || Painter::new(mesh.clone(), &Paint::default()));
            let start = mesh.triangles().len() as u32 / 3;
            let at = mesh.corners(start as usize)[0].as_dvec3();
            for radius in [2.0, 10.0] {
                let stroke = Stroke::new(Brush::Ball { from: at, to: at, radius }, DAffine3::IDENTITY);
                let mut state = 0;
                time(&format!("stroke of radius {radius}"), || {
                    state += 1;
                    painter.stroke(start, &stroke, state);
                });
            }
            let stroke = Stroke::new(Brush::Heights { bottom: 10.0, top: 20.0 }, DAffine3::IDENTITY);
            time("height range", || painter.stroke(0, &stroke, 4));
            let paint = time("save", || painter.paint());
            println!("{paint:?}");
            time("load", || painter.set(&paint));
            time("patches", || paint.patches(&mesh));
            let facets = time("facets", || paint.facets(&mesh));
            time("fill", || facets.fill(0, Fill::SamePaint { max_angle: None }, None));
            time("joined patch", || facets.joined_patch(4));
        }
        // What a viewport does at each step of a stroke, on 3 million triangles.
        "brushing" => {
            let mesh = std::sync::Arc::new(blob(868));
            println!("{mesh:?}");
            let mut painter = time("start painting", || Painter::new(mesh.clone(), &Paint::default()));
            let start = mesh.triangles().len() as u32 / 3;
            let at = mesh.corners(start as usize)[0].as_dvec3();
            for angle in [0.02, 3.0] {
                let chosen = time("area to fill", || painter.smooth_area(start, angle, None));
                println!("{} triangles", chosen.len());
                time("fill", || painter.set_triangles(chosen.iter().copied(), 1));
                let steps = [false, true].into_iter().cycle();
                let mut steps = steps.map(|b| Brush::Ball { from: at, to: at, radius: 2.5 + b as u8 as f64 });
                let mut state = 1;
                let mut step = |painter: &mut Painter| {
                    state = 3 - state;
                    let stroke = Stroke::new(steps.next().unwrap(), DAffine3::IDENTITY);
                    painter.stroke(start, &stroke, state + 1);
                };
                time("step", || step(&mut painter));
                time("step, and all facets", || {
                    step(&mut painter);
                    let facets = painter.facets();
                    let painted = (0..facets.len() as u32).filter(|&f| facets.state(f) != 0);
                    painted.flat_map(|f| facets.corners(f)).collect::<Vec<Vec3>>()
                });
                time("step, and changed blocks", || {
                    let before = painter.stamps().to_vec();
                    step(&mut painter);
                    let mut corners = Vec::new();
                    for i in (0..before.len()).filter(|&i| painter.stamps()[i] != before[i]) {
                        painter.visit_block(i, |c, _| corners.extend(c));
                    }
                    corners.len() / 3
                });
                let paint = time("save", || painter.paint());
                time("load the same", || painter.set(&paint));
            }
        }
        _ => println!("no such benchmark"),
    }
}
