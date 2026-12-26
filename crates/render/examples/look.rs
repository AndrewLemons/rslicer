//! Pictures of the scene as the window shows it, without a window:
//! `cargo run -p rslicer-render --example look -- DIR [part of a name]`.

mod shared;

use std::sync::Arc;

use egui::{Color32, Pos2, Rect, pos2, vec2};
use glam::{Mat4, UVec2, Vec2, Vec3, vec3};
use rslicer_render::*;
use shared::*;

const SIZE: egui::Vec2 = vec2(1440.0, 900.0);
const SCALE: f32 = 2.0;

/// A window that only exists as a texture.
struct Window {
    ctx: egui::Context,
    state: egui_wgpu::RenderState,
}

impl Window {
    fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(instance.request_adapter(&Default::default())).expect("adapter");
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let renderer = egui_wgpu::Renderer::new(device, format, Default::default());
        let state = egui_wgpu::RenderState {
            adapter,
            instance,
            available_adapters: Vec::new(),
            device: device.clone(),
            queue: queue.clone(),
            target_format: format,
            renderer: Arc::new(egui::mutex::RwLock::new(renderer)),
        };
        Self { ctx: egui::Context::default(), state }
    }

    fn shoot(&self, path: &std::path::Path, mut ui: impl FnMut(&mut egui::Ui, &egui_wgpu::RenderState)) {
        let screen = Rect::from_min_size(Pos2::ZERO, SIZE);
        let mut input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
        input.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(SCALE);
        let mut out = self.ctx.run_ui(input, |root| ui(root, &self.state));
        let (device, queue) = (&self.state.device, &self.state.queue);
        let primitives = self.ctx.tessellate(out.shapes, SCALE);
        let pixels = [(SIZE.x * SCALE) as u32, (SIZE.y * SCALE) as u32];
        let descriptor = egui_wgpu::ScreenDescriptor { size_in_pixels: pixels, pixels_per_point: SCALE };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d { width: pixels[0], height: pixels[1], depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.state.target_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        let mut encoder = device.create_command_encoder(&Default::default());
        let mut renderer = self.state.renderer.write();
        for (id, deltas) in &out.textures_delta.set {
            deltas.iter().for_each(|delta| renderer.update_texture(device, queue, *id, delta));
        }
        out.textures_delta.clear();
        renderer.update_buffers(device, queue, &mut encoder, &primitives, &descriptor);
        {
            let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Default::default(),
                })],
                ..Default::default()
            });
            renderer.render(&mut pass.forget_lifetime(), &primitives, &descriptor);
        }
        let stride = (pixels[0] * 4).next_multiple_of(256);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: u64::from(stride * pixels[1]),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let layout =
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(stride), rows_per_image: None };
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo { buffer: &buffer, layout },
            texture.size(),
        );
        queue.submit([encoder.finish()]);
        buffer.map_async(wgpu::MapMode::Read, .., |result| result.expect("map"));
        device.poll(wgpu::PollType::wait_indefinitely()).expect("poll");
        let data = buffer.get_mapped_range(..).expect("mapped");
        let rows = data.chunks(stride as usize).flat_map(|row| &row[..pixels[0] as usize * 4]);
        let rgba: Vec<u8> = rows.copied().collect();
        image::save_buffer(path, &rgba, pixels[0], pixels[1], image::ColorType::Rgba8).expect("write");
    }
}

