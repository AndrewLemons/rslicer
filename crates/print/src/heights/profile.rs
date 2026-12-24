use std::f64::consts::TAU;

use rslicer_geometry::EPSILON_MM;

use super::SlicingParams;

/// The most that adaptive layers change in height from one to the next, in mm.
const MAX_STEP: f64 = 0.04;

/// Distance in mm between the knots that an edit makes.
const EDIT_STEP: f64 = 0.1;

const SMOOTHING_ROUNDS: usize = 6;

/// Layer height at a height above the bottom of the model, both in mm.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Knot {
    pub z: f64,
    pub height: f64,
}

/// A part of an object with its own layer height, in mm above the bottom of the model.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HeightRange {
    pub from: f64,
    pub to: f64,
    pub height: f64,
}

/// Layer height as a function of height: straight lines between knots. Two knots at the same place make a step.
///
/// Starts at zero, ends at the height of the model, and is not scaled for shrinkage.
#[derive(Clone, Debug, PartialEq)]
pub struct HeightProfile(Vec<Knot>);

/// How to even out a profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Smoothing {
    /// How many knots on each side take part.
    pub radius: u32,
    /// Never make a layer higher than it was.
    pub keep_min: bool,
}

impl Default for Smoothing {
    fn default() -> Self {
        Self { radius: 5, keep_min: false }
    }
}

/// What a brush stroke does to the layer height.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeightEdit {
    Increase,
    Decrease,
    /// Back towards the normal layer height.
    Reduce,
    Smooth,
}

impl HeightProfile {
    /// Takes a stored profile if it still suits the object, that is, if it ends at the object's top and starts with the
    /// first layer.
    // Orca: PrintObject.cpp::PrintObject::update_layer_height_profile
    pub fn from_knots(knots: Vec<Knot>, params: &SlicingParams) -> Option<Self> {
        let (first, last) = (knots.first()?, knots.last()?);
        let fits = knots.len() >= 2
            && first.z == 0.0
            && knots.is_sorted_by(|a, b| a.z <= b.z)
            && knots.iter().all(|k| k.height > 0.0 && k.height.is_finite())
            && (last.z - params.object_height).abs() < 1e-3
            && (first.height - params.first_object_layer_height).abs() < EPSILON_MM;
        fits.then_some(Self(knots))
    }

    /// The normal layer height, but for the ranges. Where ranges overlap, the lower one goes first.
    // Orca: Slicing.cpp::layer_height_profile_from_ranges
    pub fn from_ranges(params: &SlicingParams, ranges: &[HeightRange]) -> Self {
        let mut sorted: Vec<_> = ranges.iter().copied().filter(|r| r.height > 0.0).collect();
        sorted.sort_by(|a, b| a.from.total_cmp(&b.from).then(a.to.total_cmp(&b.to)));
        if params.has_first_layer() {
            let height = params.first_object_layer_height;
            sorted.insert(0, HeightRange { from: 0.0, to: height, height });
        }
        let mut out = Self(Vec::with_capacity(2 * sorted.len() + 2));
        let mut end = 0.0;
        for (i, range) in sorted.into_iter().enumerate() {
            let is_first_layer = i == 0 && params.has_first_layer();
            let from = range.from.max(end);
            let to = if is_first_layer { range.to } else { range.to.min(params.object_height) };
            if from + EPSILON_MM >= to {
                continue;
            }
            if from > end + EPSILON_MM {
                out.append(end, params.layer_height);
                out.append(from, params.layer_height);
            }
            out.append(from, range.height);
            out.append(to, range.height);
            end = to;
        }
        if end < params.object_height {
            out.append(end, params.layer_height);
            out.append(params.object_height, params.layer_height);
        }
        out
    }

    /// Adds a knot, or moves the last one if that lies on a level stretch.
    fn append(&mut self, z: f64, height: f64) {
        let same = |a: f64, b: f64| (a - b).abs() < EPSILON_MM;
        if let [.., last] = self.0[..]
            && same(last.height, height)
        {
            if same(last.z, z) {
                return;
            }
            if let [.., before, last] = &mut self.0[..]
                && same(before.height, height)
            {
                last.z = z;
                return;
            }
        }
        self.0.push(Knot { z, height });
    }

