use std::sync::Arc;

use glam::{Mat4, UVec2, Vec2, Vec3};

use crate::upload::filled;
use crate::{Aabb, GpuToolpath, SceneLook, UploadError, Visibility};

/// Vertex and index buffers of one mesh. The CPU copy stays with whoever owns the document.
pub struct GpuMesh {
    pub(crate) pieces: Vec<Piece>,
    bounds: Aabb,
    memory: u64,
}

/// Triangles that are drawn at once. Large meshes have several, as the size of a buffer is limited. A clone shares the
/// buffers.
#[derive(Clone)]
pub(crate) struct Piece {
    vertices: wgpu::Buffer,
    /// Without it every three vertices are a triangle.
    indices: Option<wgpu::Buffer>,
    count: u32,
}

const POINT: usize = size_of::<Vec3>();
const TRIANGLE: usize = size_of::<[u32; 3]>();

impl GpuMesh {
    /// Safe to call from a worker thread.
    pub fn new(
        device: &wgpu::Device,
        vertices: &[Vec3],
        triangles: &[[u32; 3]],
    ) -> Result<Self, UploadError> {
        Self::within(device, vertices, triangles, device.limits().max_buffer_size)
    }

    /// With no buffer over `limit` bytes.
    fn within(
        device: &wgpu::Device,
        vertices: &[Vec3],
        triangles: &[[u32; 3]],
        limit: u64,
    ) -> Result<Self, UploadError> {
        let limit = usize::try_from(limit).unwrap_or(usize::MAX);
        let indices =
            |triangles: &[[u32; 3]]| filled(device, "mesh indices", bytemuck::cast_slice(triangles));
        let points = |points: &[Vec3]| filled(device, "mesh vertices", bytemuck::cast_slice(points));
        let per_piece = (limit / TRIANGLE).clamp(1, u32::MAX as usize / 3);
        let mut memory = 0;
        let mut pieces = Vec::new();
        let mut add = |vertices: wgpu::Buffer, triangles: &[[u32; 3]]| {
            let indices = indices(triangles)?;
            memory += indices.size();
            pieces.push(Piece { vertices, indices: Some(indices), count: triangles.len() as u32 * 3 });
            Ok(())
        };
        if triangles.is_empty() {
        } else if size_of_val(vertices) <= limit {
            let shared = points(vertices)?;
            for part in triangles.chunks(per_piece) {
                add(shared.clone(), part)?;
            }
            memory += shared.size();
        } else {
            const UNUSED: u32 = u32::MAX;
            let most = (limit / POINT).max(3);
            let mut places = vec![UNUSED; vertices.len()];
            let (mut used, mut own, mut part) = (Vec::new(), Vec::new(), Vec::new());
            let mut shared = 0;
            for (i, triangle) in triangles.iter().enumerate() {
                part.push(triangle.map(|v| {
                    let place = &mut places[v as usize];
                    if *place == UNUSED {
                        *place = own.len() as u32;
                        own.push(vertices[v as usize]);
                        used.push(v);
                    }
                    *place
                }));
                if own.len() + 3 > most || part.len() == per_piece || i + 1 == triangles.len() {
                    let buffer = points(&own)?;
                    shared += buffer.size();
                    add(buffer, &part)?;
                    used.drain(..).for_each(|v: u32| places[v as usize] = UNUSED);
                    own.clear();
                    part.clear();
                }
            }
            memory += shared;
        }
        Ok(Self { pieces, bounds: Aabb::from_points(vertices.iter().copied()), memory })
    }

    /// From separate triangles, three corners each.
    pub fn from_soup(device: &wgpu::Device, corners: &[Vec3]) -> Result<Self, UploadError> {
        Self::soup_within(device, corners, device.limits().max_buffer_size)
    }

    fn soup_within(device: &wgpu::Device, corners: &[Vec3], limit: u64) -> Result<Self, UploadError> {
        let limit = usize::try_from(limit).unwrap_or(usize::MAX);
        let per_piece = (limit / POINT).clamp(3, u32::MAX as usize) / 3 * 3;
        let whole = &corners[..corners.len() / 3 * 3];
        let pieces: Vec<Piece> = whole
            .chunks(per_piece)
            .map(|part| {
                let vertices = filled(device, "mesh corners", bytemuck::cast_slice(part))?;
                Ok(Piece { vertices, indices: None, count: part.len() as u32 })
            })
            .collect::<Result<_, _>>()?;
        let memory = pieces.iter().map(|p| p.vertices.size()).sum();
        Ok(Self { pieces, bounds: Aabb::from_points(whole.iter().copied()), memory })
    }

