//! Colours of a model as filaments: which few colours stand for all of them, and where each of these goes.

use rayon::prelude::*;
use rslicer_config::color::Lab;
use rslicer_config::{Lookup, keys};
use rslicer_geometry::glam::{DAffine3, Vec3};
use rslicer_mesh::{MAX_PIECES, MAX_STATE, Mesh, Monitor, Paint, Painted, State, limit_pieces};
use rslicer_model::{Color, Object, Shared};

use crate::error::{FormatError, Result, check};
use crate::scene::{Looks, Scene};

/// Colours are grouped by this many bits of each channel.
const BITS: u32 = 6;
/// Places to look at in order to choose the colours.
const SAMPLES: f64 = 1e6;
/// Leaves of all divided triangles together, before the detail is reduced. Most join others of the same colour, so there can
/// be more than a project may have in the end.
const MAX_LEAVES: u64 = 8 * MAX_PIECES as u64;
/// Triangles of all parts together. Parts that share a mesh are painted one by one.
const MAX_TRIANGLES: usize = 1 << 25;
/// Triangles are never divided more often than this.
const MAX_DEPTH: u32 = 10;
/// Colours closer than this in the Oklab space count as the same.
const SAME: f32 = 0.05;
/// How much of a surface with images can have quite another colour than the nearest one chosen. Edges in photos are blurred.
const BLURRED: f64 = 0.01;

/// The colours chosen for a scene, and what is painted with them.
#[derive(Clone, Debug, Default)]
pub struct Palette {
    pub colors: Vec<Color>,
    paints: Vec<PaintedPart>,
}

#[derive(Clone, Debug)]
struct PaintedPart {
    object: usize,
    part: usize,
    /// State 1 is the first colour.
    paint: Paint,
    /// The only colour of the whole part, if there is just one.
    only: Option<usize>,
}

/// A surface with what is needed to look up its colours.
struct Source<'a> {
    looks: &'a Looks,
    mesh: &'a Mesh,
    transform: DAffine3,
}

impl Source<'_> {
    fn material(&self, triangle: usize) -> usize {
        self.looks.material_of.get(triangle).map_or(0, |m| *m as usize)
    }

    /// The colour at a point of a triangle, given by the weights of its corners.
    fn color(&self, triangle: usize, weights: Vec3) -> [u8; 3] {
        if let Some(corners) = self.looks.corner_colors.get(triangle) {
            let color = corners[0] * weights.x + corners[1] * weights.y + corners[2] * weights.z;
            return (color.clamp(Vec3::ZERO, Vec3::ONE) * 255.0).round().to_array().map(|c| c as u8);
        }
        let Some(material) = self.looks.materials.get(self.material(triangle)) else { return [255; 3] };
        if let Some(image) = &material.image
            && let Some(uvs) = self.looks.uvs.get(triangle)
        {
            let uv = uvs[0] * weights.x + uvs[1] * weights.y + uvs[2] * weights.z;
            let (width, height) = image.dimensions();
            let pixel =
                |at: f32, size: u32| ((at.rem_euclid(1.0) * size as f32) as u32).min(size.saturating_sub(1));
            let pixel = image.get_pixel_checked(pixel(uv.x, width), pixel(uv.y, height));
            return pixel.map_or([255; 3], |p| [p[0], p[1], p[2]]);
        }
        let [r, g, b, _] = material.color.0;
        [r, g, b]
    }

    /// Corners of a triangle in mm.
    fn corners(&self, triangle: usize) -> [Vec3; 3] {
        self.mesh.corners(triangle).map(|corner| self.transform.transform_point3(corner.as_dvec3()).as_vec3())
    }

    /// How often a triangle must be divided to show its colours to this detail in mm.
    fn depth(&self, triangle: usize, detail: f32) -> u32 {
        let longest = |[a, b, c]: [Vec3; 3]| a.distance(b).max(b.distance(c)).max(c.distance(a));
        let halvings = |ratio: f32| (ratio.log2().ceil().max(0.0) as u32).min(MAX_DEPTH);
        let by_size = || halvings(longest(self.corners(triangle)) / detail);
        if let Some([a, b, c]) = self.looks.corner_colors.get(triangle) {
            return if a == b && b == c { 0 } else { by_size() };
        }
        let image = self.looks.materials.get(self.material(triangle)).and_then(|m| m.image.as_ref());
        let (Some(image), Some(uvs)) = (image, self.looks.uvs.get(triangle)) else { return 0 };
        // Nothing is smaller than a pixel.
        let scale = Vec3::new(image.width() as f32, image.height() as f32, 0.0);
        by_size().min(halvings(2.0 * longest(uvs.map(|uv| uv.extend(0.0) * scale))))
    }
}