    /// Thin layers where the surface is shallow, thick ones where it is steep. `quality` goes from 0, the finest, over
    /// 0.5, where the error is that of the normal layer height, to 1.
    // Orca: Slicing.cpp::layer_height_profile_adaptive
    pub fn adaptive(
        params: &SlicingParams,
        facets: &FacetSlopes,
        quality: f64,
        ranges: &[HeightRange],
    ) -> Self {
        let first = params.first_object_layer_height;
        let mut knots = vec![Knot { z: 0.0, height: first }];
        if params.has_first_layer() {
            knots.push(Knot { z: first, height: first });
        }
        let quality = quality.clamp(0.0, 1.0);
        let lerp = |a: f64, b: f64, t: f64| a + (b - a) * t;
        let deviation = if quality < 0.5 {
            lerp(params.min_layer_height, params.layer_height, 2.0 * quality)
        } else {
            lerp(params.layer_height, params.max_layer_height, 2.0 * quality - 1.0)
        };
        let (mut z, mut height, mut first_facet) = (first, first, 0);
        while z + EPSILON_MM < params.object_height {
            let wanted = facets.next_height(params, z, deviation, &mut first_facet);
            height = wanted.clamp(height - MAX_STEP, height + MAX_STEP);
            if let Some(range) = ranges.iter().find(|r| (r.from..=r.to).contains(&z) && r.height > 0.0) {
                height = range.height;
            }
            knots.push(Knot { z, height });
            z += height;
        }
        let gap = params.object_height - knots[knots.len() - 1].z;
        if gap > 0.0 {
            knots.push(Knot { z: params.object_height, height: params.clamp(gap) });
        }
        Self(knots)
    }

    /// Evens out the profile but for the first layer. Where layers are thin it stays closer to what it was.
    // Orca: Slicing.cpp::smooth_height_profile
    #[must_use]
    pub fn smoothed(&self, params: &SlicingParams, smoothing: Smoothing) -> Self {
        let skipped = if params.has_first_layer() { 2 } else { 0 };
        let mut knots = self.0.clone();
        if knots.len() < skipped + 3 {
            return Self(knots);
        }
        let radius = smoothing.radius.max(1) as usize;
        let sigma = 0.3 * (radius - 1) as f64 + 0.8;
        let kernel: Vec<f64> = (0..=radius).map(|i| (-0.5 * (i as f64 / sigma).powi(2)).exp()).collect();
        let (min, max) = (params.min_layer_height, params.max_layer_height);
        let span = if max > min { max - min } else { 1.0 };
        for _ in 0..SMOOTHING_ROUNDS {
            let old = knots.clone();
            for (i, knot) in knots.iter_mut().enumerate().skip(skipped) {
                let (mut sum, mut total) = (0.0, 0.0);
                for j in i.saturating_sub(radius).max(skipped)..=(i + radius).min(old.len() - 1) {
                    if (old[j].z - knot.z).abs() <= radius as f64 {
                        let weight = kernel[i.abs_diff(j)] * ((max - old[j].height).abs() / span).sqrt();
                        sum += weight * old[j].height;
                        total += weight;
                    }
                }
                let height = params.clamp(if total == 0.0 { old[i].height } else { sum / total });
                knot.height = if smoothing.keep_min { height.min(old[i].height) } else { height };
            }
        }
        Self(knots)
    }

