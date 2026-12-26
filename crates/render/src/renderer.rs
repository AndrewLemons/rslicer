use std::sync::{Mutex, OnceLock, PoisonError};

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, UVec2, Vec2, Vec3, Vec4};
use wgpu::util::DeviceExt;

use crate::blur::{Blurring, Frosted};
use crate::shadow::{Ground, casting_layers, plate_area};
use crate::toolpath::Kind;
use crate::{Aabb, Bed, Camera, Hatch, Instance, Scene, SceneLook, ToolpathView};

const COLOR: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const MASK: wgpu::TextureFormat = wgpu::TextureFormat::Rg8Unorm;
const SHADOW: wgpu::TextureFormat = wgpu::TextureFormat::Rg8Unorm;
/// Heights above the plate, mm.
const TOPS: wgpu::TextureFormat = wgpu::TextureFormat::R16Float;
const SAMPLES: u32 = 4;

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Globals {
    clip: Mat4,
    eye: Vec4,
    back: Vec4,
    section: Vec4,
    fade: Vec4,
    viewport: [f32; 2],
    scale: f32,
    shadow: f32,
    top: Vec4,
    bottom: Vec4,
    plate: Vec4,
    grid: Vec4,
    text: Vec4,
    outline: Vec4,
    wrong: Vec4,
}

impl Globals {
    /// A camera with nothing special about it. The rest is set by the caller.
    fn new(look: &SceneLook) -> Self {
        Self {
            shadow: look.shadow,
            top: rgb(look.top),
            bottom: rgb(look.bottom),
            plate: rgb(look.plate),
            grid: rgb(look.grid),
            text: rgb(look.text),
            outline: rgb(look.outline),
            wrong: rgb(look.wrong),
            ..Self::zeroed()
        }
    }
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
    more: Vec4,
    hatch: [Vec4; 2],
}

fn rgb(c: [u8; 3]) -> Vec4 {
    Vec3::from(c.map(|v| v as f32 / 255.0)).extend(1.0)
}

/// Textures of one viewport or thumbnail.
pub struct Target {
    size: UVec2,
    color: wgpu::Texture,
    color_view: wgpu::TextureView,
    multisampled: wgpu::TextureView,
    depth: wgpu::TextureView,
    /// Made when something is first outlined.
    mask: OnceLock<Mask>,
    /// Shadows on the plates of the scene that was last drawn here, in their order.
    grounds: Mutex<Vec<Ground>>,
    frosted: Option<Frosted>,
}

struct Mask {
    view: wgpu::TextureView,
    multisampled: wgpu::TextureView,
    group: wgpu::BindGroup,
}

/// Bytes per pixel of textures with four samples that are never read after their pass. Apple GPUs keep them in tile memory.
const fn transient(bytes: u64) -> u64 {
    if cfg!(all(target_vendor = "apple", target_arch = "aarch64")) { 0 } else { bytes }
}

impl Target {
    pub fn size(&self) -> UVec2 {
        self.size
    }

    /// The finished picture, gamma-encoded, ready for `egui_wgpu::Renderer::register_native_texture`.
    pub fn view(&self) -> &wgpu::TextureView {
        &self.color_view
    }

    /// A small, blurred copy of the finished picture, to be drawn with linear filtering. Up to date after each
    /// [`Renderer::render`]. `None` unless [`Renderer::frost`] asked for it.
    pub fn frosted(&self) -> Option<&wgpu::TextureView> {
        self.frosted.as_ref().map(|frosted| &frosted.view)
    }