    /// Several meshes as one. They share their buffers, so this costs next to nothing.
    pub fn joined<'a>(parts: impl IntoIterator<Item = &'a Self>) -> Self {
        let mut all = Self { pieces: Vec::new(), bounds: Aabb::EMPTY, memory: 0 };
        for part in parts {
            all.pieces.extend_from_slice(&part.pieces);
            all.bounds = all.bounds.union(part.bounds);
            all.memory += part.memory;
        }
        all
    }

    pub fn bounds(&self) -> Aabb {
        self.bounds
    }

    pub fn memory(&self) -> u64 {
        self.memory
    }

    /// Draws one instance, whose vertex buffer is already set.
    pub(crate) fn draw(&self, pass: &mut wgpu::RenderPass, instance: u32) {
        for piece in &self.pieces {
            pass.set_vertex_buffer(0, piece.vertices.slice(..));
            match &piece.indices {
                Some(indices) => {
                    pass.set_index_buffer(indices.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..piece.count, 0, instance..instance + 1);
                }
                None => pass.draw(0..piece.count, instance..instance + 1),
            }
        }
    }
}

/// The part of an object that is drawn with lines across it.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Hatch {
    pub area: Aabb,
    /// What is not in `area` is meant.
    pub is_outside: bool,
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
    /// Cannot be printed as it is: draws an outline in the color for that, unless it is selected.
    pub is_wrong: bool,
    /// Where it is wrong.
    pub hatch: Option<Hatch>,
    /// Is seen through what is in front of it. Only for what is not solid.
    pub is_ghost: bool,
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
            is_wrong: false,
            hatch: None,
            is_ghost: false,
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
            && self.is_wrong == other.is_wrong
            && self.hatch == other.hatch
            && self.is_ghost == other.is_ghost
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
    /// The plate being worked on. The others are dimmed, with what is on them.
    pub active: bool,
    /// An area the nozzle must not enter, as min and max corners relative to the origin.
    pub excluded: Option<[Vec2; 2]>,
    /// How much further than on the other sides the plate goes in front.
    pub front: f32,
    pub print: Option<Arc<BedPrint>>,
}

impl Bed {
    /// How far the plate goes on around what can be printed on, and the radius of its corners, in mm. As in `scene.wgsl`.
    pub const MARGIN: f32 = 8.0;
    pub const CORNER: f32 = 9.0;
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

/// What is printed on a build plate, in the color of its grid.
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
    /// Colors: one per category, or an even ramp.
    pub palette: Arc<Vec<[u8; 3]>>,
    /// Grays out layers below the top one.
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

/// Everything the viewport shows. Build a fresh one each frame; an unchanged scene costs nothing.
#[derive(Clone, PartialEq)]
pub struct Scene {
    pub look: SceneLook,
    pub beds: Vec<Bed>,
    pub instances: Vec<Instance>,
    pub toolpaths: Vec<ToolpathView>,
    pub section: Option<SectionPlane>,
}

impl Scene {
    /// With nothing in it.
    pub fn new(look: SceneLook) -> Self {
        Self { look, beds: Vec::new(), instances: Vec::new(), toolpaths: Vec::new(), section: None }
    }
}

#[cfg(test)]
mod tests {
    use pollster::block_on;

    use super::*;
    use crate::{Camera, ColorMode, Feature, Kind, Move, Renderer, ToolpathBuilder};

    /// `None` where there is no graphics card, as on some build machines.
    fn gpu(limits: wgpu::Limits) -> Option<(wgpu::Device, wgpu::Queue)> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = block_on(instance.request_adapter(&Default::default())).ok()?;
        let wanted = wgpu::DeviceDescriptor { required_limits: limits, ..Default::default() };
        block_on(adapter.request_device(&wanted)).ok()
    }

