//! Headless frame times and memory for a large toolpath: `cargo run --release -p rslicer-render --example bench -- 10 out.png`
//! (millions of moves, optional picture).

use std::sync::Arc;
use std::time::Instant;

use glam::{Mat4, UVec2, Vec2, Vec3};
use rslicer_render::*;

mod shared;

fn toolpath(moves: usize) -> Toolpath {
    let mut b = ToolpathBuilder::new(Vec3::ZERO);
    let layers = 500;
    let per_layer = moves / layers;
    for layer in 0..layers {
        let z = 0.2 * (layer + 1) as f32;
        b.begin_layer(z, 0.2);
        b.set_state(ToolState { fan: (layer % 100) as f32, temperature: 220.0, ..Default::default() });
        let mut push = |to: Vec3, feature, kind, speed| {
            b.push(Move { to, width: 0.42, height: 0.2, speed, feature, kind })
        };
        // Wavy concentric walls, then a serpentine infill, at the short segment lengths of organic models.
        let walls = per_layer * 6 / 10;
        for i in 0..walls {
            let ring = i * 3 / walls;
            let t = (i % (walls / 3)) as f32 / (walls / 3) as f32 * std::f32::consts::TAU;
            let r = 80.0 + 6.0 * (t * 9.0 + z * 0.1).sin() - ring as f32 * 0.42;
            let to = Vec3::new(128.0 + r * t.cos(), 128.0 + r * t.sin(), z);
            let kind = if i % (walls / 3) == 0 { Kind::Travel } else { Kind::Extrude };
            push(
                to,
                if ring == 0 { Feature::OuterWall } else { Feature::InnerWall },
                kind,
                60.0 + 140.0 * t.sin().abs(),
            );
        }
        let infill = per_layer - walls;
        for i in 0..infill {
            let t = i as f32 / infill as f32;
            let row = (t * 50.0) as i32;
            let x = (t * 50.0).fract();
            let x = if row % 2 == 0 { x } else { 1.0 - x };
            let to = Vec3::new(78.0 + x * 100.0, 78.0 + row as f32 * 2.0, z);
            push(
                to,
                if layer > layers - 6 { Feature::TopSurface } else { Feature::SparseInfill },
                Kind::Extrude,
                250.0,
            );
        }
    }
    b.finish()
}

