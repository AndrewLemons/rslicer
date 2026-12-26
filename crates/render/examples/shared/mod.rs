//! Things to put on a plate, and a graphics card to look at them with.
#![allow(dead_code, reason = "each example uses its own part")]

use std::f32::consts::TAU;
use std::sync::Arc;

use glam::{UVec2, Vec2, Vec3, vec2, vec3};
use rslicer_render::*;

pub fn gpu() -> (wgpu::Device, wgpu::Queue, String) {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).expect("adapter");
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).expect("device");
    (device, queue, adapter.get_info().name)
}

/// Stacked rings of equally many points, closed at both ends.
pub fn lathe(device: &wgpu::Device, rings: &[Vec<Vec3>]) -> GpuMesh {
    let n = rings[0].len() as u32;
    let mut points: Vec<Vec3> = rings.iter().flatten().copied().collect();
    let mut triangles = Vec::new();
    for ring in 0..rings.len() as u32 - 1 {
        for i in 0..n {
            let (a, b) = (ring * n + i, ring * n + (i + 1) % n);
            triangles.extend([[a, b, b + n], [a, b + n, a + n]]);
        }
    }
    for (ring, up) in [(0, false), (rings.len() - 1, true)] {
        let middle = points.len() as u32;
        points.push(rings[ring].iter().sum::<Vec3>() / n as f32);
        for i in 0..n {
            let (a, b) = (ring as u32 * n + i, ring as u32 * n + (i + 1) % n);
            triangles.push(if up { [a, b, middle] } else { [b, a, middle] });
        }
    }
    GpuMesh::new(device, &points, &triangles).expect("upload")
}

pub fn tooth(turn: f32) -> f32 {
    34.0 + 3.6 * ((turn * TAU * 20.0).sin() * 2.6).clamp(-1.0, 1.0)
}

fn around(steps: usize, z: f32, radius: impl Fn(f32) -> f32) -> Vec<Vec3> {
    let point = |i| {
        let turn = i as f32 / steps as f32;
        (Vec2::from_angle(turn * TAU) * radius(turn)).extend(z)
    };
    (0..steps).map(point).collect()
}

pub fn gear(device: &wgpu::Device) -> GpuMesh {
    let tube = |radius: f32, z: f32| around(320, z, move |_| radius);
    // Down into a dish around the hub.
    lathe(
        device,
        &[
            around(320, 0.0, tooth),
            around(320, 32.0, tooth),
            tube(24.0, 32.0),
            tube(24.0, 24.0),
            tube(13.0, 24.0),
            tube(13.0, 32.0),
        ],
    )
}

pub fn vase_radius(turn: f32, z: f32) -> f32 {
    20.0 + 9.0 * (z * 0.042).sin() + 1.6 * ((turn + z * 0.0022) * TAU * 12.0).sin()
}

/// `steps` around and up: twice their product in triangles.
pub fn vase(device: &wgpu::Device, steps: usize) -> GpuMesh {
    let ring = |z: f32, wall: f32| around(steps, z, move |turn| vase_radius(turn, z) - wall);
    let height = |i: usize| 82.0 * i as f32 / steps as f32;
    let outside = (0..=steps).map(|i| ring(height(i), 0.0));
    let rings: Vec<_> = outside.chain([ring(82.0, 2.0), ring(40.0, 2.0), ring(4.0, 2.0)]).collect();
    lathe(device, &rings)
}

pub fn block(device: &wgpu::Device, min: Vec3, max: Vec3) -> GpuMesh {
    let ring =
        |z| vec![vec3(min.x, min.y, z), vec3(max.x, min.y, z), vec3(max.x, max.y, z), vec3(min.x, max.y, z)];
    lathe(device, &[ring(min.z), ring(max.z)])
}

pub fn bracket(device: &wgpu::Device) -> GpuMesh {
    let wedge = |x: f32| {
        let side = |x| vec![vec3(x, -12.0, 8.0), vec3(x, 22.0, 8.0), vec3(x, 22.0, 48.0)];
        lathe(device, &[side(x), side(x + 6.0)])
    };
    GpuMesh::joined(&[
        block(device, vec3(-34.0, -26.0, 0.0), vec3(34.0, 30.0, 8.0)),
        block(device, vec3(-34.0, 22.0, 8.0), vec3(34.0, 30.0, 58.0)),
        block(device, vec3(-34.0, 6.0, 52.0), vec3(34.0, 22.0, 58.0)),
        wedge(-26.0),
        wedge(20.0),
    ])
}

