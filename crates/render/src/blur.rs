//! Soft copies of pictures: of the scene, to rest panels on, and of what stands on a plate, for its shadow.

use bytemuck::{Pod, Zeroable};
use glam::{UVec2, Vec2, Vec4};
use wgpu::util::DeviceExt;

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Uniform {
    step: Vec4,
    rest: Vec4,
    sigma: Vec4,
}

/// Pipelines for one texture format.
pub(crate) struct Blurring {
    format: wgpu::TextureFormat,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    shrink: wgpu::RenderPipeline,
    blur: wgpu::RenderPipeline,
}

/// One pass, ready to be recorded any number of times.
pub(crate) struct Step {
    group: wgpu::BindGroup,
    into: wgpu::TextureView,
}

impl Blurring {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let module = device.create_shader_module(wgpu::include_wgsl!("shaders/blur.wgsl"));
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty,
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("blur"),
            entries: &[
                entry(
                    0,
                    wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                ),
                entry(
                    1,
                    wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                ),
                entry(2, wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering)),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("blur"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = |entry_point| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(entry_point),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("blur_vs"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(entry_point),
                    compilation_options: Default::default(),
                    targets: &[Some(format.into())],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("blur"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        Self { format, shrink: pipeline("shrink_fs"), blur: pipeline("blur_fs"), layout, sampler }
    }

    pub fn texture(&self, device: &wgpu::Device, label: &str, size: UVec2) -> wgpu::TextureView {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d { width: size.x, height: size.y, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        texture.create_view(&Default::default())
    }

    /// `step` is one texel of `from` along the direction of the pass, `sigma` the width per channel in texels.
    pub fn step(
        &self,
        device: &wgpu::Device,
        from: &wgpu::TextureView,
        into: &wgpu::TextureView,
        step: Vec2,
        sigma: Vec4,
    ) -> Step {
        self.step_from(device, from, into, step, sigma, Vec4::ZERO)
    }

    fn step_from(
        &self,
        device: &wgpu::Device,
        from: &wgpu::TextureView,
        into: &wgpu::TextureView,
        step: Vec2,
        sigma: Vec4,
        rest: Vec4,
    ) -> Step {
        let uniform =
            Uniform { step: step.extend(0.0).extend(0.0), rest, sigma: sigma.max(Vec4::splat(0.3)) };
        let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("blur"),
            contents: bytemuck::bytes_of(&uniform),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let entry = |binding, resource| wgpu::BindGroupEntry { binding, resource };
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("blur"),
            layout: &self.layout,
            entries: &[
                entry(0, uniform.as_entire_binding()),
                entry(1, wgpu::BindingResource::TextureView(from)),
                entry(2, wgpu::BindingResource::Sampler(&self.sampler)),
            ],
        });
        Step { group, into: into.clone() }
    }

    fn record(&self, encoder: &mut wgpu::CommandEncoder, pipeline: &wgpu::RenderPipeline, step: &Step) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("blur"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &step.into,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &step.group, &[]);
        pass.draw(0..3, 0..1);
    }

    pub fn soften(&self, encoder: &mut wgpu::CommandEncoder, steps: &[Step; 2]) {
        steps.iter().for_each(|step| self.record(encoder, &self.blur, step));
    }
}

/// A blurred copy of a picture at an eighth of its size, for panels to rest on.
pub(crate) struct Frosted {
    size: UVec2,
    pub scale: f32,
    pub rest: Vec4,
    pub view: wgpu::TextureView,
    shrink: Step,
    soften: [Step; 2],
}

impl Frosted {
    const SHRINK: u32 = 8;
    /// Points.
    const SIGMA: f32 = 24.0;

    pub fn new(
        device: &wgpu::Device,
        by: &Blurring,
        picture: &wgpu::TextureView,
        size: UVec2,
        scale: f32,
        rest: Vec4,
    ) -> Self {
        let size = (size / Self::SHRINK).max(UVec2::ONE);
        let texel = 1.0 / size.as_vec2();
        let [view, between] = ["frosted", "half frosted"].map(|label| by.texture(device, label, size));
        let sigma = Vec4::splat(Self::SIGMA * scale / Self::SHRINK as f32);
        Self {
            size,
            scale,
            rest,
            shrink: by.step_from(device, picture, &view, Vec2::ZERO, sigma, rest),
            soften: [
                by.step(device, &view, &between, texel * Vec2::X, sigma),
                by.step(device, &between, &view, texel * Vec2::Y, sigma),
            ],
            view,
        }
    }

    pub fn record(&self, by: &Blurring, encoder: &mut wgpu::CommandEncoder) {
        by.record(encoder, &by.shrink, &self.shrink);
        by.soften(encoder, &self.soften);
    }

    pub fn memory(&self) -> u64 {
        u64::from(self.size.x) * u64::from(self.size.y) * 4 * 2
    }
}
