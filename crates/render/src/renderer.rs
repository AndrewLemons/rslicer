use bytemuck::{Pod, Zeroable};
use glam::{Mat4, UVec2, Vec3, Vec4};
use wgpu::util::DeviceExt;

use crate::toolpath::Kind;
use crate::{Camera, Instance, Scene, ToolpathView};

const COLOR: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth24PlusStencil8;
const MASK: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;
const SAMPLES: u32 = 4;

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Globals {
    clip: Mat4,
    eye: Vec4,
    back: Vec4,
    section: Vec4,
    viewport: [f32; 2],
    scale: f32,
    pad: f32,
    top: Vec4,
    bottom: Vec4,
    bed: Vec4,
    grid: Vec4,
    accent: Vec4,
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct PathGlobals {
    offset: Vec4,
    flags: [u32; 4],
    look: Vec4,
    palette: [Vec4; 64],
    kinds: [Vec4; 16],
}

/// Padded to the uniform offset alignment every adapter supports.
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct ChunkUniform {
    origin: Vec4,
    focus_from: u32,
    pad: [u32; 59],
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct BedInstance {
    rect: Vec4,
    flags: Vec4,
    excluded: Vec4,
    print: Vec4,
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct MeshInstance {
    rows: [Vec4; 3],
    color: Vec4,
    extra: Vec4,
}

fn rgb(c: [u8; 3]) -> Vec4 {
    Vec3::from(c.map(|v| v as f32 / 255.0)).extend(1.0)
}

fn kind_color(kind: Kind) -> [u8; 3] {
    match kind {
        Kind::Extrude => [128, 128, 128],
        Kind::Travel => [0x4A, 0x7F, 0xB5],
        Kind::Wipe => [0xC9, 0xB4, 0x58],
        Kind::Retract => [0xC2, 0x3B, 0x8E],
        Kind::Unretract => [0x3F, 0xA3, 0x7C],
        Kind::Seam => [0xF4, 0xF6, 0xF5],
        Kind::ToolChange => [0xD9, 0x8E, 0x32],
        Kind::ColorChange => [0xD6, 0x5A, 0x4A],
        Kind::Pause => [0xE0, 0xC2, 0x3C],
        Kind::CustomGcode => [0x8A, 0x6F, 0xC9],
    }
}

/// Textures of one viewport or thumbnail.
pub struct Target {
    size: UVec2,
    color: wgpu::Texture,
    color_view: wgpu::TextureView,
    multisampled: wgpu::TextureView,
    depth: wgpu::TextureView,
    mask: wgpu::TextureView,
    mask_group: wgpu::BindGroup,
}

impl Target {
    pub fn size(&self) -> UVec2 {
        self.size
    }

    /// The finished picture, gamma-encoded, ready for `egui_wgpu::Renderer::register_native_texture`.
    pub fn view(&self) -> &wgpu::TextureView {
        &self.color_view
    }

    /// Bytes on the GPU.
    pub fn memory(&self) -> u64 {
        // Colour and mask, then 4x colour and 4x depth-stencil, which are transient: Apple GPUs keep them in tile memory.
        let transient = if cfg!(all(target_vendor = "apple", target_arch = "aarch64")) { 0 } else { 16 + 32 };
        self.size.x as u64 * self.size.y as u64 * (4 + 1 + transient)
    }
}

/// An RGBA picture read back from the GPU.
pub struct Image {
    pub size: UVec2,
    pub rgba: Vec<u8>,
}

/// Pipelines shared by every target.
pub struct Renderer {
    globals_layout: wgpu::BindGroupLayout,
    path_layout: wgpu::BindGroupLayout,
    chunk_layout: wgpu::BindGroupLayout,
    mask_layout: wgpu::BindGroupLayout,
    print_layout: wgpu::BindGroupLayout,
    print_sampler: wgpu::Sampler,
    /// For beds with nothing printed on them.
    blank: wgpu::TextureView,
    backdrop: wgpu::RenderPipeline,
    bed: wgpu::RenderPipeline,
    bed_below: wgpu::RenderPipeline,
    shadow: wgpu::RenderPipeline,
    mesh: wgpu::RenderPipeline,
    mesh_transparent: wgpu::RenderPipeline,
    mask: wgpu::RenderPipeline,
    outline: wgpu::RenderPipeline,
    path: wgpu::RenderPipeline,
}

const MESH_LAYOUT: [Option<wgpu::VertexBufferLayout>; 2] = [
    Some(wgpu::VertexBufferLayout {
        array_stride: 12,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &wgpu::vertex_attr_array![0 => Float32x3],
    }),
    Some(wgpu::VertexBufferLayout {
        array_stride: size_of::<MeshInstance>() as u64,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &wgpu::vertex_attr_array![1 => Float32x4, 2 => Float32x4, 3 => Float32x4, 4 => Float32x4, 5 => Float32x4],
    }),
];

const BED_LAYOUT: [Option<wgpu::VertexBufferLayout>; 1] = [Some(wgpu::VertexBufferLayout {
    array_stride: size_of::<BedInstance>() as u64,
    step_mode: wgpu::VertexStepMode::Instance,
    attributes: &wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4],
})];

/// The same point buffer is bound twice, one point apart: once for where moves start and once for where they end.
const PATH_LAYOUT: [Option<wgpu::VertexBufferLayout>; 3] = [
    Some(wgpu::VertexBufferLayout {
        array_stride: 8,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &wgpu::vertex_attr_array![0 => Uint16x4],
    }),
    Some(wgpu::VertexBufferLayout {
        array_stride: 8,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &wgpu::vertex_attr_array![1 => Uint16x4],
    }),
    Some(wgpu::VertexBufferLayout {
        array_stride: 4,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &wgpu::vertex_attr_array![2 => Uint8x4],
    }),
];

struct PipelineSpec<'a> {
    label: &'a str,
    module: &'a wgpu::ShaderModule,
    layout: &'a wgpu::PipelineLayout,
    entries: [&'a str; 2],
    buffers: &'a [Option<wgpu::VertexBufferLayout<'a>>],
    topology: wgpu::PrimitiveTopology,
    depth: Option<wgpu::DepthStencilState>,
    blend: bool,
    format: wgpu::TextureFormat,
    samples: u32,
}

impl PipelineSpec<'_> {
    fn build(self, device: &wgpu::Device) -> wgpu::RenderPipeline {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(self.label),
            layout: Some(self.layout),
            vertex: wgpu::VertexState {
                module: self.module,
                entry_point: Some(self.entries[0]),
                compilation_options: Default::default(),
                buffers: self.buffers,
            },
            primitive: wgpu::PrimitiveState { topology: self.topology, ..Default::default() },
            depth_stencil: self.depth,
            multisample: wgpu::MultisampleState { count: self.samples, ..Default::default() },
            fragment: Some(wgpu::FragmentState {
                module: self.module,
                entry_point: Some(self.entries[1]),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: self.format,
                    blend: self.blend.then_some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        })
    }
}