    /// A wavy sheet of `n` by `n` squares.
    fn sheet(n: u32) -> (Vec<Vec3>, Vec<[u32; 3]>) {
        let at = |i: u32| (i as f32 / n as f32 - 0.5) * 40.0;
        let points = (0..=n).flat_map(|y| (0..=n).map(move |x| (x, y)));
        let points = points.map(|(x, y)| Vec3::new(at(x), at(y), 4.0 * (at(x) * 0.4).sin())).collect();
        let squares = (0..n).flat_map(|y| (0..n).map(move |x| y * (n + 1) + x));
        let triangles = squares.flat_map(|i| [[i, i + 1, i + n + 2], [i, i + n + 2, i + n + 1]]).collect();
        (points, triangles)
    }

    #[test]
    fn large_meshes_are_split_and_look_the_same() {
        let Some((device, queue)) = gpu(wgpu::Limits::default()) else { return };
        let (points, triangles) = sheet(40);
        let corners: Vec<Vec3> = triangles.iter().flatten().map(|v| points[*v as usize]).collect();
        let renderer = Renderer::new(&device);
        let gray = SceneLook { top: [9; 3], bottom: [9; 3], plate: [9; 3], ..SceneLook::light() };
        let picture = |mesh: GpuMesh| {
            let mut camera = Camera::default();
            camera.fit(&mesh.bounds(), 1.0, 0.92);
            let instance =
                Instance { selected: true, ..Instance::new(mesh.into(), Mat4::IDENTITY, [200; 3]) };
            let scene = Scene { instances: vec![instance], ..Scene::new(gray) };
            renderer.snapshot(&device, &queue, &scene, &camera, UVec2::splat(128)).unwrap().rgba
        };
        let whole = GpuMesh::within(&device, &points, &triangles, 1 << 20).unwrap();
        assert_eq!(whole.pieces.len(), 1);
        assert_eq!(whole.memory(), (size_of_val(&points[..]) + size_of_val(&triangles[..])) as u64);
        let whole = picture(whole);
        assert!(whole.as_chunks::<4>().0.iter().any(|p| p[0] > 100));

        // The indices are too large for one buffer, then the vertices as well.
        for limit in [size_of_val(&points[..]) as u64, 1000] {
            let split = GpuMesh::within(&device, &points, &triangles, limit).unwrap();
            assert!(split.pieces.len() > 1);
            for piece in &split.pieces {
                assert!(piece.vertices.size() <= limit && piece.indices.as_ref().unwrap().size() <= limit);
            }
            assert_eq!(split.pieces.iter().map(|p| p.count as usize).sum::<usize>(), corners.len());
            assert!(picture(split) == whole, "split at {limit}");
        }
        let soup = GpuMesh::soup_within(&device, &corners, 1000).unwrap();
        assert!(soup.pieces.len() > 1 && soup.pieces.iter().all(|p| p.vertices.size() <= 1000));
        assert!(picture(soup) == whole);
        let halves = corners.split_at(corners.len() / 6 * 3);
        let halves = [halves.0, halves.1].map(|half| GpuMesh::from_soup(&device, half).unwrap());
        assert!(picture(GpuMesh::joined(&halves)) == whole);
    }

    #[test]
    fn takes_more_than_a_device_allows_in_one_buffer() {
        let limits = wgpu::Limits { max_buffer_size: 1 << 16, ..Default::default() };
        let Some((device, _)) = gpu(limits) else { return };
        let (points, triangles) = sheet(120);
        assert!(size_of_val(&points[..]) > 1 << 16);
        let mesh = GpuMesh::new(&device, &points, &triangles).unwrap();
        assert!(mesh.pieces.len() > 1);
        let corners: Vec<Vec3> = triangles.iter().flatten().map(|v| points[*v as usize]).collect();
        assert!(GpuMesh::from_soup(&device, &corners).unwrap().pieces.len() > 1);
        assert!(GpuMesh::new(&device, &[], &[]).unwrap().pieces.is_empty());
    }

