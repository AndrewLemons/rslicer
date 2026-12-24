use std::sync::Arc;

use glam::{Mat4, UVec2, Vec2, Vec3};

use crate::toolpath::filled;
use crate::{Aabb, GpuToolpath, Visibility};

/// Vertex and index buffers of one mesh. The CPU copy stays with whoever owns the document.
pub struct GpuMesh {
    pub(crate) vertices: wgpu::Buffer,
    pub(crate) indices: wgpu::Buffer,
    pub(crate) count: u32,
    bounds: Aabb,
}

impl GpuMesh {
    /// Safe to call from a worker thread.
    pub fn new(device: &wgpu::Device, vertices: &[Vec3], triangles: &[[u32; 3]]) -> Self {
        Self {
            vertices: filled(device, "mesh vertices", bytemuck::cast_slice(vertices)),
            indices: filled(device, "mesh indices", bytemuck::cast_slice(triangles)),
            count: triangles.len() as u32 * 3,
            bounds: Aabb::from_points(vertices.iter().copied()),
        }
    }

    /// From separate triangles, three corners each.
    pub fn from_soup(device: &wgpu::Device, corners: &[Vec3]) -> Self {
        let triangles: Vec<[u32; 3]> =
            (0..corners.len() as u32 / 3).map(|i| [i * 3, i * 3 + 1, i * 3 + 2]).collect();
        Self::new(device, corners, &triangles)
    }

    pub fn bounds(&self) -> Aabb {
        self.bounds
    }

    pub fn memory(&self) -> u64 {
        self.vertices.size() + self.indices.size()
    }
}

/// A placed mesh.
#[derive(Clone)]
pub struct Instance {
    pub mesh: Arc<GpuMesh>,
    pub matrix: Mat4,
    pub color: [u8; 3],
    /// Below 1 the mesh is drawn after everything opaque.
    pub opacity: f32,
    /// Draws the outline.
    pub selected: bool,
    /// Marks faces steeper than this many degrees from vertical.
    pub overhang_angle: Option<f32>,
    /// Part of the surface of another mesh, drawn over it. Casts no shadow.
    pub skin: bool,
    /// Marks what is between two heights.
    pub band: Option<[f32; 2]>,
}

impl Instance {
    /// Solid, without any marks.
    pub fn new(mesh: Arc<GpuMesh>, matrix: Mat4, color: [u8; 3]) -> Self {
        Self {
            mesh,
            matrix,
            color,
            opacity: 1.0,
            selected: false,
            overhang_angle: None,
            skin: false,
            band: None,
        }
    }
}

impl PartialEq for Instance {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.mesh, &other.mesh)
            && self.matrix == other.matrix
            && self.color == other.color
            && self.opacity == other.opacity
            && self.selected == other.selected
            && self.overhang_angle == other.overhang_angle
            && self.skin == other.skin
            && self.band == other.band
    }
}

/// A build plate.
#[derive(Clone)]
pub struct Bed {
    /// World position of the front left corner.
    pub origin: Vec2,
    pub size: Vec2,
    pub round: bool,
    /// The plate being worked on gets the full grid.
    pub active: bool,
    /// An area the nozzle must not enter, as min and max corners relative to the origin.
    pub excluded: Option<[Vec2; 2]>,
    /// How much further than on the other sides the plate goes in front.
    pub front: f32,
    pub print: Option<Arc<BedPrint>>,
}

impl PartialEq for Bed {
    fn eq(&self, other: &Self) -> bool {
        self.origin == other.origin
            && self.size == other.size
            && self.round == other.round
            && self.active == other.active
            && self.excluded == other.excluded
            && self.front == other.front
            && match (&self.print, &other.print) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (a, b) => a.is_none() && b.is_none(),
            }
    }
}

/// What is printed on a build plate, in the colour of its grid.
pub struct BedPrint {
    pub(crate) view: wgpu::TextureView,
    /// Corners relative to the origin of the bed.
    pub(crate) rect: [Vec2; 2],
    memory: u64,
}