    /// Bytes on the GPU.
    pub fn memory(&self) -> u64 {
        let pixels = u64::from(self.size.x) * u64::from(self.size.y);
        let grounds = self.grounds.lock().unwrap_or_else(PoisonError::into_inner);
        pixels * (4 + transient(16 + 16))
            + self.mask.get().map_or(0, |_| pixels * (2 + transient(8)))
            + self.frosted.as_ref().map_or(0, Frosted::memory)
            + grounds.iter().map(Ground::memory).sum::<u64>()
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
    wall: wgpu::RenderPipeline,
    floor: wgpu::RenderPipeline,
    mesh: wgpu::RenderPipeline,
    mesh_transparent: wgpu::RenderPipeline,
    ghost: wgpu::RenderPipeline,
    footprint: wgpu::RenderPipeline,
    path_footprint: wgpu::RenderPipeline,
    tops: wgpu::RenderPipeline,
    occluder: wgpu::RenderPipeline,
    mask_hidden: wgpu::RenderPipeline,
    mask: wgpu::RenderPipeline,
    outline: wgpu::RenderPipeline,
    /// Toolpaths: all of them at once where something is cut away, or else moves and events on their own.
    path: wgpu::RenderPipeline,
    moves: wgpu::RenderPipeline,
    events: wgpu::RenderPipeline,
    shadows: Blurring,
    heights: Blurring,
    frosting: Blurring,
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
        attributes: &wgpu::vertex_attr_array![1 => Float32x4, 2 => Float32x4, 3 => Float32x4, 4 => Float32x4, 5 => Float32x4, 6 => Float32x4, 7 => Float32x4, 8 => Float32x4],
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
    blend: Option<wgpu::BlendState>,
    write: wgpu::ColorWrites,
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
                    blend: self.blend,
                    write_mask: self.write,
                })],
            }),
            multiview_mask: None,
            cache: None,
        })
    }
}

const OVER: Option<wgpu::BlendState> = Some(wgpu::BlendState::ALPHA_BLENDING);

/// Keeps the largest value of each channel.
const MOST: Option<wgpu::BlendState> = {
    let most = wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::One,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Max,
    };
    Some(wgpu::BlendState { color: most, alpha: most })
};