fn depth_state(
    write: bool,
    test: bool,
    stencil: Option<(wgpu::CompareFunction, wgpu::StencilOperation)>,
) -> wgpu::DepthStencilState {
    let face = stencil.map_or(wgpu::StencilFaceState::IGNORE, |(compare, pass_op)| wgpu::StencilFaceState {
        compare,
        pass_op,
        ..wgpu::StencilFaceState::IGNORE
    });
    let compare = if test { wgpu::CompareFunction::GreaterEqual } else { wgpu::CompareFunction::Always };
    wgpu::DepthStencilState {
        format: DEPTH,
        depth_write_enabled: Some(write),
        depth_compare: Some(compare),
        stencil: wgpu::StencilState { front: face, back: face, read_mask: 0xFF, write_mask: 0xFF },
        bias: wgpu::DepthBiasState::default(),
    }
}

impl Renderer {
    pub fn new(device: &wgpu::Device) -> Self {
        let uniform = |label: &str, dynamic: bool| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: dynamic,
                        min_binding_size: None,
                    },
                    count: None,
                }],
            })
        };
        let globals_layout = uniform("globals", false);
        let path_layout = uniform("toolpath", false);
        let chunk_layout = uniform("toolpath chunk", true);
        let mask_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("selection mask"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let print_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("bed print"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        // Lettering is mostly seen at a flat angle.
        let print_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("bed print"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp: 8,
            ..Default::default()
        });
        // Textures start out as zeros.
        let blank = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("nothing"),
            size: wgpu::Extent3d::default(),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let shader = |label: &str, body: &str| {
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl([include_str!("shaders/common.wgsl"), body].concat().into()),
            })
        };
        let scene = shader("scene", include_str!("shaders/scene.wgsl"));
        let outline = shader("outline", include_str!("shaders/outline.wgsl"));
        let path = shader("toolpath", include_str!("shaders/toolpath.wgsl"));
        let layout = |groups: &[Option<&wgpu::BindGroupLayout>]| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: None,
                bind_group_layouts: groups,
                immediate_size: 0,
            })
        };
        let plain = layout(&[Some(&globals_layout)]);
        let printed = layout(&[Some(&globals_layout), Some(&print_layout)]);
        let masked = layout(&[Some(&globals_layout), Some(&mask_layout)]);
        let pathed = layout(&[Some(&globals_layout), Some(&path_layout), Some(&chunk_layout)]);

        use wgpu::CompareFunction::Equal;
        use wgpu::PrimitiveTopology::{TriangleList, TriangleStrip};
        use wgpu::StencilOperation::{IncrementClamp, Replace};
        let spec = |label, entries, buffers, topology, depth, blend| PipelineSpec {
            label,
            module: &scene,
            layout: &plain,
            entries,
            buffers,
            topology,
            depth: Some(depth),
            blend,
            format: COLOR,
            samples: SAMPLES,
        };
        let bed = |label, depth| PipelineSpec {
            layout: &printed,
            ..spec(label, ["bed_vs", "bed_fs"], &BED_LAYOUT, TriangleStrip, depth, true)
        };
        let bed_stencil = Some((wgpu::CompareFunction::Always, Replace));
        Self {
            backdrop: spec(
                "backdrop",
                ["backdrop_vs", "backdrop_fs"],
                &[],
                TriangleList,
                depth_state(false, false, None),
                false,
            )
            .build(device),
            bed: bed("bed", depth_state(true, true, bed_stencil)).build(device),
            bed_below: bed("bed from below", depth_state(false, true, None)).build(device),
            shadow: spec(
                "shadow",
                ["shadow_vs", "shadow_fs"],
                &MESH_LAYOUT,
                TriangleList,
                depth_state(false, true, Some((Equal, IncrementClamp))),
                true,
            )
            .build(device),
            mesh: spec(
                "mesh",
                ["mesh_vs", "mesh_fs"],
                &MESH_LAYOUT,
                TriangleList,
                depth_state(true, true, None),
                false,
            )
            .build(device),
            mesh_transparent: spec(
                "glass",
                ["mesh_vs", "mesh_fs"],
                &MESH_LAYOUT,
                TriangleList,
                depth_state(false, true, None),
                true,
            )
            .build(device),
            mask: PipelineSpec {
                depth: None,
                format: MASK,
                samples: 1,
                ..spec(
                    "mask",
                    ["mesh_vs", "mask_fs"],
                    &MESH_LAYOUT,
                    TriangleList,
                    depth_state(false, false, None),
                    false,
                )
            }
            .build(device),
            outline: PipelineSpec {
                label: "outline",
                module: &outline,
                layout: &masked,
                entries: ["outline_vs", "outline_fs"],
                buffers: &[],
                topology: TriangleList,
                depth: None,
                blend: true,
                format: COLOR,
                samples: 1,
            }
            .build(device),
            path: PipelineSpec {
                label: "toolpath",
                module: &path,
                layout: &pathed,
                entries: ["path_vs", "path_fs"],
                buffers: &PATH_LAYOUT,
                topology: TriangleStrip,
                depth: Some(depth_state(true, true, None)),
                blend: false,
                format: COLOR,
                samples: SAMPLES,
            }
            .build(device),
            globals_layout,
            path_layout,
            chunk_layout,
            mask_layout,
            print_layout,
            print_sampler,
            blank: blank.create_view(&Default::default()),
        }
    }

    pub fn target(&self, device: &wgpu::Device, size: UVec2) -> Target {
        let size = size.clamp(UVec2::ONE, UVec2::splat(device.limits().max_texture_dimension_2d));
        let texture = |label, format, samples, usage| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width: size.x, height: size.y, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: samples,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            })
        };
        use wgpu::TextureUsages as Usage;
        let attachment = Usage::RENDER_ATTACHMENT;
        // Never read after the pass, so tile-based GPUs need not back them with memory at all.
        let transient = attachment | Usage::TRANSIENT_ATTACHMENT;
        let view = |t: &wgpu::Texture| t.create_view(&Default::default());
        let color = texture("viewport", COLOR, 1, attachment | Usage::TEXTURE_BINDING | Usage::COPY_SRC);
        let mask = view(&texture("mask", MASK, 1, attachment | Usage::TEXTURE_BINDING));
        let mask_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("mask"),
            layout: &self.mask_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&mask),
            }],
        });
        Target {
            size,
            color_view: view(&color),
            color,
            multisampled: view(&texture("viewport 4x", COLOR, SAMPLES, transient)),
            depth: view(&texture("depth", DEPTH, SAMPLES, transient)),
            mask,
            mask_group,
        }
    }

    /// Records and submits one picture. `scale` is pixels per point.
    pub fn render(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &Scene,
        camera: &Camera,
        target: &Target,
        scale: f32,
    ) -> wgpu::SubmissionIndex {
        let size = target.size.as_vec2();
        let below = camera.backward().z < 0.0;
        let b = &scene.backdrop;
        let globals = Globals {
            clip: camera.matrix(size.x / size.y),
            eye: camera.eye().extend(if camera.orthographic { 1.0 } else { 0.0 }),
            back: camera.backward().extend({
                // At unit depth in perspective, everywhere in orthographic.
                let at = if camera.orthographic { camera.target } else { camera.eye() - camera.backward() };
                camera.mm_per_point(at, size.y)
            }),
            section: scene.section.map_or(Vec4::ZERO, |s| s.normal.extend(s.normal.dot(s.point))),
            viewport: size.into(),
            scale,
            pad: 0.0,
            top: rgb(b.top),
            bottom: rgb(b.bottom),
            bed: rgb(b.bed),
            grid: rgb(b.grid),
            accent: rgb(b.accent),
        };
        let buffer = |label: &str, contents: &[u8], usage| {
            // wgpu rejects empty buffers, and an empty scene is normal.
            let contents = if contents.is_empty() { &[0u8; 16] } else { contents };
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents,
                usage,
            })
        };
        let uniform_group = |layout, contents: &[u8], binding_size: Option<u64>| {
            let buffer = buffer("uniforms", contents, wgpu::BufferUsages::UNIFORM);
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &buffer,
                        offset: 0,
                        size: binding_size.and_then(wgpu::BufferSize::new),
                    }),
                }],
            })
        };
        let globals = uniform_group(&self.globals_layout, bytemuck::bytes_of(&globals), None);
        let beds: Vec<BedInstance> = scene
            .beds
            .iter()
            .map(|bed| BedInstance {
                rect: Vec4::new(bed.origin.x, bed.origin.y, bed.size.x, bed.size.y),
                flags: Vec4::new(bed.round as u8 as f32, bed.active as u8 as f32, bed.front, 0.0),
                excluded: bed.excluded.map_or(Vec4::ZERO, |[a, b]| Vec4::new(a.x, a.y, b.x, b.y)),
                print: bed.print.as_ref().map_or(Vec4::ONE, |print| {
                    let [a, b] = print.rect;
                    Vec4::new(a.x, a.y, b.x, b.y)
                }),
            })
            .collect();
        let bed_buffer = buffer("beds", bytemuck::cast_slice(&beds), wgpu::BufferUsages::VERTEX);
        let prints: Vec<_> = scene
            .beds
            .iter()
            .map(|bed| {
                let view = bed.print.as_ref().map_or(&self.blank, |print| &print.view);
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("bed print"),
                    layout: &self.print_layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::Sampler(&self.print_sampler),
                        },
                    ],
                })
            })
            .collect();
        let meshes: Vec<MeshInstance> = scene.instances.iter().map(mesh_instance).collect();
        let mesh_buffer = buffer("mesh instances", bytemuck::cast_slice(&meshes), wgpu::BufferUsages::VERTEX);

        let paths: Vec<_> = scene
            .toolpaths
            .iter()
            .filter(|view| !view.path.chunks.is_empty())
            .map(|view| {
                let (globals, chunks, draws) = prepare_path(view);
                let globals = uniform_group(&self.path_layout, bytemuck::bytes_of(&globals), None);
                let size = size_of::<ChunkUniform>() as u64;
                (
                    view,
                    globals,
                    uniform_group(&self.chunk_layout, bytemuck::cast_slice(&chunks), Some(size)),
                    draws,
                )
            })
            .collect();

        let mut encoder =
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("viewport") });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("scene"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target.multisampled,
                    depth_slice: None,
                    resolve_target: Some(&target.color_view),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Discard,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &target.depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(0.0),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(0),
                        store: wgpu::StoreOp::Discard,
                    }),
                }),
                ..Default::default()
            });
            pass.set_bind_group(0, &globals, &[]);
            pass.set_pipeline(&self.backdrop);
            pass.draw(0..3, 0..1);
            let draw_beds = |pass: &mut wgpu::RenderPass, pipeline| {
                if !beds.is_empty() {
                    pass.set_pipeline(pipeline);
                    pass.set_stencil_reference(1);
                    pass.set_vertex_buffer(0, bed_buffer.slice(..));
                    for (i, print) in (0u32..).zip(&prints) {
                        pass.set_bind_group(1, print, &[]);
                        pass.draw(0..4, i..i + 1);
                    }
                }
            };
            let draw_meshes = |pass: &mut wgpu::RenderPass, pipeline, wanted: &dyn Fn(&Instance) -> bool| {
                pass.set_pipeline(pipeline);
                pass.set_vertex_buffer(1, mesh_buffer.slice(..));
                for (i, instance) in
                    (0u32..).zip(&scene.instances).filter(|(_, m)| m.mesh.count > 0 && wanted(m))
                {
                    pass.set_vertex_buffer(0, instance.mesh.vertices.slice(..));
                    pass.set_index_buffer(instance.mesh.indices.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..instance.mesh.count, 0, i..i + 1);
                }
            };
            if !below {
                draw_beds(&mut pass, &self.bed);
                draw_meshes(&mut pass, &self.shadow, &|m| m.opacity >= 1.0 && !m.skin);
            }
            draw_meshes(&mut pass, &self.mesh, &|m| m.opacity >= 1.0);
            pass.set_pipeline(&self.path);
            for (view, globals, chunk_group, draws) in &paths {
                pass.set_bind_group(1, globals, &[]);
                // Nearest layers first, so hidden lines fail the depth test early.
                let mut order: Vec<_> = draws.iter().enumerate().collect();
                if !below {
                    order.reverse();
                }
                for (i, (chunk, range)) in order {
                    let chunk = &view.path.chunks[*chunk];
                    pass.set_bind_group(2, chunk_group, &[(i * size_of::<ChunkUniform>()) as u32]);
                    pass.set_vertex_buffer(0, chunk.points.slice(..chunk.count as u64 * 8));
                    pass.set_vertex_buffer(1, chunk.points.slice(8..));
                    pass.set_vertex_buffer(2, chunk.attributes.slice(..));
                    pass.draw(0..4, range.clone());
                }
            }
            if below {
                draw_beds(&mut pass, &self.bed_below);
            }
            draw_meshes(&mut pass, &self.mesh_transparent, &|m| m.opacity < 1.0);
        }
        if scene.instances.iter().any(|i| i.selected) {
            let flat = |view, load| wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load, store: wgpu::StoreOp::Store },
            };
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("selection mask"),
                    color_attachments: &[Some(flat(&target.mask, wgpu::LoadOp::Clear(wgpu::Color::BLACK)))],
                    ..Default::default()
                });
                pass.set_bind_group(0, &globals, &[]);
                pass.set_pipeline(&self.mask);
                pass.set_vertex_buffer(1, mesh_buffer.slice(..));
                for (i, instance) in
                    (0u32..).zip(&scene.instances).filter(|(_, m)| m.selected && m.mesh.count > 0)
                {
                    pass.set_vertex_buffer(0, instance.mesh.vertices.slice(..));
                    pass.set_index_buffer(instance.mesh.indices.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..instance.mesh.count, 0, i..i + 1);
                }
            }
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("outline"),
                color_attachments: &[Some(flat(&target.color_view, wgpu::LoadOp::Load))],
                ..Default::default()
            });
            pass.set_bind_group(0, &globals, &[]);
            pass.set_bind_group(1, &target.mask_group, &[]);
            pass.set_pipeline(&self.outline);
            pass.draw(0..3, 0..1);
        }
        queue.submit([encoder.finish()])
    }

    /// Renders off screen and reads the pixels back. Blocks until the GPU is done, so call it from a worker.
    pub fn snapshot(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &Scene,
        camera: &Camera,
        size: UVec2,
    ) -> Option<Image> {
        let target = self.target(device, size);
        self.render(device, queue, scene, camera, &target, 1.0);
        read_back(device, queue, &target)
    }
}