impl BedPrint {
    /// `ink` says how much is on each pixel, row by row from the back of the plate to its front. Safe to call from a worker
    /// thread.
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        size: UVec2,
        mut ink: Vec<u8>,
        rect: [Vec2; 2],
    ) -> Self {
        assert_eq!(ink.len(), (size.x * size.y) as usize);
        let extent = wgpu::Extent3d { width: size.x, height: size.y, depth_or_array_layers: 1 };
        let levels = extent.max_mips(wgpu::TextureDimension::D2);
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("bed print"),
            size: extent,
            mip_level_count: levels,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let (mut size, mut memory) = (size, 0);
        for level in 0..levels {
            memory += ink.len() as u64;
            queue.write_texture(
                wgpu::TexelCopyTextureInfo { mip_level: level, ..texture.as_image_copy() },
                &ink,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(size.x), rows_per_image: None },
                wgpu::Extent3d { width: size.x, height: size.y, depth_or_array_layers: 1 },
            );
            (size, ink) = halved(size, &ink);
        }
        Self { view: texture.create_view(&Default::default()), rect, memory }
    }

    pub fn memory(&self) -> u64 {
        self.memory
    }
}

/// The next smaller picture, each pixel the mean of four.
fn halved(size: UVec2, ink: &[u8]) -> (UVec2, Vec<u8>) {
    let half = (size / 2).max(UVec2::ONE);
    let at = |x: u32, y: u32| u32::from(ink[(y.min(size.y - 1) * size.x + x.min(size.x - 1)) as usize]);
    let mean = |(x, y): (u32, u32)| {
        let sum = at(2 * x, 2 * y) + at(2 * x + 1, 2 * y) + at(2 * x, 2 * y + 1) + at(2 * x + 1, 2 * y + 1);
        (sum / 4) as u8
    };
    (half, (0..half.y).flat_map(|y| (0..half.x).map(move |x| (x, y))).map(mean).collect())
}

/// Toolpaths of one plate.
#[derive(Clone)]
pub struct ToolpathView {
    pub path: Arc<GpuToolpath>,
    pub offset: Vec3,
    /// Inclusive layer range.
    pub layers: [usize; 2],
    /// Moves shown in the top layer; the rest of that layer is hidden.
    pub moves: usize,
    pub visibility: Visibility,
    /// Colours: one per category, or an even ramp.
    pub palette: Arc<Vec<[u8; 3]>>,
    /// Greys out layers below the top one.
    pub focus_top: bool,
    /// Fades towards the backdrop, for results that are out of date.
    pub fade: f32,
}

impl PartialEq for ToolpathView {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.path, &other.path)
            && self.offset == other.offset
            && self.layers == other.layers
            && self.moves == other.moves
            && self.visibility == other.visibility
            && self.palette == other.palette
            && self.focus_top == other.focus_top
            && self.fade == other.fade
    }
}

/// Hides everything on the side `normal` points to.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct SectionPlane {
    pub point: Vec3,
    pub normal: Vec3,
}

/// Colours of the surroundings.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Backdrop {
    pub top: [u8; 3],
    pub bottom: [u8; 3],
    pub bed: [u8; 3],
    pub grid: [u8; 3],
    /// Selection outline and the frame of the active bed.
    pub accent: [u8; 3],
}

/// Everything the viewport shows. Build a fresh one each frame; an unchanged scene costs nothing.
#[derive(Clone, PartialEq)]
pub struct Scene {
    pub backdrop: Backdrop,
    pub beds: Vec<Bed>,
    pub instances: Vec<Instance>,
    pub toolpaths: Vec<ToolpathView>,
    pub section: Option<SectionPlane>,
}

impl Scene {
    pub fn empty(backdrop: Backdrop) -> Self {
        Self { backdrop, beds: Vec::new(), instances: Vec::new(), toolpaths: Vec::new(), section: None }
    }
}