/// Frame times of a model of 50,000 triangles in a window of 1440 by 900 points at 2x.
fn model(device: &wgpu::Device, queue: &wgpu::Queue, renderer: &Renderer) {
    let vase = Arc::new(shared::vase(device, 158));
    let mut target = renderer.target(device, UVec2::new(2880, 1800));
    let mut camera = Camera::default();
    camera.fit(&Aabb::new(Vec3::ZERO, Vec3::new(256.0, 256.0, 0.0)), 1.6, 0.92);
    let scene = |x: f32, selected| Scene {
        beds: vec![shared::bed(Vec2::ZERO, true, None)],
        instances: vec![Instance {
            selected,
            ..Instance::new(vase.clone(), Mat4::from_translation(Vec3::new(x, 128.0, 0.0)), [230, 120, 40])
        }],
        ..Scene::new(SceneLook::light())
    };
    let mut before = 0;
    for (name, selected, drags, frosts) in [
        ("50k triangles, turning", false, false, false),
        ("  + blurred copy", false, false, true),
        ("  + selected", true, false, true),
        ("  + dragged", true, true, true),
    ] {
        renderer.frost(device, &mut target, frosts.then_some(2.0), &SceneLook::light());
        let mut times = Vec::new();
        for frame in 0..80 {
            camera.yaw += 0.02;
            let scene = scene(if drags { 60.0 + frame as f32 } else { 128.0 }, selected);
            let start = Instant::now();
            renderer.render(device, queue, &scene, &camera, &target, 2.0);
            device.poll(wgpu::PollType::wait_indefinitely()).expect("poll");
            times.push(start.elapsed().as_secs_f64() * 1e3);
        }
        times.drain(..20);
        times.sort_by(f64::total_cmp);
        let memory = target.memory();
        println!(
            "{name}: median {:.2} ms, best {:.2} ms; textures {:.2} MB (+{:.2})",
            times[times.len() / 2],
            times[0],
            memory as f64 / 1e6,
            (memory - before) as f64 / 1e6
        );
        before = memory;
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let millions: f32 = args.get(1).and_then(|a| a.parse().ok()).unwrap_or(10.0);
    let (device, queue, name) = shared::gpu();
    println!("{name}");

    let start = Instant::now();
    let path = Arc::new(toolpath((millions * 1e6) as usize));
    println!("{} moves, {} layers, built in {:?}", path.len(), path.layers().len(), start.elapsed());
    println!(
        "CPU {:.1} MB ({:.1} B/move)",
        path.memory() as f64 / 1e6,
        path.memory() as f64 / path.len() as f64
    );
    let start = Instant::now();
    let gpu = Arc::new(GpuToolpath::new(&device, path.clone(), ColorMode::Feature).expect("upload"));
    println!("upload {:?}, GPU {:.1} MB", start.elapsed(), gpu.memory() as f64 / 1e6);
    let start = Instant::now();
    let speed = Arc::new(gpu.recolored(&device, ColorMode::Speed).expect("upload"));
    println!("color mode change {:?}", start.elapsed());

    let start = Instant::now();
    let renderer = Renderer::new(&device);
    println!("pipelines {:?}", start.elapsed());
    let size = UVec2::new(2880, 1800);
    let target = renderer.target(&device, size);
    model(&device, &queue, &renderer);
    let ramp: Vec<_> = (0..32).map(|i| Ramp::Viridis.color(i as f32 / 31.0)).collect();
    let features: Vec<_> = Feature::ALL.map(|f| FeaturePalette::default().color(f)).into();
    let mut camera = Camera::default();
    camera.fit(&path.bounds(), 1.5, 0.92);
    let scene = |gpu: &Arc<GpuToolpath>, layers, visibility| Scene {
        beds: vec![Bed {
            front: 0.0,
            print: None,
            origin: Vec2::ZERO,
            size: Vec2::splat(256.0),
            round: false,
            active: true,
            excluded: None,
        }],
        toolpaths: vec![ToolpathView {
            path: gpu.clone(),
            offset: Vec3::ZERO,
            layers,
            moves: usize::MAX / 2,
            visibility,
            palette: Arc::new(if gpu.mode() == ColorMode::Feature { features.clone() } else { ramp.clone() }),
            focus_top: false,
            fade: 0.0,
        }],
        ..Scene::new(SceneLook::light())
    };
    let all = Visibility::default();
    for (name, scene) in [
        ("all layers, feature", scene(&gpu, [0, 499], all)),
        ("all layers, speed", scene(&speed, [0, 499], all)),
        ("half the layers", scene(&gpu, [0, 250], all)),
        ("outer walls only", scene(&gpu, [0, 499], Visibility::only(Feature::OuterWall))),
        ("one layer", scene(&gpu, [250, 250], all)),
    ] {
        // Until the picture is finished, without a display that would round it up to its own intervals.
        let (mut times, mut on_cpu) = (Vec::new(), Vec::new());
        for frame in 0..120 {
            camera.yaw += 0.02;
            let start = Instant::now();
            renderer.render(&device, &queue, &scene, &camera, &target, 2.0);
            let encoded = start.elapsed().as_secs_f64() * 1e3;
            device.poll(wgpu::PollType::wait_indefinitely()).expect("poll");
            if frame >= 20 {
                times.push(start.elapsed().as_secs_f64() * 1e3);
                on_cpu.push(encoded);
            }
        }
        times.sort_by(f64::total_cmp);
        on_cpu.sort_by(f64::total_cmp);
        println!(
            "{name}: median {:.1} ms, 99th percentile {:.1} ms, best {:.1} ms; {:.2} ms of it on the CPU",
            times[times.len() / 2],
            times[times.len() * 99 / 100],
            times[0],
            on_cpu[on_cpu.len() / 2]
        );
    }
    if let Some(out) = args.get(2) {
        camera.look(View::Default);
        camera.fit(&path.bounds(), 1.5, 0.92);
        let image =
            renderer.snapshot(&device, &queue, &scene(&gpu, [0, 400], all), &camera, size).expect("snapshot");
        image::save_buffer(out, &image.rgba, size.x, size.y, image::ColorType::Rgba8).expect("write");
    }
}