pub(crate) fn read_back(device: &wgpu::Device, queue: &wgpu::Queue, target: &Target) -> Option<Image> {
    let size = target.size;
    let stride = (size.x * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("read back"),
        size: (stride * size.y) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        target.color.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(stride),
                rows_per_image: None,
            },
        },
        target.color.size(),
    );
    queue.submit([encoder.finish()]);
    let (send, receive) = std::sync::mpsc::channel();
    buffer.map_async(wgpu::MapMode::Read, .., move |result| _ = send.send(result));
    device.poll(wgpu::PollType::wait_indefinitely()).ok()?;
    receive.recv().ok()?.ok()?;
    let data = buffer.get_mapped_range(..).ok()?;
    let rgba = data.chunks(stride as usize).flat_map(|row| &row[..size.x as usize * 4]).copied().collect();
    Some(Image { size, rgba })
}

fn mesh_instance(instance: &Instance) -> MeshInstance {
    let m = instance.matrix.transpose();
    // The normal of a face `a` degrees from vertical points down by sin(a).
    let overhang = instance.overhang_angle.map_or(-2.0, |a| -a.to_radians().sin());
    MeshInstance {
        rows: [m.x_axis, m.y_axis, m.z_axis],
        color: rgb(instance.color).truncate().extend(instance.opacity),
        extra: {
            let [bottom, top] = instance.band.unwrap_or_default();
            Vec4::new(overhang, instance.skin as u8 as f32, bottom, top)
        },
    }
}