fn bin_of(color: [u8; 3]) -> usize {
    color.iter().fold(0, |bin, c| bin << BITS | (*c >> (8 - BITS)) as usize)
}

/// Distances in this space are about as large as differences look.
fn oklab(color: [f32; 3]) -> Vec3 {
    let [r, g, b] = color.map(|c| {
        let c = c / 255.0;
        if c > 0.04045 { ((c + 0.055) / 1.055).powf(2.4) } else { c / 12.92 }
    });
    let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    Vec3::new(
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    )
}

/// All colours of a kind, with the area that they cover.
#[derive(Clone, Copy)]
struct Bin {
    weight: f64,
    place: Vec3,
    color: [f64; 3],
}

fn nearest(centers: &[Vec3], place: Vec3) -> (usize, f32) {
    let distances = centers.iter().enumerate().map(|(i, center)| (i, center.distance_squared(place)));
    let (index, distance) = distances.min_by(|a, b| a.1.total_cmp(&b.1)).unwrap_or_default();
    (index, distance.sqrt())
}

/// Chooses colours one after the other, each where the ones before fit worst, until all is well.
fn choose(bins: &[Bin], most: usize, blurred: f64) -> Vec<Vec3> {
    let total: f64 = bins.iter().map(|bin| bin.weight).sum();
    let Some(first) = bins.iter().max_by(|a, b| a.weight.total_cmp(&b.weight)) else { return Vec::new() };
    let mut centers = vec![first.place];
    loop {
        for _ in 0..8 {
            let mut sums = vec![(Vec3::ZERO, 0.0f64); centers.len()];
            for bin in bins {
                let sum = &mut sums[nearest(&centers, bin.place).0];
                // The running mean.
                sum.1 += bin.weight;
                sum.0 += (bin.place - sum.0) * (bin.weight / sum.1) as f32;
            }
            for (center, (mean, weight)) in centers.iter_mut().zip(sums) {
                if weight > 0.0 {
                    *center = mean;
                }
            }
        }
        let far = bins.iter().map(|bin| (bin, nearest(&centers, bin.place).1)).filter(|(_, d)| *d > SAME);
        let (mut area, mut worst) = (0.0, None);
        for (bin, distance) in far {
            area += bin.weight;
            let error = bin.weight * (distance as f64).powi(2);
            if worst.is_none_or(|(most, _)| error > most) {
                worst = Some((error, bin.place));
            }
        }
        match worst {
            Some((_, place)) if centers.len() < most && area > total * blurred => centers.push(place),
            _ => return centers,
        }
    }
}

/// Divides a triangle until every piece has one colour. Returns the colour if there is just one for all, and writes the
/// tree in the digits of 3MF files otherwise.
fn divide(
    corners: [Vec3; 3],
    depth: u32,
    state: &impl Fn(Vec3) -> State,
    out: &mut Vec<u8>,
) -> Option<State> {
    if depth == 0 {
        return Some(state((corners[0] + corners[1] + corners[2]) / 3.0));
    }
    let start = out.len();
    let [i, j, k] = corners;
    let (m, n, o) = ((i + j) / 2.0, (j + k) / 2.0, (k + i) / 2.0);
    out.push(3);
    let mut only = None;
    let mut is_same = true;
    for (index, child) in [[m, n, o], [n, k, o], [m, j, n], [i, m, o]].into_iter().enumerate() {
        let one = divide(child, depth - 1, state, out);
        match one {
            Some(state @ 0..=2) => out.push(state << 2),
            Some(state @ 3..=17) => out.extend([12, state - 3]),
            Some(state) => out.extend([12, 15, state - 18]),
            None => {}
        }
        is_same &= one.is_some() && (index == 0 || one == only);
        only = one;
    }
    if is_same {
        out.truncate(start);
        return only;
    }
    None
}