    /// Applies a brush `band` mm wide at `z`, changing the height there by up to `delta` mm. Does nothing in or next to
    /// `ranges`, whose heights are fixed, and returns whether the profile changed.
    // Orca: Slicing.cpp::adjust_layer_height_profile
    pub fn edit(
        &mut self,
        params: &SlicingParams,
        ranges: &[HeightRange],
        edit: HeightEdit,
        z: f64,
        delta: f64,
        band: f64,
    ) -> bool {
        let bottom = if params.has_first_layer() { params.first_object_layer_height } else { 0.0 };
        let top = params.object_height;
        if !(z >= bottom && z <= top && band > 0.0) {
            return false;
        }
        let height = self.height_at(z);
        if ranges.iter().any(|r| z >= r.from - height && z <= r.to + height) {
            return false;
        }
        // Never go beyond the limits, or past the normal height.
        let delta = delta.abs();
        let delta = match edit {
            HeightEdit::Increase => delta.min(params.max_layer_height - height),
            HeightEdit::Decrease => delta.min(height - params.min_layer_height),
            HeightEdit::Reduce | HeightEdit::Smooth => delta.min((params.layer_height - height).abs()),
        };
        if delta < EPSILON_MM {
            return false;
        }
        let weight = |at: f64| {
            let offset = at - z;
            if offset.abs() < 0.5 * band { 0.5 + 0.5 * (TAU * offset / band).cos() } else { 0.0 }
        };

        // Put knots at even distances into the band, in place of those that are there.
        let (from, to) = (bottom.max(z - 0.5 * band), z + 0.5 * band);
        let split = self.0.partition_point(|k| k.z < from).max(1);
        let mut knots = self.0[..split].to_vec();
        let start = knots.len();
        let mut at = from;
        let resumed_at = loop {
            if at >= to {
                break at;
            }
            let old = self.height_left_of(at);
            let new = match edit {
                HeightEdit::Increase => old + weight(at) * delta,
                HeightEdit::Decrease => old - weight(at) * delta,
                HeightEdit::Reduce => {
                    let step = weight(at) * delta;
                    old - (old - params.layer_height).clamp(-step, step)
                }
                HeightEdit::Smooth => old,
            };
            let knot = Knot { z: at, height: params.clamp(new) };
            if at == top {
                if knots[knots.len() - 1].z + EPSILON_MM > at {
                    knots.pop();
                }
                knots.push(knot);
                break f64::INFINITY;
            }
            // Never make a segment too short to matter.
            if knots[knots.len() - 1].z + EPSILON_MM < at {
                knots.push(knot);
            }
            at = (at + EDIT_STEP).min(top);
        };
        let mut end = knots.len();
        knots.extend(self.0.iter().filter(|k| k.z >= resumed_at));
        if knots[knots.len() - 1].z + 0.5 * EPSILON_MM < top {
            knots.extend(self.0.last());
        }

        if edit == HeightEdit::Smooth {
            end = end.min(knots.len() - 1);
            for _ in 0..SMOOTHING_ROUNDS {
                let old = knots.clone();
                for i in start..end {
                    let t = 0.5 * weight(old[i].z);
                    let mean = 0.5 * (old[i - 1].height + old[i + 1].height);
                    knots[i].height = (1.0 - t) * old[i].height + t * mean;
                }
            }
        }
        self.0 = knots;
        true
    }

    pub fn knots(&self) -> &[Knot] {
        &self.0
    }

    /// Layer height at `z`. At a step it is that above the step.
    pub fn height_at(&self, z: f64) -> f64 {
        self.height_from(z, &mut 0)
    }

    /// [`height_at`](Self::height_at) for calls with growing `z`, which go on from the last `cursor`.
    pub(super) fn height_from(&self, z: f64, cursor: &mut usize) -> f64 {
        while self.0.get(*cursor + 1).is_some_and(|k| k.z <= z) {
            *cursor += 1;
        }
        self.between(*cursor, z)
    }

    /// Layer height at `z`. At a step it is that below the step.
    fn height_left_of(&self, z: f64) -> f64 {
        self.between(self.0.partition_point(|k| k.z < z).saturating_sub(1), z)
    }

    fn between(&self, i: usize, z: f64) -> f64 {
        let a = self.0[i];
        match self.0.get(i + 1) {
            Some(b) if b.z > a.z => {
                a.height + (b.height - a.height) * ((z - a.z) / (b.z - a.z)).clamp(0.0, 1.0)
            }
            _ => a.height,
        }
    }