fn depth_state(write: bool, test: bool) -> wgpu::DepthStencilState {
    let compare = if test { wgpu::CompareFunction::GreaterEqual } else { wgpu::CompareFunction::Always };
    wgpu::DepthStencilState {
        format: DEPTH,
        depth_write_enabled: Some(write),
        depth_compare: Some(compare),
        stencil: wgpu::StencilState::default(),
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
        let picture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let print_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("bed print"),
            entries: &[
                picture(0),
                picture(2),
                picture(3),
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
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
            format: SHADOW,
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

        use wgpu::ColorWrites;
        use wgpu::PrimitiveTopology::{TriangleList, TriangleStrip};
        let spec = |label, entries, buffers, topology, depth, blend| PipelineSpec {
            label,
            module: &scene,
            layout: &plain,
            entries,
            buffers,
            topology,
            depth: Some(depth),
            blend,
            write: ColorWrites::ALL,
            format: COLOR,
            samples: SAMPLES,
        };
        let bed = |label, depth| PipelineSpec {
            layout: &printed,
            ..spec(label, ["bed_vs", "bed_fs"], &BED_LAYOUT, TriangleStrip, depth, OVER)
        };
        let mesh = |label, fragment, depth, blend| {
            spec(label, ["mesh_vs", fragment], &MESH_LAYOUT, TriangleList, depth, blend)
        };
        // Also looks at what stands around on the plate.
        let lit =
            |label, depth, blend| PipelineSpec { layout: &printed, ..mesh(label, "mesh_fs", depth, blend) };
        let mask = |label, fragment, depth, write| PipelineSpec {
            format: MASK,
            write,
            ..mesh(label, fragment, depth, MOST)
        };
        let path_spec = |label, stages| PipelineSpec {
            module: &path,
            layout: &pathed,
            ..spec(label, stages, &PATH_LAYOUT, TriangleStrip, depth_state(true, true), None)
        };
        let footprint = |spec| PipelineSpec { depth: None, blend: MOST, format: SHADOW, samples: 1, ..spec };
        Self {
            backdrop: spec(
                "backdrop",
                ["backdrop_vs", "backdrop_fs"],
                &[],
                TriangleList,
                depth_state(false, false),
                None,
            )
            .build(device),
            bed: bed("bed", depth_state(true, true)).build(device),
            bed_below: bed("bed from below", depth_state(false, true)).build(device),
            wall: spec(
                "side of a bed",
                ["wall_vs", "wall_fs"],
                &BED_LAYOUT,
                TriangleStrip,
                depth_state(true, true),
                OVER,
            )
            .build(device),
            floor: spec(
                "below a bed",
                ["floor_vs", "floor_fs"],
                &BED_LAYOUT,
                TriangleStrip,
                depth_state(false, false),
                OVER,
            )
            .build(device),
            mesh: lit("mesh", depth_state(true, true), None).build(device),
            mesh_transparent: lit("glass", depth_state(false, true), OVER).build(device),
            ghost: lit("ghost", depth_state(false, false), OVER).build(device),
            footprint: footprint(mesh("footprint", "footprint_fs", depth_state(false, false), None))
                .build(device),
            tops: PipelineSpec {
                format: TOPS,
                ..footprint(mesh("tops", "tops_fs", depth_state(false, false), None))
            }
            .build(device),
            path_footprint: footprint(path_spec("toolpath footprint", ["path_vs", "path_footprint_fs"]))
                .build(device),
            occluder: mask(
                "in front of a selection",
                "mask_fs",
                depth_state(true, true),
                ColorWrites::empty(),
            )
            .build(device),
            mask_hidden: mask(
                "hidden selection",
                "mask_hidden_fs",
                depth_state(false, false),
                ColorWrites::ALL,
            )
            .build(device),
            mask: mask("selection", "mask_fs", depth_state(false, true), ColorWrites::ALL).build(device),
            outline: PipelineSpec {
                label: "outline",
                module: &outline,
                layout: &masked,
                entries: ["outline_vs", "outline_fs"],
                buffers: &[],
                topology: TriangleList,
                depth: None,
                blend: OVER,
                write: ColorWrites::ALL,
                format: COLOR,
                samples: 1,
            }
            .build(device),
            path: path_spec("toolpath with a section", ["path_vs", "path_fs"]).build(device),
            moves: path_spec("moves", ["moves_vs", "moves_fs"]).build(device),
            events: path_spec("events", ["events_vs", "path_fs"]).build(device),
            shadows: Blurring::new(device, SHADOW),
            heights: Blurring::new(device, TOPS),
            frosting: Blurring::new(device, COLOR),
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
        use wgpu::TextureUsages as Usage;
        let color = texture(
            device,
            "viewport",
            size,
            COLOR,
            1,
            Usage::RENDER_ATTACHMENT | Usage::TEXTURE_BINDING | Usage::COPY_SRC,
        );
        let view = |t: &wgpu::Texture| t.create_view(&Default::default());
        Target {
            size,
            color_view: view(&color),
            color,
            multisampled: view(&texture(device, "viewport 4x", size, COLOR, SAMPLES, TRANSIENT)),
            depth: view(&texture(device, "depth", size, DEPTH, SAMPLES, TRANSIENT)),
            mask: OnceLock::new(),
            grounds: Mutex::default(),
            frosted: None,
        }
    }

    fn mask(&self, device: &wgpu::Device, size: UVec2) -> Mask {
        use wgpu::TextureUsages as Usage;
        let view = |label, samples, usage| {
            texture(device, label, size, MASK, samples, usage).create_view(&Default::default())
        };
        let resolved = view("mask", 1, Usage::RENDER_ATTACHMENT | Usage::TEXTURE_BINDING);
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("mask"),
            layout: &self.mask_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&resolved),
            }],
        });
        Mask { view: resolved, multisampled: view("mask 4x", SAMPLES, TRANSIENT), group }
    }

    /// Keeps a blurred copy of `target` for panels to rest on, or not. `scale` is pixels per point, `look` that of the scene. Allocates only when
    /// that changes; the copy itself is made by [`Renderer::render`]. Returns whether [`Target::frosted`] is another
    /// texture now.
    pub fn frost(
        &self,
        device: &wgpu::Device,
        target: &mut Target,
        scale: Option<f32>,
        look: &SceneLook,
    ) -> bool {
        let rest = (rgb(look.top) + rgb(look.bottom)) / 2.0;
        if target.frosted.as_ref().map(|frosted| (frosted.scale, frosted.rest))
            == scale.map(|scale| (scale, rest))
        {
            return false;
        }
        target.frosted = scale
            .map(|scale| Frosted::new(device, &self.frosting, &target.color_view, target.size, scale, rest));
        true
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
        let look = scene.look;
        let clip = camera.matrix(size.x / size.y);
        let section = scene.section.map_or(Vec4::ZERO, |s| s.normal.extend(s.normal.dot(s.point)));
        let globals = Globals {
            clip,
            eye: camera.eye().extend(if camera.orthographic { 1.0 } else { 0.0 }),
            back: camera.backward().extend({
                // At unit depth in perspective, everywhere in orthographic.
                let at = if camera.orthographic { camera.target } else { camera.eye() - camera.backward() };
                camera.mm_per_point(at, size.y)
            }),
            section,
            viewport: size.into(),
            scale,
            ..Globals::new(&look)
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
        // With no plate chosen, as in small pictures, all are equal.
        let dimmed: Vec<&Bed> = match scene.beds.iter().any(|bed| bed.active) {
            true => scene.beds.iter().filter(|bed| !bed.active).collect(),
            false => Vec::new(),
        };
        let beds: Vec<BedInstance> = scene
            .beds
            .iter()
            .map(|bed| BedInstance {
                rect: Vec4::new(bed.origin.x, bed.origin.y, bed.size.x, bed.size.y),
                flags: Vec4::new(
                    f32::from(bed.round),
                    f32::from(!dimmed.is_empty() && !bed.active),
                    bed.front,
                    0.0,
                ),
                excluded: bed.excluded.map_or(Vec4::ZERO, |[a, b]| Vec4::new(a.x, a.y, b.x, b.y)),
                print: bed.print.as_ref().map_or(Vec4::new(0.0, 0.0, 1.0, 1.0), |print| {
                    let [a, b] = print.rect;
                    Vec4::new(a.x, a.y, b.x, b.y)
                }),
            })
            .collect();
        let bed_buffer = buffer("beds", bytemuck::cast_slice(&beds), wgpu::BufferUsages::VERTEX);
        let bounds: Vec<Aabb> =
            scene.instances.iter().map(|i| i.mesh.bounds().transformed(&i.matrix)).collect();
        let meshes: Vec<MeshInstance> = scene
            .instances
            .iter()
            .zip(&bounds)
            .map(|(instance, bounds)| {
                let middle = bounds.center().truncate();
                let is_aside = dimmed.iter().any(|bed| {
                    let [min, max] = plate_area(bed);
                    middle.cmpge(min).all() && middle.cmple(max).all()
                });
                mesh_instance(instance, is_aside)
            })
            .collect();
        let mesh_buffer = buffer("mesh instances", bytemuck::cast_slice(&meshes), wgpu::BufferUsages::VERTEX);
        let draw_meshes = |pass: &mut wgpu::RenderPass, pipeline, wanted: &dyn Fn(usize) -> bool| {
            pass.set_pipeline(pipeline);
            pass.set_vertex_buffer(1, mesh_buffer.slice(..));
            for (i, instance) in scene.instances.iter().enumerate().filter(|(i, _)| wanted(*i)) {
                instance.mesh.draw(pass, i as u32);
            }
        };

        let paths: Vec<_> = scene
            .toolpaths
            .iter()
            .map(|view| {
                let (globals, chunks, draws) = prepare_path(view);
                let globals = uniform_group(&self.path_layout, bytemuck::bytes_of(&globals), None);
                let size = size_of::<ChunkUniform>() as u64;
                let chunks = uniform_group(&self.chunk_layout, bytemuck::cast_slice(&chunks), Some(size));
                (view, globals, chunks, draws)
            })
            .collect();

        let mut encoder =
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("viewport") });

        let mut grounds = target.grounds.lock().unwrap_or_else(PoisonError::into_inner);
        grounds.resize_with(scene.beds.len(), Ground::default);
        if !below {
            // Small pictures need no fine shadows.
            let finest = (target.size.max_element() / 2).clamp(64, 1024);
            for (ground, bed) in grounds.iter_mut().zip(&scene.beds) {
                let Some(casting) = ground.update(device, [&self.shadows, &self.heights], bed, scene, finest)
                else {
                    continue;
                };
                {
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("footprints"),
                        color_attachments: &[Some(flat(casting.view, CLEAR))],
                        ..Default::default()
                    });
                    for (channel, clip) in casting.clips.into_iter().enumerate() {
                        let mut fade = Vec4::splat(-1.0);
                        fade[channel] = casting.fade[channel];
                        let globals = Globals {
                            clip,
                            eye: Vec4::W,
                            back: Vec3::Z.extend(casting.mm_per_pixel),
                            section,
                            fade,
                            scale: 1.0,
                            ..Globals::new(&look)
                        };
                        let globals = uniform_group(&self.globals_layout, bytemuck::bytes_of(&globals), None);
                        pass.set_bind_group(0, &globals, &[]);
                        draw_meshes(&mut pass, &self.footprint, &|i| casting.meshes.contains(&i));
                        for (view, globals, chunks, draws) in casting.paths.iter().map(|&i| &paths[i]) {
                            pass.set_pipeline(&self.path_footprint);
                            pass.set_bind_group(1, globals, &[]);
                            for moves in casting_layers(view).map(|l| view.path.source().layer_moves(l)) {
                                draw_path(&mut pass, view, chunks, draws.iter().enumerate(), Some(&moves));
                            }
                        }
                    }
                }
                self.shadows.soften(&mut encoder, casting.soften);
                {
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("tops"),
                        color_attachments: &[Some(flat(casting.tops, CLEAR))],
                        ..Default::default()
                    });
                    let globals = Globals {
                        clip: casting.clips[0],
                        eye: Vec4::W,
                        back: Vec3::Z.extend(casting.mm_per_pixel),
                        section,
                        scale: 1.0,
                        ..Globals::new(&look)
                    };
                    let globals = uniform_group(&self.globals_layout, bytemuck::bytes_of(&globals), None);
                    pass.set_bind_group(0, &globals, &[]);
                    draw_meshes(&mut pass, &self.tops, &|i| casting.meshes.contains(&i));
                }
                self.heights.soften(&mut encoder, casting.soften_tops);
            }
        }
        let print_group = |print: &wgpu::TextureView,
                           shadow: &wgpu::TextureView,
                           tops: &wgpu::TextureView,
                           area: [Vec2; 2]| {
            let area = [area[0], area[1] - area[0]];
            let area = buffer("plate area", bytemuck::cast_slice(&area), wgpu::BufferUsages::UNIFORM);
            let entry = |binding, resource| wgpu::BindGroupEntry { binding, resource };
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("bed print"),
                layout: &self.print_layout,
                entries: &[
                    entry(0, wgpu::BindingResource::TextureView(print)),
                    entry(1, wgpu::BindingResource::Sampler(&self.print_sampler)),
                    entry(2, wgpu::BindingResource::TextureView(shadow)),
                    entry(3, wgpu::BindingResource::TextureView(tops)),
                    entry(4, area.as_entire_binding()),
                ],
            })
        };
        let prints: Vec<_> = scene
            .beds
            .iter()
            .zip(&*grounds)
            .map(|(bed, ground)| {
                let print = bed.print.as_ref().map_or(&self.blank, |print| &print.view);
                let [shadow, tops] = ground.views().filter(|_| !below).unwrap_or([&self.blank, &self.blank]);
                print_group(print, shadow, tops, plate_area(bed))
            })
            .collect();
        let nowhere = print_group(&self.blank, &self.blank, &self.blank, [Vec2::ZERO, Vec2::ONE]);
        // The plate that each object stands on.
        let plates: Vec<&wgpu::BindGroup> = bounds
            .iter()
            .map(|bounds| {
                let middle = bounds.center().truncate();
                let is_under = |bed: &Bed| {
                    let [min, max] = plate_area(bed);
                    middle.cmpge(min).all() && middle.cmple(max).all()
                };
                scene.beds.iter().position(is_under).map_or(&nowhere, |i| &prints[i])
            })
            .collect();
        let draw_lit = |pass: &mut wgpu::RenderPass, pipeline, wanted: &dyn Fn(usize) -> bool| {
            pass.set_pipeline(pipeline);
            pass.set_vertex_buffer(1, mesh_buffer.slice(..));
            let mut last = None;
            for (i, instance) in scene.instances.iter().enumerate().filter(|(i, _)| wanted(*i)) {
                if last != Some(plates[i]) {
                    pass.set_bind_group(1, plates[i], &[]);
                    last = Some(plates[i]);
                }
                instance.mesh.draw(pass, i as u32);
            }
        };
        drop(grounds);

        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("scene"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target.multisampled,
                    depth_slice: None,
                    resolve_target: Some(&target.color_view),
                    ops: wgpu::Operations { load: CLEAR, store: wgpu::StoreOp::Discard },
                })],
                depth_stencil_attachment: Some(fresh_depth(&target.depth)),
                ..Default::default()
            });
            pass.set_bind_group(0, &globals, &[]);
            pass.set_pipeline(&self.backdrop);
            pass.draw(0..3, 0..1);
            let draw_beds = |pass: &mut wgpu::RenderPass, pipeline| {
                pass.set_pipeline(pipeline);
                pass.set_vertex_buffer(0, bed_buffer.slice(..));
                for (i, print) in (0u32..).zip(&prints) {
                    pass.set_bind_group(1, print, &[]);
                    pass.draw(0..4, i..i + 1);
                }
            };
            if !below && !beds.is_empty() {
                pass.set_vertex_buffer(0, bed_buffer.slice(..));
                pass.set_pipeline(&self.floor);
                pass.draw(0..4, 0..beds.len() as u32);
                pass.set_pipeline(&self.wall);
                pass.draw(0..130, 0..beds.len() as u32);
                draw_beds(&mut pass, &self.bed);
            }
            let is_glass = |i: usize| scene.instances[i].opacity < 1.0;
            draw_lit(&mut pass, &self.mesh, &|i| !is_glass(i));
            for (view, globals, chunks, draws) in &paths {
                pass.set_bind_group(1, globals, &[]);
                let steps: &[&wgpu::RenderPipeline] = match scene.section {
                    Some(_) => &[&self.path],
                    None if view.visibility.has_events() => &[&self.moves, &self.events],
                    None => &[&self.moves],
                };
                for pipeline in steps {
                    pass.set_pipeline(pipeline);
                    // Nearest layers first, so hidden lines fail the depth test early.
                    if below {
                        draw_path(&mut pass, view, chunks, draws.iter().enumerate(), None);
                    } else {
                        draw_path(&mut pass, view, chunks, draws.iter().enumerate().rev(), None);
                    }
                }
            }
            if below {
                draw_beds(&mut pass, &self.bed_below);
            }
            draw_lit(&mut pass, &self.mesh_transparent, &|i| is_glass(i) && !scene.instances[i].is_ghost);
            draw_lit(&mut pass, &self.ghost, &|i| is_glass(i) && scene.instances[i].is_ghost);
        }

        let is_marked = |i: usize| scene.instances[i].selected || scene.instances[i].is_wrong;
        let marked = (0..bounds.len()).filter(|&i| is_marked(i) && !bounds[i].is_empty());
        let area = marked
            .map(|i| on_screen(&bounds[i], &clip, size))
            .reduce(|[a, b], [c, d]| [a.min(c), b.max(d)])
            .and_then(|area| pixels(area, 4.0 * scale, target.size));
        if let Some([x, y, width, height]) = area {
            let mask = target.mask.get_or_init(|| self.mask(device, target.size));
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("selection mask"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &mask.multisampled,
                        depth_slice: None,
                        resolve_target: Some(&mask.view),
                        ops: wgpu::Operations { load: CLEAR, store: wgpu::StoreOp::Discard },
                    })],
                    depth_stencil_attachment: Some(fresh_depth(&target.depth)),
                    ..Default::default()
                });
                pass.set_bind_group(0, &globals, &[]);
                pass.set_scissor_rect(x, y, width, height);
                let [low, high] =
                    [Vec2::new(x as f32, y as f32), Vec2::new((x + width) as f32, (y + height) as f32)];
                draw_meshes(&mut pass, &self.occluder, &|i| {
                    let one = &scene.instances[i];
                    let [min, max] = on_screen(&bounds[i], &clip, size);
                    one.opacity >= 1.0 && !one.skin && min.cmple(high).all() && max.cmpge(low).all()
                });
                draw_meshes(&mut pass, &self.mask_hidden, &is_marked);
                draw_meshes(&mut pass, &self.mask, &is_marked);
            }
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("outline"),
                color_attachments: &[Some(flat(&target.color_view, wgpu::LoadOp::Load))],
                ..Default::default()
            });
            pass.set_bind_group(0, &globals, &[]);
            pass.set_bind_group(1, &mask.group, &[]);
            pass.set_scissor_rect(x, y, width, height);
            pass.set_pipeline(&self.outline);
            pass.draw(0..3, 0..1);
        }
        if let Some(frosted) = &target.frosted {
            frosted.record(&self.frosting, &mut encoder);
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

const TRANSIENT: wgpu::TextureUsages =
    wgpu::TextureUsages::RENDER_ATTACHMENT.union(wgpu::TextureUsages::TRANSIENT_ATTACHMENT);
const CLEAR: wgpu::LoadOp<wgpu::Color> = wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT);