impl Scene {
    /// Finds the colours that stand for all in the scene, `most` at the most and fewer if these are enough, and paints the
    /// surfaces with them. Small patches of colour are followed up to `detail` in mm.
    // Orca: TexturePainting.cpp::texture_to_painting, face_colors_to_painting
    pub fn palette(&self, most: usize, detail: f64, monitor: Monitor) -> Result<Palette> {
        let most = most.clamp(1, MAX_STATE as usize);
        let known = self.surfaces.iter().filter_map(|surface| {
            let part = self.objects.get(surface.object)?.parts.iter().nth(surface.part)?;
            let source = Source { looks: &surface.looks, mesh: part.mesh.mesh(), transform: part.transform };
            Some((surface, source))
        });
        let sources: Vec<_> = known.collect();

        if sources.iter().map(|(_, s)| s.mesh.triangles().len()).sum::<usize>() > MAX_TRIANGLES {
            return Err(FormatError::TooLarge("the painted surface".into()));
        }
        let area = |source: &Source, triangle: usize| {
            let [a, b, c] = source.corners(triangle);
            (b - a).cross(c - a).length() as f64 / 2.0
        };
        let count = |source: &Source| source.mesh.triangles().len();
        let total: f64 = sources.iter().flat_map(|(_, s)| (0..count(s)).map(|t| area(s, t))).sum();
        let mut bins = vec![(0.0, [0.0; 3]); 1 << (3 * BITS)];
        let mut has_images = false;
        for (_, source) in &sources {
            check(monitor)?;
            has_images |= source.looks.materials.iter().any(|m| m.image.is_some());
            for triangle in 0..count(source) {
                let area = area(source, triangle);
                let samples = match source.depth(triangle, detail as f32) {
                    0 => 1,
                    depth => ((area / total * SAMPLES) as u32).clamp(4, 1 << (2 * depth.min(8))),
                };
                // Spread evenly without a pattern.
                for sample in 0..samples {
                    let (mut x, mut y) = (
                        (0.5 + sample as f64 * 0.754_877_666_246_692_8).fract() as f32,
                        (0.5 + sample as f64 * 0.569_840_290_998_053_3).fract() as f32,
                    );
                    if x + y > 1.0 {
                        (x, y) = (1.0 - x, 1.0 - y);
                    }
                    let point =
                        if samples == 1 { Vec3::splat(1.0 / 3.0) } else { Vec3::new(1.0 - x - y, x, y) };
                    let color = source.color(triangle, point);
                    let bin = &mut bins[bin_of(color)];
                    let weight = area.max(f64::MIN_POSITIVE) / samples as f64;
                    bin.0 += weight;
                    (0..3).for_each(|c| bin.1[c] += weight * color[c] as f64);
                }
            }
        }
        let used =
            bins.iter().filter(|(weight, _)| *weight > 0.0 && weight.is_finite()).map(|(weight, sum)| {
                let color = sum.map(|c| c / weight);
                Bin { weight: *weight, place: oklab(color.map(|c| c as f32)), color }
            });
        let used: Vec<Bin> = used.collect();
        let centers = choose(&used, most, if has_images { BLURRED } else { 0.0 });
        if centers.is_empty() {
            return Ok(Palette::default());
        }
        let mut sums = vec![(0.0, [0.0; 3]); centers.len()];
        for bin in &used {
            let sum = &mut sums[nearest(&centers, bin.place).0];
            sum.0 += bin.weight;
            (0..3).for_each(|c| sum.1[c] += bin.weight * bin.color[c]);
        }
        let colors = sums.iter().map(|(weight, sum)| {
            let [r, g, b] = sum.map(|c| (c / weight.max(f64::MIN_POSITIVE)).round() as u8);
            Color::rgb(r, g, b)
        });
        let colors = colors.collect();

        // The state for each kind of colour.
        let middle =
            |bits: usize| ((bits & ((1 << BITS) - 1)) << (8 - BITS)) as f32 + (1 << (7 - BITS)) as f32;
        let states = (0..bins.len()).into_par_iter().map(|bin| {
            let (weight, sum) = bins[bin];
            let color = match weight > 0.0 {
                true => sum.map(|c| (c / weight) as f32),
                false => [bin >> (2 * BITS), bin >> BITS, bin].map(middle),
            };
            nearest(&centers, oklab(color)).0 as State + 1
        });
        let states: Vec<State> = states.collect();

        // So much detail that all fits into memory, whatever the size of the model.
        let mut detail = detail.max(1e-3) as f32;
        loop {
            let leaves = |s: &Source| {
                (0..count(s)).into_par_iter().map(|t| 1u64 << (2 * s.depth(t, detail))).sum::<u64>()
            };
            let divided: u64 = sources.iter().map(|(_, s)| leaves(s) - count(s) as u64).sum();
            if divided <= MAX_LEAVES || !detail.is_finite() {
                break;
            }
            detail *= 1.5;
        }
        let mut paints = Vec::with_capacity(sources.len());
        for (surface, source) in &sources {
            let trees = (0..count(source)).into_par_iter().map_init(Vec::new, |digits, triangle| {
                check(monitor)?;
                digits.clear();
                let state = |weights: Vec3| states[bin_of(source.color(triangle, weights))];
                let depth = source.depth(triangle, detail);
                Ok(match divide([Vec3::X, Vec3::Y, Vec3::Z], depth, &state, digits) {
                    Some(state) => (state, String::new()),
                    None => {
                        (0, digits.iter().rev().filter_map(|d| char::from_digit(*d as u32, 16)).collect())
                    }
                })
            });
            let trees: Vec<(State, String)> = trees.collect::<Result<_>>()?;
            let mut paint = Paint::default();
            for (triangle, (state, tree)) in trees.iter().enumerate() {
                if tree.is_empty() {
                    paint.set(triangle as u32, *state);
                } else {
                    paint
                        .set_hex(triangle as u32, tree)
                        .map_err(|e| crate::FormatError::damaged("", e.to_string()))?;
                }
            }
            let first = trees.first().map_or(0, |(state, _)| *state);
            let is_only = first > 0 && trees.iter().all(|(state, _)| *state == first);
            let only = is_only.then(|| first as usize - 1);
            paints.push(PaintedPart { object: surface.object, part: surface.part, paint, only });
        }
        let mut limited = Vec::with_capacity(paints.len());
        for (painted, (_, Source { mesh, transform, .. })) in paints.iter_mut().zip(&sources) {
            let scale = transform.matrix3.determinant().abs().cbrt();
            limited.push(Painted { mesh, paint: std::mem::take(&mut painted.paint), scale, copies: 1 });
        }
        limit_pieces(&mut limited, MAX_PIECES);
        let limited: Vec<Paint> = limited.into_iter().map(|painted| painted.paint).collect();
        paints.iter_mut().zip(limited).for_each(|(painted, paint)| painted.paint = paint);
        Ok(Palette { colors, paints })
    }
}