    #[test]
    fn a_failed_upload_is_an_error() {
        let limits = wgpu::Limits { max_buffer_size: 1 << 16, ..Default::default() };
        let Some((device, _)) = gpu(limits) else { return };
        let (points, triangles) = sheet(120);
        // As if the memory of the card had run out.
        let failed = GpuMesh::within(&device, &points, &triangles, 1 << 30).err().unwrap();
        assert_eq!(failed.bytes, size_of_val(&points[..]) as u64);
        let mut path = ToolpathBuilder::new(Vec3::ZERO);
        path.begin_layer(0.2, 0.2);
        for i in 0..20_000 {
            path.push(Move {
                to: Vec3::new(i as f32 * 0.01, 0.0, 0.2),
                width: 0.4,
                height: 0.2,
                speed: 50.0,
                feature: Feature::OuterWall,
                kind: Kind::Extrude,
            });
        }
        let path = Arc::new(path.finish());
        assert!(GpuToolpath::new(&device, path, ColorMode::Feature).is_err());
        // The device still works.
        assert!(GpuMesh::new(&device, &points, &triangles).is_ok());
    }

    /// Two cubes on a plate, one behind the other from the front, and a neighboring plate.
    fn studio(device: &wgpu::Device) -> (Scene, Camera) {
        let corners = Aabb::new(Vec3::ZERO, Vec3::splat(20.0)).corners();
        let faces = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
        let triangles: Vec<_> = faces.iter().flat_map(|&[a, b, c, d]| [[a, b, c], [a, c, d]]).collect();
        let cube = Arc::new(GpuMesh::new(device, &corners, &triangles).unwrap());
        let at = |x, y| Instance::new(cube.clone(), Mat4::from_translation(Vec3::new(x, y, 0.0)), [200; 3]);
        let bed = |x: f32, active| Bed {
            origin: Vec2::new(x, 0.0),
            size: Vec2::splat(100.0),
            round: false,
            active,
            excluded: None,
            front: 0.0,
            print: None,
        };
        let look = SceneLook { outline: [0, 0, 255], wrong: [0, 255, 0], ..SceneLook::light() };
        let scene = Scene {
            beds: vec![bed(0.0, true), bed(120.0, false)],
            instances: vec![at(40.0, 20.0), at(40.0, 60.0)],
            ..Scene::new(look)
        };
        let mut camera = Camera { orthographic: true, ..Camera::default() };
        camera.look(crate::View::Top);
        camera.fit(&Aabb::new(Vec3::ZERO, Vec3::new(100.0, 100.0, 0.0)), 1.0, 0.92);
        (scene, camera)
    }

    /// The color at a place of the world.
    fn color(image: &crate::Image, camera: &Camera, at: Vec3) -> [i32; 3] {
        let size = image.size.as_vec2();
        let p = camera.project(at, size).unwrap().as_uvec2().min(image.size - 1);
        let i = (p.y * image.size.x + p.x) as usize * 4;
        [0, 1, 2].map(|c| i32::from(image.rgba[i + c]))
    }

    #[test]
    fn shadows_follow_objects_but_not_the_camera() {
        let Some((device, queue)) = gpu(wgpu::Limits::default()) else { return };
        let renderer = Renderer::new(&device);
        let (mut scene, camera) = studio(&device);
        let target = renderer.target(&device, UVec2::splat(400));
        let picture = |scene: &Scene, camera: &Camera| {
            renderer.render(&device, &queue, scene, camera, &target, 1.0);
            crate::renderer::read_back(&device, &queue, &target).unwrap()
        };
        // Beside the grid lines.
        let (beside, open) = (Vec3::new(62.0, 28.0, 0.0), Vec3::new(15.0, 45.0, 0.0));
        let first = picture(&scene, &camera);
        assert!(color(&first, &camera, beside)[0] + 40 < color(&first, &camera, open)[0]);
        let mut turned = camera;
        turned.orbit(Vec2::new(30.0, -40.0));
        picture(&scene, &turned);
        assert!(picture(&scene, &camera).rgba == first.rgba);
        // Moved away, its shadow goes with it. A new target gives the same picture.
        scene.instances[0].matrix = Mat4::from_translation(Vec3::new(5.0, 5.0, 0.0));
        let moved = picture(&scene, &camera);
        assert_eq!(color(&moved, &camera, beside), color(&moved, &camera, open));
        let fresh = renderer.target(&device, UVec2::splat(400));
        renderer.render(&device, &queue, &scene, &camera, &fresh, 1.0);
        assert!(crate::renderer::read_back(&device, &queue, &fresh).unwrap().rgba == moved.rgba);
        // Nothing left: no shadow, and no memory for it.
        let with_shadows = target.memory();
        scene.instances.clear();
        let empty = picture(&scene, &camera);
        assert_eq!(color(&empty, &camera, beside), color(&empty, &camera, open));
        assert!(target.memory() < with_shadows);
    }