fn texture(
    device: &wgpu::Device,
    label: &str,
    size: UVec2,
    format: wgpu::TextureFormat,
    samples: u32,
    usage: wgpu::TextureUsages,
) -> wgpu::Texture {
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
}

fn flat(view: &wgpu::TextureView, load: wgpu::LoadOp<wgpu::Color>) -> wgpu::RenderPassColorAttachment<'_> {
    wgpu::RenderPassColorAttachment {
        view,
        depth_slice: None,
        resolve_target: None,
        ops: wgpu::Operations { load, store: wgpu::StoreOp::Store },
    }
}

/// Reversed depth, so 0 is far away.
fn fresh_depth(view: &wgpu::TextureView) -> wgpu::RenderPassDepthStencilAttachment<'_> {
    wgpu::RenderPassDepthStencilAttachment {
        view,
        depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(0.0), store: wgpu::StoreOp::Discard }),
        stencil_ops: None,
    }
}

/// Corners in pixels of what `bounds` can cover. Everything if part of it is behind the eye.
fn on_screen(bounds: &Aabb, clip: &Mat4, size: Vec2) -> [Vec2; 2] {
    let corners = bounds.corners().map(|corner| *clip * corner.extend(1.0));
    if corners.iter().any(|c| c.w < 1e-3) {
        return [Vec2::ZERO, size];
    }
    let corners = corners.map(|c| (Vec2::new(c.x, -c.y) / c.w * 0.5 + 0.5) * size);
    corners.iter().fold([Vec2::INFINITY, Vec2::NEG_INFINITY], |[a, b], &c| [a.min(c), b.max(c)])
}

