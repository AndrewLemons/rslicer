//! Shadows on the plates: what stands on a plate, seen from above and blurred. Drawn again only when that changes, not when
//! the camera moves.

use std::sync::{Arc, Weak};

use glam::{Mat4, UVec2, Vec2, Vec3, Vec4, vec2, vec4};

use crate::blur::{Blurring, Step};
use crate::{Aabb, Bed, GpuMesh, GpuToolpath, Scene, SectionPlane, ToolpathView, Visibility};

/// How far the build plate goes beyond where can be printed, mm.
pub(crate) const MARGIN: f32 = 8.0;
/// Where the shadow of a point one millimeter up falls: the light comes from the left.
const SLANT: Vec2 = vec2(0.34, 0.06);
/// Higher parts cast weaker shadows. Per mm, for the contact with the plate and for the shadow of the light.
const FADE: Vec4 = vec4(1.0 / 4.0, 1.0 / 90.0, 0.0, 0.0);
/// Width of the blur in mm, likewise.
const SIGMA: Vec4 = vec4(1.6, 5.5, 1.6, 1.6);
/// Of the heights that tell which places are in the lee of something higher.
const SIGMA_TOPS: f32 = 2.5;
/// Moves of a toolpath that are looked at. Evenly spaced layers are enough for a shadow.
const MOST_MOVES: usize = 300_000;

/// Something that casts a shadow. Holding it weakly keeps its address from being used again, but not its buffers.
#[derive(Clone)]
enum Caster {
    Mesh(Weak<GpuMesh>, Mat4),
    Path {
        path: Weak<GpuToolpath>,
        offset: Vec3,
        layers: [usize; 2],
        /// Of a single layer. Among others, one that is not complete makes no difference to be seen.
        moves: Option<usize>,
        visibility: Visibility,
    },
}

impl PartialEq for Caster {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Mesh(a, at), Self::Mesh(b, to)) => a.ptr_eq(b) && at == to,
            (
                Self::Path { path: a, offset: at, layers: from, moves: some, visibility: seen },
                Self::Path { path: b, offset: to, layers, moves, visibility },
            ) => a.ptr_eq(b) && at == to && from == layers && some == moves && seen == visibility,
            _ => false,
        }
    }
}

/// Layers that stand for those between them.
fn layer_stride(view: &ToolpathView) -> usize {
    view.path.source().len().div_ceil(MOST_MOVES).max(1)
}

/// The layers of `view` that cast its shadow. Moving the ends of the range changes them only now and then.
pub(crate) fn casting_layers(view: &ToolpathView) -> impl Iterator<Item = usize> {
    let stride = layer_stride(view);
    let last = view.path.source().layers().len().saturating_sub(1);
    let [low, high] = view.layers.map(|layer| layer.min(last));
    std::iter::once(low).chain((low / stride + 1..=high / stride).map(move |i| i * stride))
}

/// The shadow on one plate.
#[derive(Default)]
pub(crate) struct Ground {
    casters: Vec<Caster>,
    section: Option<SectionPlane>,
    /// Corners of the plate.
    area: [Vec2; 2],
    textures: Option<Textures>,
}

struct Textures {
    size: UVec2,
    area: [Vec2; 2],
    view: wgpu::TextureView,
    soften: [Step; 2],
    tops: wgpu::TextureView,
    soften_tops: [Step; 2],
}

/// What casts a shadow on a plate that has to be drawn.
pub(crate) struct Casting<'a> {
    pub view: &'a wgpu::TextureView,
    pub soften: &'a [Step; 2],
    /// The heights of everything, seen from above.
    pub tops: &'a wgpu::TextureView,
    pub soften_tops: &'a [Step; 2],
    pub meshes: Vec<usize>,
    pub paths: Vec<usize>,
    /// Straight down, and along the light.
    pub clips: [Mat4; 2],
    pub mm_per_pixel: f32,
    pub fade: Vec4,
}

/// Corners of the whole build plate, margins included.
pub(crate) fn plate_area(bed: &Bed) -> [Vec2; 2] {
    let margin = Vec2::splat(MARGIN);
    [bed.origin - margin - Vec2::Y * bed.front, bed.origin + bed.size + margin]
}

impl Ground {
    /// The shadows and the heights.
    pub fn views(&self) -> Option<[&wgpu::TextureView; 2]> {
        self.textures.as_ref().map(|textures| [&textures.view, &textures.tops])
    }