    #[test]
    fn outlines_are_equally_wide_at_any_zoom_and_leave_the_color_alone() {
        let Some((device, queue)) = gpu(wgpu::Limits::default()) else { return };
        let renderer = Renderer::new(&device);
        let (mut scene, camera) = studio(&device);
        let size = UVec2::splat(400);
        let shoot =
            |scene: &Scene, camera: &Camera| renderer.snapshot(&device, &queue, scene, camera, size).unwrap();
        let inside = Vec3::new(50.0, 30.0, 20.0);
        let plain = color(&shoot(&scene, &camera), &camera, inside);
        for (selected, is_wrong, channel) in [(true, false, 2), (false, true, 1)] {
            (scene.instances[0].selected, scene.instances[0].is_wrong) = (selected, is_wrong);
            let widths = [1.0, 2.0].map(|zoom| {
                let mut camera = camera;
                camera.target = inside;
                camera.distance /= zoom;
                let image = shoot(&scene, &camera);
                assert_eq!(color(&image, &camera, inside), plain, "no tint");
                // How much of the outline's color there is along a line that leaves the cube.
                let row = image.rgba.chunks(size.x as usize * 4).nth(200).unwrap();
                let pixels = row[..200 * 4].as_chunks::<4>().0;
                let excess = |p: &[u8; 4]| {
                    let others = p[..3].iter().enumerate().filter(|(i, _)| *i != channel);
                    let most = others.map(|(_, c)| i32::from(*c)).max().unwrap();
                    (i32::from(p[channel]) - most - 12).max(0)
                };
                pixels.iter().map(excess).sum::<i32>() as f32 / 243.0
            });
            for width in widths {
                assert!((width - 1.5).abs() < 0.45, "{widths:?}");
            }
        }
    }

    #[test]
    fn hidden_parts_of_an_outline_are_weaker() {
        let Some((device, queue)) = gpu(wgpu::Limits::default()) else { return };
        let renderer = Renderer::new(&device);
        let (mut scene, mut camera) = studio(&device);
        // From the front, the second cube is behind the first and a little higher.
        scene.instances[1].matrix = Mat4::from_translation(Vec3::new(40.0, 60.0, 10.0));
        camera.look(crate::View::Front);
        // The most of it across the edge.
        let blue = |image: &crate::Image, edge: f32| {
            let steps = (-10..=10).map(|i| Vec3::new(50.0, 60.0, edge + i as f32 * 0.1));
            let blueness = steps.map(|at| color(image, &camera, at)).map(|[r, _, b]| b - r);
            blueness.max().unwrap()
        };
        for is_wrong in [false, true] {
            scene.instances[1].selected = true;
            scene.instances[0].is_wrong = is_wrong;
            let image = renderer.snapshot(&device, &queue, &scene, &camera, UVec2::splat(400)).unwrap();
            let (hidden, open) = (blue(&image, 10.0), blue(&image, 30.0));
            assert!(hidden > 30 && hidden < open * 2 / 3, "{hidden} of {open}");
        }
    }

    #[test]
    fn a_blurred_copy_is_made_only_on_request() {
        let Some((device, queue)) = gpu(wgpu::Limits::default()) else { return };
        let renderer = Renderer::new(&device);
        let (scene, camera) = studio(&device);
        let mut target = renderer.target(&device, UVec2::new(640, 400));
        renderer.render(&device, &queue, &scene, &camera, &target, 2.0);
        let without = target.memory();
        assert!(target.frosted().is_none());
        assert!(renderer.frost(&device, &mut target, Some(2.0), &scene.look));
        assert!(!renderer.frost(&device, &mut target, Some(2.0), &scene.look), "kept while nothing changes");
        assert!(target.frosted().is_some());
        assert_eq!(target.memory() - without, 80 * 50 * 4 * 2);
        renderer.render(&device, &queue, &scene, &camera, &target, 2.0);
        assert!(renderer.frost(&device, &mut target, None, &scene.look) && target.memory() == without);
    }
}