type PathDraw = (usize, std::ops::Range<u32>);

fn prepare_path(view: &ToolpathView) -> (PathGlobals, Vec<ChunkUniform>, Vec<PathDraw>) {
    let path = &view.path;
    let source = path.source();
    let last_layer = source.layers().len().saturating_sub(1);
    let [low, high] = view.layers.map(|l| l.min(last_layer));
    let top = source.layer_moves(high);
    let shown = source.layer_moves(low).start..(top.start + view.moves).min(top.end);
    let mut globals = PathGlobals {
        offset: view.offset.extend(0.0),
        flags: [0, 0, path.mode.is_categorical() as u32, view.palette.len().clamp(2, 64) as u32],
        look: Vec4::new(view.fade, 0.0, 0.0, 0.0),
        palette: [Vec4::ONE; 64],
        kinds: [Vec4::ONE; 16],
    };
    [globals.flags[0], globals.flags[1]] = view.visibility.masks();
    for (slot, &color) in globals.palette.iter_mut().zip(view.palette.iter()) {
        *slot = rgb(color);
    }
    for kind in Kind::ALL {
        globals.kinds[kind as usize] = rgb(kind_color(kind));
    }
    let mut chunks = Vec::new();
    let mut draws = Vec::new();
    for (index, chunk) in path.chunks.iter().enumerate() {
        let within = |at: usize| at.saturating_sub(chunk.first).min(chunk.count) as u32;
        let range = within(shown.start)..within(shown.end);
        if range.is_empty() {
            continue;
        }
        chunks.push(ChunkUniform {
            origin: chunk.origin.extend(chunk.step),
            focus_from: if view.focus_top { within(top.start) } else { 0 },
            pad: [0; 59],
        });
        draws.push((index, range));
    }
    (globals, chunks, draws)
}