    pub fn memory(&self) -> u64 {
        self.textures.as_ref().map_or(0, |t| u64::from(t.size.x) * u64::from(t.size.y) * (2 * 2 + 2 * 2))
    }

    /// Notes what stands on `bed`, and returns what to draw if that is news. `finest` limits the pixels per side.
    pub fn update(
        &mut self,
        device: &wgpu::Device,
        [by, by_height]: [&Blurring; 2],
        bed: &Bed,
        scene: &Scene,
        finest: u32,
    ) -> Option<Casting<'_>> {
        let (instances, paths) = (&scene.instances, &scene.toolpaths);
        let area = plate_area(bed);
        let falls_here = |bounds: Aabb| {
            let top = bounds.max.z.max(0.0) * SLANT;
            let (min, max) = (bounds.min.truncate(), bounds.max.truncate());
            !bounds.is_empty() && min.cmple(area[1]).all() && (max + top).cmpge(area[0]).all()
        };
        let meshes = (0..instances.len()).filter(|&i| {
            let one = &instances[i];
            one.opacity >= 1.0 && !one.skin && falls_here(one.mesh.bounds().transformed(&one.matrix))
        });
        let shown = (0..paths.len()).filter(|&i| {
            let Aabb { min, max } = paths[i].path.source().bounds();
            falls_here(Aabb::new(min + paths[i].offset, max + paths[i].offset))
        });
        let (meshes, shown): (Vec<_>, Vec<_>) = (meshes.collect(), shown.collect());
        let casters: Vec<Caster> = meshes
            .iter()
            .map(|&i| Caster::Mesh(Arc::downgrade(&instances[i].mesh), instances[i].matrix))
            .chain(shown.iter().map(|&i| {
                let view = &paths[i];
                let ends = casting_layers(view).fold([usize::MAX, 0], |[a, b], l| [a.min(l), b.max(l)]);
                Caster::Path {
                    path: Arc::downgrade(&view.path),
                    offset: view.offset,
                    layers: ends,
                    moves: (view.layers[0] == view.layers[1]).then_some(view.moves),
                    visibility: view.visibility,
                }
            }))
            .collect();
        if casters == self.casters && area == self.area && scene.section == self.section {
            return None;
        }
        (self.casters, self.area, self.section) = (casters, area, scene.section);
        if self.casters.is_empty() {
            self.textures = None;
            return None;
        }
        let extent = area[1] - area[0];
        let scale = (finest as f32 / extent.max_element()).min(2.0);
        let size = (extent * scale).ceil().as_uvec2().max(UVec2::ONE);
        if self.textures.as_ref().is_none_or(|t| t.size != size || t.area != area) {
            let [view, between] = ["shadow", "half a shadow"].map(|label| by.texture(device, label, size));
            let texel = 1.0 / size.as_vec2();
            let soften = [
                by.step(device, &view, &between, texel * Vec2::X, SIGMA * scale),
                by.step(device, &between, &view, texel * Vec2::Y, SIGMA * scale),
            ];
            let [tops, between] =
                ["heights", "half the heights"].map(|label| by_height.texture(device, label, size));
            let sigma = Vec4::splat(SIGMA_TOPS * scale);
            let soften_tops = [
                by_height.step(device, &tops, &between, texel * Vec2::X, sigma),
                by_height.step(device, &between, &tops, texel * Vec2::Y, sigma),
            ];
            self.textures = Some(Textures { size, area, view, soften, tops, soften_tops });
        }
        let textures = self.textures.as_ref()?;
        let (middle, half) = ((area[0] + area[1]) * 0.5, extent * 0.5);
        let clips = [Vec2::ZERO, SLANT].map(|slant| {
            Mat4::from_cols(
                vec4(1.0 / half.x, 0.0, 0.0, 0.0),
                vec4(0.0, 1.0 / half.y, 0.0, 0.0),
                (slant / half).extend(0.0).extend(0.0),
                (-middle / half).extend(0.5).extend(1.0),
            )
        });
        Some(Casting {
            view: &textures.view,
            soften: &textures.soften,
            tops: &textures.tops,
            soften_tops: &textures.soften_tops,
            meshes,
            paths: shown,
            clips,
            mm_per_pixel: 1.0 / scale,
            fade: FADE,
        })
    }
}