/// The part of a picture of `size` within `reach` of `area`, as x, y, width and height. `None` if there is none.
fn pixels([min, max]: [Vec2; 2], reach: f32, size: UVec2) -> Option<[u32; 4]> {
    let min = (min - reach).floor().max(Vec2::ZERO).as_uvec2().min(size);
    let max = (max + reach).ceil().max(Vec2::ZERO).as_uvec2().min(size);
    (min.cmplt(max).all()).then(|| [min.x, min.y, max.x - min.x, max.y - min.y])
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

fn mesh_instance(instance: &Instance, is_aside: bool) -> MeshInstance {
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
        more: {
            let outline = match (instance.selected, instance.is_wrong) {
                (true, _) => 1.0,
                (_, true) => 2.0,
                _ => 0.0,
            };
            Vec4::new(f32::from(is_aside), outline, 0.0, 0.0)
        },
        hatch: instance.hatch.map_or([Vec4::ZERO; 2], |Hatch { area, is_outside }| {
            [area.min.extend(if is_outside { 2.0 } else { 1.0 }), area.max.extend(0.0)]
        }),
    }
}

type PathDraw = (usize, std::ops::Range<u32>);

/// Draws parts of a toolpath, or of them only those that belong to `moves`.
fn draw_path<'a>(
    pass: &mut wgpu::RenderPass,
    view: &ToolpathView,
    chunks: &wgpu::BindGroup,
    draws: impl Iterator<Item = (usize, &'a PathDraw)>,
    moves: Option<&std::ops::Range<usize>>,
) {
    for (i, (chunk, range)) in draws {
        let chunk = &view.path.chunks[*chunk];
        let within = |at: usize| (at.saturating_sub(chunk.first) as u32).clamp(range.start, range.end);
        let range = moves.map_or(range.clone(), |moves| within(moves.start)..within(moves.end));
        if range.is_empty() {
            continue;
        }
        pass.set_bind_group(2, chunks, &[(i * size_of::<ChunkUniform>()) as u32]);
        pass.set_vertex_buffer(0, chunk.points.slice(..chunk.count as u64 * 8));
        pass.set_vertex_buffer(1, chunk.points.slice(8..));
        pass.set_vertex_buffer(2, chunk.attributes.slice(..));
        pass.draw(0..4, range);
    }
}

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
        globals.kinds[kind as usize] = rgb(kind.color());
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
    if chunks.is_empty() {
        // The binding needs one, drawn or not.
        chunks.push(ChunkUniform::zeroed());
    }
    (globals, chunks, draws)
}