/// Panels where the shell has them.
fn panels() -> [Rect; 5] {
    let at = |x: f32, y: f32, w: f32, h: f32| Rect::from_min_size(pos2(x, y), vec2(w, h));
    [
        at(8.0, 8.0, 248.0, 44.0),
        at(8.0, 60.0, 248.0, 832.0),
        at(1112.0, 8.0, 320.0, 44.0),
        at(1112.0, 60.0, 320.0, 832.0),
        at(424.0, 836.0, 528.0, 56.0),
    ]
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let dir = std::path::PathBuf::from(args.get(1).expect("a folder for the pictures"));
    std::fs::create_dir_all(&dir).expect("folder");
    let wanted = args.get(2).map_or("", String::as_str);
    let (device, queue, _) = gpu();
    let window = Window::new(&device, &queue);

    let name = surface_name(&device, &queue);
    let bracket = Arc::new(bracket(&device));
    let gear = Arc::new(gear(&device));
    let vase = Arc::new(vase(&device, 180));
    let path = Arc::new(GpuToolpath::new(&device, sliced().into(), ColorMode::Feature).expect("upload"));
    let at = |mesh: &Arc<GpuMesh>, x: f32, y: f32, color| {
        Instance::new(mesh.clone(), Mat4::from_translation(vec3(x, y, 0.0)), color)
    };
    const ORANGE: [u8; 3] = [0xF0, 0x70, 0x20];
    const BONE: [u8; 3] = [0xEC, 0xE8, 0xDC];
    let objects = || {
        vec![
            Instance { selected: true, ..at(&bracket, 78.0, 150.0, ORANGE) },
            at(&gear, 150.0, 80.0, BONE),
            at(&vase, 200.0, 185.0, BONE),
        ]
    };
    let beds = |plates: usize| {
        (0..plates).map(|i| {
            let origin = Vec2::new((i % 2) as f32, -((i / 2) as f32)) * 307.0;
            bed(origin, i == 0, Some(name.clone()))
        })
    };
    let prepare = |look, plates: usize| {
        let mut scene = Scene { beds: beds(plates).collect(), instances: objects(), ..Scene::new(look) };
        if plates > 1 {
            scene.instances.push(at(&vase, 307.0 + 120.0, 130.0, [0x2F, 0x86, 0xD6]));
        }
        scene
    };
    let preview = |look, layers| Scene {
        beds: beds(2).collect(),
        toolpaths: vec![toolpath_view(path.clone(), layers)],
        ..Scene::new(look)
    };
    let plate = Aabb::new(Vec3::ZERO, vec3(256.0, 256.0, 0.0));
    let look_from = |view, orthographic| {
        let mut camera = Camera { orthographic, ..Camera::default() };
        camera.look(view);
        camera
    };
    let pictures: Vec<(&str, Box<dyn Fn(SceneLook) -> Scene>, Camera, Aabb)> = vec![
        ("prepare", Box::new(|look| prepare(look, 2)), look_from(View::Default, false), plate),
        ("top", Box::new(|look| prepare(look, 1)), look_from(View::Top, true), plate),
        ("preview", Box::new(|look| preview(look, [0, 120])), look_from(View::Default, false), plate),
        (
            "lines",
            Box::new(|look| preview(look, [0, 120])),
            look_from(View::Default, false),
            Aabb::new(vec3(100.0, 60.0, 0.0), vec3(140.0, 90.0, 24.0)),
        ),
        (
            "wrong",
            Box::new(|look| {
                let mut scene = prepare(look, 1);
                scene.instances[0].selected = false;
                scene.instances[1].is_wrong = true;
                scene.instances[2].selected = true;
                scene.instances[2].matrix = Mat4::from_translation(vec3(130.0, 160.0, 0.0));
                scene.instances[0].color = [0x18, 0x18, 0x1A];
                scene
            }),
            look_from(View::Default, false),
            Aabb::new(vec3(40.0, 40.0, 0.0), vec3(200.0, 200.0, 60.0)),
        ),
        (
            "low",
            Box::new(|look| prepare(look, 4)),
            Camera { pitch: 0.14, ..Camera::default() },
            Aabb::new(vec3(0.0, -307.0, 0.0), vec3(563.0, 256.0, 80.0)),
        ),
        (
            "plates",
            Box::new(|look| {
                let mut scene = prepare(look, 6);
                scene.instances.push(at(&gear, 128.0, -307.0 + 128.0, [0xD0, 0x30, 0x40]));
                scene
            }),
            look_from(View::Default, false),
            Aabb::new(vec3(0.0, -614.0, 0.0), vec3(563.0, 256.0, 0.0)),
        ),
    ];
    for (name, scene, camera, bounds) in &pictures {
        for (theme, look, panel) in [
            ("light", SceneLook::light(), Color32::from_rgba_unmultiplied(0xFB, 0xFB, 0xFC, 235)),
            ("dark", SceneLook::dark(), Color32::from_rgba_unmultiplied(0x1D, 0x1F, 0x23, 224)),
        ] {
            let file = format!("{name}-{theme}.png");
            if !file.contains(wanted) {
                continue;
            }
            let mut viewport = Viewport::default();
            (viewport.camera, viewport.frosts) = (*camera, true);
            window.shoot(&dir.join(file), |ui, state| {
                let rect = ui.max_rect();
                let free = Rect::from_min_max(pos2(264.0, 60.0), pos2(1104.0, 828.0));
                viewport.make_room(rect, Room::all(free), false);
                viewport.frame(bounds, 0.92, false);
                viewport.paint(ui, rect, state, scene(look));
                for place in panels() {
                    let (texture, part) = viewport.frosted(rect, place).expect("a blurred copy");
                    let shape = egui::epaint::RectShape::filled(place, 12.0, Color32::WHITE);
                    ui.painter().add(shape.with_texture(texture, part));
                    ui.painter().rect_filled(place, 12.0, panel);
                }
            });
        }
    }
    let small = Renderer::new(&device);
    let mut camera = Camera::default();
    camera.fit(&plate, 240.0 / 140.0, 0.92);
    let mut scene = prepare(SceneLook::light(), 1);
    scene.beds[0].active = false;
    let size = UVec2::new(240, 140);
    let picture = small.snapshot(&device, &queue, &scene, &camera, size).expect("picture");
    if "thumbnail.png".contains(wanted) {
        let path = dir.join("thumbnail.png");
        image::save_buffer(path, &picture.rgba, size.x, size.y, image::ColorType::Rgba8).expect("write");
    }
}