/// Gives an object, its parts and what is painted on them other filaments: `slot` has the new one for each old one, both
/// counted from zero. What has no filament of its own stays that way.
pub fn change_filaments(object: &mut Object, slot: impl Fn(usize) -> usize) {
    if object.settings.contains(keys::FILAMENT_FOR_OBJECT) {
        object.set_filament(slot(object.filament()));
    }
    object
        .parts
        .edit_where(|part| part.filament().is_some(), |part| part.set_filament(part.filament().map(&slot)));
    object.parts.edit_where(
        |part| !part.paint.color.is_empty(),
        |part| part.paint.color = Shared::new(repaint(&part.paint.color, &slot)),
    );
}

fn repaint(paint: &Paint, slot: impl Fn(usize) -> usize) -> Paint {
    paint.map(|state| match state {
        0 => 0,
        state => (slot(state as usize - 1) + 1).min(MAX_STATE as usize) as State,
    })
}

impl Palette {
    /// For each colour the filament that looks most like it.
    // Orca: TexturePainting.cpp::match_clusters_to_filaments
    pub fn nearest(&self, filaments: &[Color]) -> Vec<usize> {
        let lab = |color: &Color| Lab::new([color.0[0], color.0[1], color.0[2]]);
        let filaments: Vec<Lab> = filaments.iter().map(lab).collect();
        let nearest = |color: &Color| {
            let color = lab(color);
            let distances = filaments.iter().map(|filament| color.distance(filament)).enumerate();
            distances.min_by(|a, b| a.1.total_cmp(&b.1)).map_or(0, |(index, _)| index)
        };
        self.colors.iter().map(nearest).collect()
    }

    /// Paints the scene that this palette was made for. `slots` has the filament slot of each colour, counted from zero.
    // Orca: TexturePainting.cpp::apply_painted_mesh_to_volume
    pub fn apply(&self, scene: &mut Scene, slots: &[usize]) {
        let slot = |color: usize| slots.get(color).copied().unwrap_or(0);
        for painted in &self.paints {
            let Some(object) = scene.objects.get_mut(painted.object) else { continue };
            if painted.part >= object.parts.len() {
                continue;
            }
            let part = object.parts.at_mut(painted.part);
            match painted.only {
                Some(color) => part.set_filament(Some(slot(color))),
                None => part.paint.color = Shared::new(repaint(&painted.paint, slot)),
            }
        }
    }
}