/// The letters that the name of a build surface needs, five by seven dots each.
const LETTERS: [(char, [u8; 7]); 9] = [
    ('T', [31, 4, 4, 4, 4, 4, 4]),
    ('E', [31, 16, 16, 30, 16, 16, 31]),
    ('X', [17, 17, 10, 4, 10, 17, 17]),
    ('U', [17, 17, 17, 17, 17, 17, 14]),
    ('R', [30, 17, 17, 30, 20, 18, 17]),
    ('D', [30, 17, 17, 17, 17, 17, 30]),
    ('P', [30, 17, 17, 30, 16, 16, 16]),
    ('I', [14, 4, 4, 4, 4, 4, 14]),
    (' ', [0; 7]),
];

pub fn surface_name(device: &wgpu::Device, queue: &wgpu::Queue) -> Arc<BedPrint> {
    const TEXT: &str = "TEXTURED PEI";
    const DOT: usize = 12;
    let (width, height) = (TEXT.len() * 6 * DOT, 7 * DOT);
    let mut ink = vec![0; width * height];
    for (i, letter) in TEXT.chars().enumerate() {
        let rows = LETTERS.iter().find(|(c, _)| *c == letter).expect("a known letter").1;
        for (y, x) in (0..height).flat_map(|y| (0..5 * DOT).map(move |x| (y, x))) {
            if rows[y / DOT] >> (4 - x / DOT) & 1 == 1 {
                ink[y * width + i * 6 * DOT + x] = 255;
            }
        }
    }
    let size = UVec2::new(width as u32, height as u32);
    BedPrint::new(device, queue, size, ink, [vec2(2.0, -5.6), vec2(48.0, -2.0)]).into()
}

pub fn bed(origin: Vec2, active: bool, print: Option<Arc<BedPrint>>) -> Bed {
    Bed { origin, size: Vec2::splat(256.0), round: false, active, excluded: None, front: 0.0, print }
}

fn line(b: &mut ToolpathBuilder, to: Vec2, z: f32, feature: Feature, kind: Kind) {
    b.push(Move { to: to.extend(z), width: 0.42, height: 0.2, speed: 120.0, feature, kind });
}

/// The gear and the vase, sliced by hand.
pub fn sliced() -> Toolpath {
    let mut b = ToolpathBuilder::new(Vec3::ZERO);
    for layer in 1..=300 {
        let z = layer as f32 * 0.2;
        b.begin_layer(z, 0.2);
        let mut ring = |center: Vec2, radius: &dyn Fn(f32) -> f32, feature| {
            for i in 0..=400 {
                let turn = i as f32 / 400.0;
                let kind = if i == 0 { Kind::Travel } else { Kind::Extrude };
                line(&mut b, center + Vec2::from_angle(turn * TAU) * radius(turn), z, feature, kind);
            }
        };
        let vase = vec2(190.0, 175.0);
        for (inset, feature) in
            [(0.8, Feature::InnerWall), (0.4, Feature::InnerWall), (0.0, Feature::OuterWall)]
        {
            ring(vase, &|turn| vase_radius(turn, z) - inset, feature);
        }
        if layer > 160 {
            continue;
        }
        let gear = vec2(100.0, 90.0);
        for (inset, feature) in
            [(0.8, Feature::InnerWall), (0.4, Feature::InnerWall), (0.0, Feature::OuterWall)]
        {
            ring(gear, &|turn| tooth(turn) - inset, feature);
            ring(gear, &|_| 13.0 + inset, feature);
        }
        let (gap, feature) =
            if layer <= 4 { (0.42, Feature::BottomSurface) } else { (4.0, Feature::SparseInfill) };
        let across = Vec2::from_angle(if layer % 2 == 0 { 0.785 } else { 2.356 });
        for row in (-(29.0 / gap) as i32)..=(29.0 / gap) as i32 {
            let off = row as f32 * gap;
            let (outer, inner) =
                ((29.4f32 * 29.4 - off * off).sqrt(), (14.0f32 * 14.0 - off * off).max(0.0).sqrt());
            let at = |along: f32| gear + across * along + across.perp() * off;
            for [from, to] in [[-outer, -inner], [inner, outer]] {
                line(&mut b, at(from), z, feature, Kind::Travel);
                line(&mut b, at(to), z, feature, Kind::Extrude);
            }
        }
    }
    b.finish()
}

pub fn toolpath_view(path: Arc<GpuToolpath>, layers: [usize; 2]) -> ToolpathView {
    ToolpathView {
        path,
        offset: Vec3::ZERO,
        layers,
        moves: usize::MAX / 2,
        visibility: Visibility::default(),
        palette: Arc::new(Feature::ALL.map(|f| FeaturePalette::default().color(f)).into()),
        focus_top: false,
        fade: 0.0,
    }
}