    /// Whether all layers but the first have the normal height. Some features need that: spiral vases, for one.
    // Orca: Slicing.cpp::check_object_layers_fixed
    pub fn is_uniform(&self, params: &SlicingParams) -> bool {
        let from = if params.has_first_layer() { params.first_object_layer_height } else { 0.0 };
        let same = |height: f64| (height - params.layer_height).abs() < EPSILON_MM;
        let mut above = self.0.iter().filter(|k| k.z > from + EPSILON_MM).peekable();
        above.peek().is_none() || (same(self.height_at(from)) && above.all(|k| same(k.height)))
    }
}

/// The slopes of a mesh, as far as adaptive layer heights need them.
#[derive(Clone, Debug, Default)]
pub struct FacetSlopes(Vec<FacetSlope>);

#[derive(Clone, Copy, Debug, PartialEq)]
struct FacetSlope {
    bottom: f32,
    top: f32,
    /// Largest layer height per mm of allowed deviation.
    height_factor: f32,
}

impl FacetSlopes {
    /// Takes triangles in mm, moved to where they are printed.
    // Orca: SlicingAdaptive.cpp::SlicingAdaptive::prepare
    pub fn new(triangles: impl IntoIterator<Item = [[f32; 3]; 3]>) -> Self {
        let mut facets: Vec<_> = triangles.into_iter().filter_map(FacetSlope::new).collect();
        facets.sort_by(|a, b| a.bottom.total_cmp(&b.bottom).then(a.top.total_cmp(&b.top)));
        Self(facets)
    }

    /// Height of the layer that starts at `z`. `first` is the first facet that can still matter.
    // Orca: SlicingAdaptive.cpp::SlicingAdaptive::next_layer_height
    fn next_height(&self, params: &SlicingParams, z: f64, deviation: f64, first: &mut usize) -> f64 {
        let min = params.min_layer_height;
        let limit = |f: &FacetSlope| deviation * f64::from(f.height_factor);
        // Facets that merely touch the bottom of the layer do not count.
        let counts = |f: &FacetSlope| f64::from(f.top) >= z + EPSILON_MM;
        *first += self.0[*first..].iter().take_while(|f| f64::from(f.top) <= z).count();

        let facets = &self.0[*first..];
        let crossing = facets.partition_point(|f| f64::from(f.bottom) < z);
        let height = facets[..crossing]
            .iter()
            .filter(|f| counts(f))
            .map(limit)
            .fold(params.max_layer_height, f64::min)
            .max(min);
        let mut reduced = height;
        for facet in facets[crossing..].iter().filter(|f| counts(f)) {
            let above = f64::from(facet.bottom) - z;
            if reduced <= min || above >= reduced {
                break;
            }
            // Either suit the facet, or stop right below it.
            reduced = reduced.min(limit(facet).max(above));
        }
        reduced.max(min)
    }
}

impl FacetSlope {
    fn new([a, b, c]: [[f32; 3]; 3]) -> Option<Self> {
        let [a64, b64, c64] = [a, b, c].map(|v| v.map(f64::from));
        let edge = |from: [f64; 3], to: [f64; 3]| [to[0] - from[0], to[1] - from[1], to[2] - from[2]];
        let (u, v) = (edge(a64, b64), edge(a64, c64));
        let normal = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
        let (flat, steep) = (normal[2].abs(), normal[0].hypot(normal[1]));
        let length = flat.hypot(steep);
        if length.is_nan() || length <= 0.0 {
            return None;
        }
        // Keeps the area between the surface and the steps the same at every slope, but no rougher than on a flat top.
        const ROUGHEST: f64 = 1.0 / 0.184;
        let factor =
            if flat > 1e-5 * length { (1.44 * (steep / flat).sqrt()).min(ROUGHEST) } else { ROUGHEST };
        let z = [a[2], b[2], c[2]];
        Some(Self {
            bottom: z.into_iter().fold(f32::INFINITY, f32::min),
            top: z.into_iter().fold(f32::NEG_INFINITY, f32::max),
            height_factor: factor as f32,
        })
    }
}
