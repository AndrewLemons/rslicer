//! How deep inside the object points are, for infill that gets sparser there.

use std::collections::VecDeque;
use std::f64::consts::{PI, TAU};

use rayon::prelude::*;
use rslicer_config::enums::{AdaptiveInfillGradient, AdaptiveInfillMode};
use rslicer_geometry::{
    AreaOps, MultiPolygon, Point, Polygon, Rect, UNITS_PER_MM,
    glam::{DVec2, DVec3},
    iso_contours,
};
use rslicer_print::{Job, SliceError};

/// 4 MB of depths. Finer cells would not change much.
const MAX_NODES: f64 = (1 << 20) as f64;
/// In mm.
const MIN_CELL: f64 = 0.5;
/// Two deep places are separate lobes if it is shallower than this share of the shallower one between them.
const NECK: f64 = 0.8;
/// Lobes shallower than this share of the deepest one in the body do not count.
const MIN_LOBE: f64 = 0.3;
/// A lobe reaches twice as far as the border with its neighbour, so that the border is half way to the surface.
const LOBE_REACH: f64 = 2.0;
/// Over what difference in relative distance the patterns of two lobes blend.
const BLEND_WIDTH: f64 = 0.1;
/// Lobes that blend at one point.
const MAX_BLEND: usize = 4;
/// Neighbouring levels of density differ by at most this factor. Fewer levels mean fewer lines along the borders.
const SHELL_RATIO: f64 = 1.5;
const BLEND_RATIO: f64 = 2.5;
/// Steps from the center of a lobe to the surface.
const SAMPLES: usize = 32;
/// Directions from the center of a lobe, around the z axis and from pole to pole.
const AZIMUTHS: usize = 48;
const POLARS: usize = 24;

/// The object on a grid. Lengths in mm.
#[derive(Clone, Debug)]
struct Grid {
    origin: DVec3,
    cell: f64,
    size: [usize; 3],
}

impl Grid {
    /// With a node to spare on every side, so that the border is outside.
    fn new(min: DVec3, max: DVec3) -> Self {
        let extent = max - min;
        let mut cell = (extent.element_product() / MAX_NODES).cbrt().max(MIN_CELL);
        let size = |cell: f64| extent.to_array().map(|length| (length / cell).ceil() as usize + 3);
        while size(cell).iter().map(|&n| n as f64).product::<f64>() > MAX_NODES {
            cell *= 1.1;
        }
        Self { origin: min - cell, cell, size: size(cell) }
    }

    fn len(&self) -> usize {
        self.size.iter().product()
    }

    fn strides(&self) -> [usize; 3] {
        [1, self.size[0], self.size[0] * self.size[1]]
    }

    fn index(&self, node: [usize; 3]) -> usize {
        (node[2] * self.size[1] + node[1]) * self.size[0] + node[0]
    }

    fn node(&self, i: usize) -> [usize; 3] {
        [i % self.size[0], i / self.size[0] % self.size[1], i / (self.size[0] * self.size[1])]
    }

    fn position(&self, i: usize) -> DVec3 {
        self.origin + self.cell * DVec3::from_array(self.node(i).map(|n| n as f64))
    }

    fn nearest(&self, p: DVec3) -> Option<usize> {
        let node = ((p - self.origin) / self.cell).round().to_array();
        let inside = node.iter().zip(self.size).all(|(&n, size)| n >= 0.0 && n < size as f64);
        inside.then(|| self.index(node.map(|n| n as usize)))
    }

    fn clamped(&self, p: DVec3) -> [usize; 3] {
        let node = ((p - self.origin) / self.cell).round().to_array();
        std::array::from_fn(|axis| node[axis].clamp(0.0, (self.size[axis] - 1) as f64) as usize)
    }
}

/// A part of the object around one of its deepest points.
#[derive(Clone, Debug)]
struct Lobe {
    center: DVec3,
    depth: f64,
    /// From the center to the surface, in all directions.
    reach: Vec<f32>,
    /// Mean depth in the cone from the center, `SAMPLES + 1` values for every direction, for
    /// [`AdaptiveInfillMode::DistanceWarp`].
    mean_depth: Vec<f32>,
}

#[derive(Clone, Debug)]
struct Body {
    lobes: std::ops::Range<usize>,
    /// Of its deepest point, in mm.
    depth: f64,
}

/// Where a point is between the center of a lobe and the surface.
#[derive(Clone, Copy, Debug)]
struct Radial {
    center: DVec3,
    /// From 0 at the center to 1 at the surface.
    distance: f64,
    weight: f64,
}

/// How deep inside the object each point is.
// Orca: Fill/AdaptiveInfillField.cpp
#[derive(Clone, Debug)]
pub(crate) struct Field {
    pub mode: AdaptiveInfillMode,
    /// The axis that all sections are normal to that are looked at on their own, if any.
    axis: Option<usize>,
    grid: Grid,
    /// The nearest body to each node.
    body: Vec<u32>,
    bodies: Vec<Body>,
    lobes: Vec<Lobe>,
    /// The nearest section that is not empty, for each section.
    section: Vec<usize>,
    /// Relative to the deepest point of the body.
    depth: Vec<f32>,
}

const NOWHERE: u32 = u32::MAX;

/// The part of the object between two heights in mm.
#[derive(Clone, Copy)]
pub(crate) struct Slab<'a> {
    pub bottom: f64,
    pub top: f64,
    pub area: &'a MultiPolygon,
}

impl Field {
    /// `None` if the object is too thin to be graded.
    pub fn new(
        job: &Job,
        slabs: &[Slab<'_>],
        bounds: Rect,
        mode: AdaptiveInfillMode,
    ) -> Result<Option<Self>, SliceError> {
        use AdaptiveInfillMode as M;
        let (Some(first), Some(last)) = (slabs.first(), slabs.last()) else { return Ok(None) };
        let axis = match mode {
            M::NormalX => Some(0),
            M::NormalY => Some(1),
            M::NormalZ => Some(2),
            _ => None,
        };
        let grid = Grid::new(
            (bounds.min.as_f64() / UNITS_PER_MM).extend(first.bottom),
            (bounds.max.as_f64() / UNITS_PER_MM).extend(last.top),
        );
        // Squared distance to the outside, in cells.
        let mut squared = vec![0_f32; grid.len()];
        squared.par_chunks_mut(grid.size[0] * grid.size[1]).enumerate().for_each(|(k, nodes)| {
            let z = grid.origin.z + k as f64 * grid.cell;
            let slab = slabs.get(slabs.partition_point(|s| s.top < z));
            if let Some(slab) = slab.filter(|s| s.bottom < z) {
                rasterize(slab.area, &grid, nodes);
            }
        });
        for across in (0..3).filter(|&a| Some(a) != axis) {
            job.check()?;
            to_distances(&mut squared, &grid, across);
        }
        job.check()?;

        let mut out = Self {
            mode,
            axis,
            grid,
            body: Vec::new(),
            bodies: Vec::new(),
            lobes: Vec::new(),
            section: Vec::new(),
            depth: Vec::new(),
        };
        let has_lobes = !matches!(mode, M::SteppedShells | M::SmoothBlend);
        out.find_bodies(job, &squared, has_lobes)?;
        if out.bodies.is_empty() {
            return Ok(None);
        }
        if !has_lobes || mode == M::DistanceWarp {
            let relative = |(&squared, &body): (&f32, &u32)| {
                let body = out.bodies.get(body as usize)?;
                Some((out.length(squared) / body.depth).clamp(0.0, 1.0) as f32)
            };
            out.depth = squared.iter().zip(&out.body).map(|d| relative(d).unwrap_or(0.0)).collect();
        }
        if !has_lobes {
            out.body = Vec::new();
            return Ok(Some(out));
        }
        let shapes: Vec<_> = out
            .bodies
            .par_iter()
            .enumerate()
            .flat_map(|(id, body)| body.lobes.clone().into_par_iter().map(move |lobe| (lobe, id)))
            .map(|(lobe, id)| out.shape(lobe, id as u32))
            .collect();
        for (lobe, (reach, mean_depth)) in out.lobes.iter_mut().zip(shapes) {
            (lobe.reach, lobe.mean_depth) = (reach, mean_depth);
        }
        out.spread_bodies();
        Ok(Some(out))
    }

    /// From the squared distance to an outside node in cells to that to the surface in mm.
    fn length(&self, squared: f32) -> f64 {
        (f64::from(squared).sqrt() - 0.5) * self.grid.cell
    }

    /// Steps to the nodes beside one that belong together.
    fn steps(&self) -> impl Iterator<Item = (usize, isize)> + Clone + use<> {
        let (strides, axis) = (self.grid.strides(), self.axis);
        let across = (0..3).filter(move |&a| Some(a) != axis);
        across.flat_map(move |a| [(a, strides[a] as isize), (a, -(strides[a] as isize))])
    }

    /// Finds the connected parts of the object, and the lobes of each.
    fn find_bodies(&mut self, job: &Job, squared: &[f32], has_lobes: bool) -> Result<(), SliceError> {
        self.body = vec![NOWHERE; squared.len()];
        let steps: Vec<isize> = self.steps().map(|(_, step)| step).collect();
        let strides = self.grid.strides().map(|s| s as isize);
        let around: Vec<isize> = (0..27)
            .map(|i| [i % 3 - 1, i / 3 % 3 - 1, i / 9 - 1])
            .filter(|d| *d != [0; 3] && self.axis.is_none_or(|axis| d[axis] == 0))
            .map(|d| d.iter().zip(strides).map(|(d, stride)| d * stride).sum())
            .collect();
        let mut nodes = Vec::new();
        for seed in 0..squared.len() {
            if squared[seed] == 0.0 || self.body[seed] != NOWHERE {
                continue;
            }
            let id = self.bodies.len() as u32;
            nodes.clear();
            nodes.push(seed);
            self.body[seed] = id;
            let (mut next, mut deepest) = (0, 0_f32);
            while let Some(&node) = nodes.get(next) {
                next += 1;
                deepest = deepest.max(squared[node]);
                for step in &steps {
                    let j = node.wrapping_add_signed(*step);
                    if squared[j] > 0.0 && self.body[j] == NOWHERE {
                        self.body[j] = id;
                        nodes.push(j);
                    }
                }
            }
            let first = self.lobes.len();
            if has_lobes {
                let limit = (MIN_LOBE * MIN_LOBE) as f32 * deepest;
                let is_peak = |&i: &usize| {
                    let is_top = |step: &isize| squared[i.wrapping_add_signed(*step)] <= squared[i];
                    squared[i] >= limit && around.iter().all(is_top)
                };
                let mut peaks: Vec<usize> = nodes.iter().copied().filter(is_peak).collect();
                peaks.sort_unstable_by(|&a, &b| squared[b].total_cmp(&squared[a]).then(a.cmp(&b)));
                while !peaks.is_empty() {
                    job.check()?;
                    let lobe = self.take_lobe(&mut peaks, squared);
                    self.lobes.push(lobe);
                }
            }
            self.bodies.push(Body { lobes: first..self.lobes.len(), depth: self.length(deepest) });
        }
        Ok(())
    }

    /// Makes a lobe around the first of the peaks, and removes those that belong to it.
    fn take_lobe(&self, peaks: &mut Vec<usize>, squared: &[f32]) -> Lobe {
        let grid = &self.grid;
        let first = peaks[0];
        let (from, depth) = (grid.position(first), squared[first]);
        let is_apart = |peak: usize| {
            let to = grid.position(peak);
            let limit = NECK * NECK * f64::from(depth.min(squared[peak]));
            let count = (from.distance(to) / (0.5 * grid.cell)).ceil() as usize;
            (1..count).any(|i| {
                let node = grid.nearest(from.lerp(to, i as f64 / count as f64));
                node.is_none_or(|node| f64::from(squared[node]) < limit)
            })
        };
        let apart: Vec<bool> = peaks.par_iter().map(|&peak| peak != first && is_apart(peak)).collect();
        // Where the depth is the same along a line or over an area, the center is in the middle.
        let level = |peak: usize| squared[peak].sqrt() >= depth.sqrt() - 1.0;
        let tied: Vec<DVec3> = peaks
            .iter()
            .zip(&apart)
            .filter(|&(&peak, &apart)| !apart && level(peak))
            .map(|(&peak, _)| grid.position(peak))
            .collect();
        let middle = tied.iter().sum::<DVec3>() / tied.len() as f64;
        let center = tied
            .iter()
            .copied()
            .min_by(|a, b| a.distance_squared(middle).total_cmp(&b.distance_squared(middle)));
        let mut apart = apart.into_iter();
        peaks.retain(|_| apart.next().unwrap_or(false));
        Lobe {
            center: center.unwrap_or(from),
            depth: self.length(depth),
            reach: Vec::new(),
            mean_depth: Vec::new(),
        }
    }

    fn rows(&self) -> usize {
        if self.axis.is_none() { POLARS } else { 1 }
    }

    fn direction(&self, i: usize) -> DVec3 {
        let (sin, cos) = ((i % AZIMUTHS) as f64 * TAU / AZIMUTHS as f64).sin_cos();
        match self.axis {
            None => {
                let (across, up) = (((i / AZIMUTHS) as f64 + 0.5) * PI / POLARS as f64).sin_cos();
                DVec3::new(across * cos, across * sin, up)
            }
            Some(axis) => {
                let mut out = DVec3::ZERO;
                out[(axis + 1) % 3] = cos;
                out[(axis + 2) % 3] = sin;
                out
            }
        }
    }

    /// How far a lobe reaches in all directions, and the mean depth on the way if it is needed.
    ///
    /// Towards a neighbour, a lobe ends early.
    fn shape(&self, index: usize, body: u32) -> (Vec<f32>, Vec<f32>) {
        let lobe = &self.lobes[index];
        // With the distance from which on each can be nearer.
        let mut others: Vec<(f64, &Lobe)> = self.bodies[body as usize]
            .lobes
            .clone()
            .filter(|&i| i != index)
            .map(|i| &self.lobes[i])
            .map(|other| (other.center.distance(lobe.center) / (1.0 + other.depth / lobe.depth), other))
            .collect();
        others.sort_by(|a, b| a.0.total_cmp(&b.0));
        let is_in_other = |p: DVec3, r: f64| {
            let near = others.iter().take_while(|other| other.0 < r);
            near.into_iter().any(|(_, other)| p.distance(other.center) / other.depth < r / lobe.depth)
        };
        let step = 0.5 * self.grid.cell;
        let count = self.rows() * AZIMUTHS;
        let mut reach: Vec<f64> = (0..count)
            .map(|i| {
                let direction = self.direction(i);
                let (mut r, mut limit) = (0.0, f64::INFINITY);
                loop {
                    let next = r + step;
                    let p = lobe.center + next * direction;
                    let inside = self.grid.nearest(p).is_some_and(|node| self.body[node] == body);
                    if !inside || next >= limit {
                        break;
                    }
                    if limit == f64::INFINITY && is_in_other(p, next) {
                        limit = LOBE_REACH * next;
                    }
                    r = next;
                }
                (r + 0.5 * step).min(limit).ln()
            })
            .collect();
        blur(&mut reach, 1);
        reach.iter_mut().for_each(|r| *r = r.exp());
        let mut mean = Vec::new();
        if self.mode == AdaptiveInfillMode::DistanceWarp {
            for (i, reach) in reach.iter().enumerate() {
                let direction = self.direction(i);
                let (mut integral, mut previous) = (0.0, self.depth(lobe.center));
                mean.push(previous);
                for k in 1..=SAMPLES {
                    // Exact for a depth of a + b t between the samples, weighted by t².
                    let (t0, t1) = ((k - 1) as f64 / SAMPLES as f64, k as f64 / SAMPLES as f64);
                    let depth = self.depth(lobe.center + t1 * reach * direction);
                    let b = (depth - previous) * SAMPLES as f64;
                    let a = previous - b * t0;
                    integral += a * (t1.powi(3) - t0.powi(3)) / 3.0 + b * (t1.powi(4) - t0.powi(4)) / 4.0;
                    previous = depth;
                    mean.push(3.0 * integral / t1.powi(3));
                }
            }
            // Sharp differences would shear the pattern along the layer, which takes more lines.
            blur(&mut mean, SAMPLES + 1);
        }
        let narrow = |values: Vec<f64>| values.into_iter().map(|v| v as f32).collect();
        (narrow(reach), narrow(mean))
    }

    /// Gives each node outside to the nearest body, in the same section.
    fn spread_bodies(&mut self) {
        if let Some(axis) = self.axis {
            let count = self.grid.size[axis];
            let mut filled = vec![false; count];
            for (i, _) in self.body.iter().enumerate().filter(|&(_, &body)| body != NOWHERE) {
                filled[self.grid.node(i)[axis]] = true;
            }
            let nearest = |k: usize| {
                (0..count).find_map(|d| {
                    let below = k.checked_sub(d).filter(|&k| filled[k]);
                    below.or_else(|| (k + d < count && filled[k + d]).then_some(k + d))
                })
            };
            self.section = (0..count).map(|k| nearest(k).unwrap_or(k)).collect();
        }
        if self.bodies.len() == 1 {
            self.body.fill(0);
            return;
        }
        let steps: Vec<_> = self.steps().collect();
        let mut queue: VecDeque<usize> = (0..self.body.len()).filter(|&i| self.body[i] != NOWHERE).collect();
        while let Some(i) = queue.pop_front() {
            let node = self.grid.node(i);
            for &(axis, step) in &steps {
                let exists = if step > 0 { node[axis] + 1 < self.grid.size[axis] } else { node[axis] > 0 };
                let j = i.wrapping_add_signed(step);
                if exists && self.body[j] == NOWHERE {
                    self.body[j] = self.body[i];
                    queue.push_back(j);
                }
            }
        }
    }

    /// From 0 at the surface to 1 at the deepest point of the body.
    fn depth(&self, p: DVec3) -> f64 {
        let at = (p - self.grid.origin) / self.grid.cell;
        let mut low = [0; 3];
        let mut share = [0.0; 3];
        for axis in 0..3 {
            low[axis] = at[axis].floor().clamp(0.0, (self.grid.size[axis] - 2) as f64) as usize;
            share[axis] = (at[axis] - low[axis] as f64).clamp(0.0, 1.0);
        }
        (0..8)
            .map(|corner: usize| {
                let high = [corner & 1, corner >> 1 & 1, corner >> 2];
                let weight: f64 =
                    (0..3).map(|a| if high[a] == 1 { share[a] } else { 1.0 - share[a] }).product();
                let node = std::array::from_fn(|a| low[a] + high[a]);
                weight * f64::from(self.depth[self.grid.index(node)])
            })
            .sum()
    }

    /// Where a point is in the lobes that it belongs to. The weights sum to one.
    fn radials(&self, p: DVec3, visit: &mut impl FnMut(Radial)) {
        let mut node = self.grid.clamped(p);
        let Some(axis) = self.axis else { return self.radials_in_body(node, p, 1.0, visit) };
        let count = self.grid.size[axis];
        let at = ((p[axis] - self.grid.origin[axis]) / self.grid.cell).clamp(0.0, (count - 1) as f64);
        let k = (at as usize).min(count - 2);
        let share = at - k as f64;
        for (k, weight) in [(k, 1.0 - share), (k + 1, share)] {
            if weight > 0.0 {
                node[axis] = self.section[k];
                self.radials_in_body(node, p, weight, visit);
            }
        }
    }

    fn radials_in_body(&self, node: [usize; 3], p: DVec3, weight: f64, visit: &mut impl FnMut(Radial)) {
        let lobes = &self.lobes[self.bodies[self.body[self.grid.index(node)] as usize].lobes.clone()];
        let radial = |lobe: &Lobe, weight: f64| Radial {
            center: lobe.center,
            distance: self.radial_distance(lobe, p),
            weight,
        };
        if let [lobe] = lobes {
            visit(radial(lobe, weight));
            return;
        }
        // Those nearest for their size.
        let mut nearest = [(f64::INFINITY, 0); MAX_BLEND];
        for (i, lobe) in lobes.iter().enumerate() {
            let distance = self.offset(p, lobe.center).length() / lobe.depth;
            let place = nearest.partition_point(|n| n.0 <= distance);
            if place < MAX_BLEND {
                nearest.copy_within(place..MAX_BLEND - 1, place + 1);
                nearest[place] = (distance, i);
            }
        }
        let blend = nearest.map(|(distance, _)| {
            let u = (0.5 - (distance - nearest[0].0) / BLEND_WIDTH).max(0.0);
            smooth_step(u)
        });
        let total: f64 = blend.iter().sum();
        for ((_, lobe), blend) in nearest.into_iter().zip(blend).filter(|(_, blend)| *blend > 0.0) {
            visit(radial(&lobes[lobe], weight * blend / total));
        }
    }

    fn offset(&self, p: DVec3, center: DVec3) -> DVec3 {
        let mut out = p - center;
        if let Some(axis) = self.axis {
            out[axis] = 0.0;
        }
        out
    }

    fn radial_distance(&self, lobe: &Lobe, p: DVec3) -> f64 {
        let v = self.offset(p, lobe.center);
        let r = v.length();
        // The distance at which a depth that falls linearly has the same mean, which is 1 - 3/4 of it.
        let warp = |mean: f64| (4.0 / 3.0 * (1.0 - mean)).max(0.0);
        if r < 1e-4 {
            return lobe.mean_depth.first().map_or(0.0, |&mean| warp(mean.into()));
        }
        let (row, across, azimuth) = match self.axis {
            None => {
                let polar = (v.z / r).clamp(-1.0, 1.0).acos() / PI * POLARS as f64 - 0.5;
                let polar = polar.clamp(0.0, (POLARS - 1) as f64);
                let row = (polar as usize).min(POLARS - 2);
                (row, polar - row as f64, v.y.atan2(v.x))
            }
            Some(axis) => (0, 0.0, v[(axis + 2) % 3].atan2(v[(axis + 1) % 3])),
        };
        let azimuth = azimuth.rem_euclid(TAU) * AZIMUTHS as f64 / TAU;
        let along = azimuth.fract();
        let column = azimuth as usize % AZIMUTHS;
        let next = (column + 1) % AZIMUTHS;
        let between = |at: &dyn Fn(usize) -> f64| {
            let in_row =
                |row: usize| at(row * AZIMUTHS + column) * (1.0 - along) + at(row * AZIMUTHS + next) * along;
            if across > 0.0 { in_row(row) * (1.0 - across) + in_row(row + 1) * across } else { in_row(row) }
        };
        let distance = r / between(&|i| lobe.reach[i].into());
        if lobe.mean_depth.is_empty() {
            return distance;
        }
        warp(between(&|i| {
            let mean = &lobe.mean_depth[i * (SAMPLES + 1)..][..=SAMPLES];
            if distance >= 1.0 {
                // Beyond the surface there is no depth.
                return f64::from(mean[SAMPLES]) / distance.powi(3);
            }
            let x = distance * SAMPLES as f64;
            let k = (x as usize).min(SAMPLES - 1);
            f64::from(mean[k]) + f64::from(mean[k + 1] - mean[k]) * (x - k as f64)
        }))
    }
}

fn smooth_step(u: f64) -> f64 {
    u * u * (3.0 - 2.0 * u)
}

/// Marks the nodes of a section that are inside.
fn rasterize(area: &MultiPolygon, grid: &Grid, nodes: &mut [f32]) {
    let to_grid = |p: Point| (p.as_f64() / UNITS_PER_MM - grid.origin.truncate()) / grid.cell;
    let mut crossings = vec![Vec::new(); grid.size[1]];
    for segment in area.rings().flat_map(|ring| ring.segments()) {
        let (a, b) = (to_grid(segment.a), to_grid(segment.b));
        let rows =
            a.y.min(b.y).ceil().max(0.0) as usize..(a.y.max(b.y).ceil().max(0.0) as usize).min(grid.size[1]);
        for row in rows {
            crossings[row].push(a.x + (b.x - a.x) * (row as f64 - a.y) / (b.y - a.y));
        }
    }
    for (row, crossings) in nodes.chunks_exact_mut(grid.size[0]).zip(&mut crossings) {
        crossings.sort_unstable_by(f64::total_cmp);
        for &[from, to] in crossings.as_chunks::<2>().0 {
            let to = (to.ceil().max(0.0) as usize).min(row.len());
            let from = (from.ceil().max(0.0) as usize).min(to);
            row[from..to].fill(f32::INFINITY);
        }
    }
}

/// Combines squared distances along two axes with those along a third one.
fn to_distances(grid: &mut [f32], shape: &Grid, axis: usize) {
    let stride = shape.strides()[axis];
    let count = shape.size[axis];
    let mut line = Transform::default();
    let (mut values, mut out) = (vec![0.0; count], vec![0.0; count]);
    for first in (0..grid.len()).filter(|&i| shape.node(i)[axis] == 0) {
        for (i, value) in values.iter_mut().enumerate() {
            *value = grid[first + i * stride];
        }
        line.run(&values, &mut out);
        for (i, value) in out.iter().enumerate() {
            grid[first + i * stride] = *value;
        }
    }
}

/// The lower envelope of parabolas, after Felzenszwalb and Huttenlocher.
#[derive(Default)]
struct Transform {
    /// The parabolas of the envelope, and where each begins.
    parts: Vec<(usize, f64)>,
}

impl Transform {
    fn run(&mut self, values: &[f32], out: &mut [f32]) {
        self.parts.clear();
        for (q, &value) in values.iter().enumerate().filter(|(_, v)| v.is_finite()) {
            let height = |q: usize, value: f32| f64::from(value) + (q * q) as f64;
            let mut start = f64::NEG_INFINITY;
            while let Some(&(v, from)) = self.parts.last() {
                start = (height(q, value) - height(v, values[v])) / (2 * (q - v)) as f64;
                if start > from {
                    break;
                }
                self.parts.pop();
                start = f64::NEG_INFINITY;
            }
            self.parts.push((q, start));
        }
        if self.parts.is_empty() {
            out.fill(f32::INFINITY);
            return;
        }
        let mut part = 0;
        for (q, out) in out.iter_mut().enumerate() {
            while self.parts.get(part + 1).is_some_and(|next| next.1 < q as f64) {
                part += 1;
            }
            let v = self.parts[part].0;
            *out = (q.abs_diff(v).pow(2) as f64 + f64::from(values[v])) as f32;
        }
    }
}

/// Averages the values of neighbouring directions, twice. Each has `count` of them.
fn blur(values: &mut Vec<f64>, count: usize) {
    let rows = values.len() / count / AZIMUTHS;
    for _ in 0..2 {
        let mut out = Vec::with_capacity(values.len());
        for row in 0..rows {
            for column in 0..AZIMUTHS {
                let near = [row.saturating_sub(1), row, (row + 1).min(rows - 1)];
                let beside = [(column + AZIMUTHS - 1) % AZIMUTHS, column, (column + 1) % AZIMUTHS];
                for k in 0..count {
                    let at = |row: usize, column: usize| values[(row * AZIMUTHS + column) * count + k];
                    let sum: f64 = near.iter().flat_map(|&r| beside.map(|c| at(r, c))).sum();
                    out.push(sum / 9.0);
                }
            }
        }
        *values = out;
    }
}

/// How the pattern grows from the surface to the deepest point.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Growth {
    /// The scale of the pattern at the deepest point relative to that at the surface.
    pub ratio: f64,
    pub gradient: AdaptiveInfillGradient,
}

impl Growth {
    /// The scale of the pattern at a depth from 0 to 1.
    fn at(&self, depth: f64) -> f64 {
        match self.gradient {
            AdaptiveInfillGradient::Linear => 1.0 + (self.ratio - 1.0) * depth,
            AdaptiveInfillGradient::Quadratic => 1.0 + (self.ratio - 1.0) * depth * depth,
            AdaptiveInfillGradient::Exponential => self.ratio.powf(depth),
        }
    }
}

/// Steps of density from the surface inwards.
#[derive(Clone, Copy, Debug)]
struct Levels {
    growth: Growth,
    /// The last level. There is only the first if the density is the same everywhere.
    last: u32,
}

impl Levels {
    fn new(growth: Growth, step: f64) -> Self {
        Self { growth, last: (growth.ratio.ln().abs() / step.ln() - 1e-4).ceil().max(0.0) as u32 }
    }

    fn scale(&self, level: u32) -> f64 {
        if self.last == 0 { 1.0 } else { self.growth.ratio.powf(f64::from(level) / f64::from(self.last)) }
    }

    /// The level at a depth, with fractions.
    fn at(&self, depth: f64) -> f64 {
        if self.last == 0 {
            return 0.0;
        }
        f64::from(self.last) * self.growth.at(depth).ln() / self.growth.ratio.ln()
    }
}

/// How much the pattern around the center of a lobe is stretched, so that its cells have the size for their depth.
struct Stretch([f64; 257], i32);

impl Stretch {
    fn new(growth: Growth, dimensions: i32) -> Self {
        let mut out = [growth.at(1.0); 257];
        let last = (out.len() - 1) as f64;
        let mut volume = 0.0;
        for (i, scale) in out.iter_mut().enumerate().skip(1) {
            let (inner, outer) = ((i - 1) as f64 / last, i as f64 / last);
            volume +=
                (outer.powi(dimensions) - inner.powi(dimensions)) * growth.at(1.0 - 0.5 * (inner + outer));
            *scale = volume / outer.powi(dimensions);
        }
        Self(out, dimensions)
    }

    fn at(&self, distance: f64) -> f64 {
        let last = self.0.len() - 1;
        if distance >= 1.0 {
            let volume = distance.powi(self.1);
            return (self.0[last] + volume - 1.0) / volume;
        }
        let x = distance * last as f64;
        let i = (x as usize).min(last - 1);
        self.0[i] + (self.0[i + 1] - self.0[i]) * (x - i as f64)
    }
}

/// A pattern given by where a function of three angles is zero, graded by depth.
pub(crate) struct Graded<'a> {
    field: &'a Field,
    /// The function, which repeats after a full turn.
    surface: fn(DVec3) -> f64,
    /// Radians per mm at the surface.
    frequency: f64,
    growth: Growth,
    levels: Levels,
    stretch: Stretch,
    /// Where the pattern has its origin in the object, in mm.
    origin: DVec2,
    /// The direction of its x axis.
    turn: DVec2,
}

impl<'a> Graded<'a> {
    pub fn new(
        field: &'a Field,
        surface: fn(DVec3) -> f64,
        frequency: f64,
        growth: Growth,
        origin: DVec2,
        angle: f64,
    ) -> Self {
        let growth = Growth { ratio: growth.ratio.max(1e-3), ..growth };
        let dimensions = if field.axis.is_some() { 2 } else { 3 };
        Self {
            field,
            surface,
            frequency,
            growth,
            levels: Levels::new(growth, BLEND_RATIO),
            stretch: Stretch::new(growth, dimensions),
            origin,
            turn: DVec2::from_angle(angle),
        }
    }

    /// The function at `p`, which is in mm from the origin of the pattern.
    // Orca: AdaptiveInfillField.cpp::AdaptiveTpmsField::get_scalar
    pub fn value(&self, p: DVec3) -> f64 {
        let turned = self.turn.rotate(p.truncate()).extend(p.z);
        let in_object = turned + self.origin.extend(0.0);
        if self.field.mode == AdaptiveInfillMode::SmoothBlend {
            let lattice = |level: u32| (self.surface)(p * (self.frequency * self.levels.scale(level)));
            if self.levels.last == 0 {
                return lattice(0);
            }
            let level = self.levels.at(self.field.depth(in_object)).clamp(0.0, self.levels.last.into());
            let below = (level as u32).min(self.levels.last - 1);
            let share = smooth_step(level - f64::from(below));
            let part = |share: f64, level| if share > 0.0 { share * lattice(level) } else { 0.0 };
            return part(1.0 - share, below) + part(share, below + 1);
        }
        let back = DVec2::new(self.turn.x, -self.turn.y);
        let mut sum = 0.0;
        self.field.radials(in_object, &mut |radial| {
            let mut q = self.frequency * self.stretch.at(radial.distance) * (in_object - radial.center);
            if let Some(axis) = self.field.axis {
                // The cells are as long along the axis as in the middle.
                q[axis] = self.frequency * self.growth.ratio * turned[axis];
            }
            sum += radial.weight * (self.surface)(back.rotate(q.truncate()).extend(q.z));
        });
        sum
    }
}

/// The parts of an area by density, relative to that at the surface, from the surface inwards. `z` in mm.
// Orca: AdaptiveInfillField.cpp::make_adaptive_infill_shells
pub(crate) fn shells(field: &Field, area: &MultiPolygon, z: f64, growth: Growth) -> Vec<(f64, MultiPolygon)> {
    /// Between samples, in units.
    const CELL: f64 = 0.5 * UNITS_PER_MM;
    const SNAP: f64 = 0.05 * UNITS_PER_MM;
    let levels = Levels::new(growth, SHELL_RATIO);
    if levels.last == 0 {
        return vec![(1.0, area.clone())];
    }
    // The samples are at the same places for all areas, and there is a border of them outside.
    let bounds = area.bounds();
    let start = (bounds.min.as_f64() / CELL).floor() - 2.0;
    let size = ((bounds.max.as_f64() / CELL).ceil() + 2.0 - start).max(DVec2::ZERO);
    let (columns, rows) = (size.x as usize + 1, size.y as usize + 1);
    let samples: Vec<f32> = (0..columns * rows)
        .map(|i| {
            let (column, row) = (i % columns, i / columns);
            if column == 0 || row == 0 || column + 1 == columns || row + 1 == rows {
                return -1.0;
            }
            let p = (start + DVec2::new(column as f64, row as f64)) * CELL / UNITS_PER_MM;
            levels.at(field.depth(p.extend(z))) as f32
        })
        .collect();
    let mut out = Vec::new();
    let mut rest = area.clone();
    for level in 0..levels.last {
        if rest.is_empty() {
            break;
        }
        // Each level begins half way to it.
        let contours =
            iso_contours(columns, rows, level as f32 + 0.5, |column, row| samples[row * columns + column]);
        // On the grid of the reference, which rounds up. In narrow rings little things decide where lines are linked.
        let snap = |p: DVec2| Point::from_f64((p / SNAP).ceil() * SNAP);
        let to_polygon =
            |ring: &Vec<DVec2>| -> Polygon { ring.iter().map(|&p| snap((start + p) * CELL)).collect() };
        let deeper: Vec<Polygon> = contours.closed.iter().map(to_polygon).collect();
        let inner = deeper.merged().intersection(&rest);
        out.push((levels.scale(level), rest.difference(&inner)));
        rest = inner;
    }
    if !rest.is_empty() {
        out.push((growth.ratio, rest));
    }
    out
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rslicer_print::CancelToken;

    use super::*;

    /// Cells are 0.5 mm, so 10 mm can be told to about a twentieth.
    const TOLERANCE: f64 = 0.075;

    fn square(x: f64, y: f64, size: f64) -> Polygon {
        let corners = [(x, y), (x + size, y), (x + size, y + size), (x, y + size)];
        corners.into_iter().map(|(x, y)| Point::from_mm(DVec2::new(x, y))).collect()
    }

    /// Of slices 0.2 mm high.
    fn field(areas: &[MultiPolygon], mode: AdaptiveInfillMode) -> Option<Field> {
        let slabs: Vec<Slab> = areas
            .iter()
            .enumerate()
            .map(|(i, area)| Slab { bottom: 0.2 * i as f64, top: 0.2 * (i + 1) as f64, area })
            .collect();
        let bounds = areas.iter().map(MultiPolygon::bounds).reduce(|a, b| a.union(b)).unwrap();
        Field::new(&Job::new(CancelToken::default(), Arc::new(())), &slabs, bounds, mode).unwrap()
    }

    fn prism(outlines: &[Polygon], height: f64, mode: AdaptiveInfillMode) -> Field {
        field(&vec![outlines.merged(); (height / 0.2).round() as usize], mode).unwrap()
    }

    fn radials(field: &Field, p: [f64; 3]) -> Vec<Radial> {
        let mut out = Vec::new();
        field.radials(DVec3::from_array(p), &mut |r| out.push(r));
        out
    }

    #[track_caller]
    fn assert_near(a: f64, b: f64, tolerance: f64) {
        assert!((a - b).abs() <= tolerance, "{a} is not {b}");
    }

    #[test]
    fn distance_grows_evenly_from_the_center_of_a_cube() {
        let cube = prism(&[square(0.0, 0.0, 20.0)], 20.0, AdaptiveInfillMode::Lobes);
        let first = radials(&cube, [10.0; 3])[0];
        assert!(first.center.distance(DVec3::splat(10.0)) < 0.9, "{first:?}");
        for d in 0..=10 {
            let d = f64::from(d);
            assert_near(radials(&cube, [10.0 - d, 10.0, 10.0])[0].distance, d / 10.0, TOLERANCE);
            assert_near(radials(&cube, [10.0, 10.0, 10.0 + d])[0].distance, d / 10.0, TOLERANCE);
        }
        assert!(radials(&cube, [-5.0, 10.0, 10.0])[0].distance > 1.0);
        assert!(radials(&cube, [10.0, 10.0, 30.0])[0].distance > 1.0);
    }

    #[test]
    fn a_tall_box_has_its_center_half_way_up() {
        let tall = prism(&[square(0.0, 0.0, 20.0)], 60.0, AdaptiveInfillMode::Lobes);
        assert_near(radials(&tall, [10.0, 10.0, 45.0])[0].center.z, 30.0, 0.5);
        for p in [[10.0, 10.0, 15.0], [10.0, 10.0, 45.0], [15.0, 10.0, 30.0]] {
            assert_near(radials(&tall, p)[0].distance, 0.5, TOLERANCE);
        }
    }

    #[test]
    fn every_body_has_its_own_center() {
        let outlines = [square(0.0, 0.0, 20.0), square(30.0, 0.0, 20.0)];
        let two = prism(&outlines, 20.0, AdaptiveInfillMode::Lobes);
        assert_near(radials(&two, [5.0, 10.0, 10.0])[0].center.x, 10.0, 0.5);
        assert_near(radials(&two, [45.0, 10.0, 10.0])[0].center.x, 40.0, 0.5);
        assert_near(radials(&two, [30.0, 10.0, 10.0])[0].distance, 1.0, TOLERANCE);
    }

    /// Balls with a radius of 10 mm around centers 10 mm high.
    fn balls(centers: &[DVec2]) -> Field {
        let slice = |i: usize| {
            let z = 0.2 * i as f64 + 0.1;
            let radius = (100.0 - (z - 10.0).powi(2)).max(0.0).sqrt();
            let circle = |c: &DVec2| -> Polygon {
                let turns = (0..90).map(|k| f64::from(k) * TAU / 90.0);
                turns
                    .map(|a| *c + radius * DVec2::from_angle(a))
                    .map(|p| Point::from_mm(DVec2::new(p.x, p.y)))
                    .collect()
            };
            centers.iter().map(circle).collect::<Vec<_>>().merged()
        };
        field(&(0..100).map(slice).collect::<Vec<_>>(), AdaptiveInfillMode::Lobes).unwrap()
    }

    #[test]
    fn lobes_blend_half_way_between_them() {
        let two = balls(&[DVec2::new(10.0, 10.0), DVec2::new(26.0, 10.0)]);
        for x in [10.0, 26.0] {
            let radial = radials(&two, [x, 10.0, 10.0])[0];
            assert_near(radial.center.x, x, 0.5);
            assert_near(radial.distance, 0.0, TOLERANCE);
            assert_near(radials(&two, [x, 10.0, 19.5])[0].distance, 1.0, 2.0 * TOLERANCE);
        }
        let middle = radials(&two, [18.0, 10.0, 10.0]);
        assert_eq!(middle.len(), 2);
        for radial in middle {
            assert_near(radial.distance, 0.5, 2.0 * TOLERANCE);
            assert_near(radial.weight, 0.5, 0.05);
        }
    }

    #[test]
    fn weights_change_smoothly_where_three_lobes_meet() {
        let high = 8.0 * 3_f64.sqrt();
        let centers = [DVec2::new(10.0, 10.0), DVec2::new(26.0, 10.0), DVec2::new(18.0, 10.0 + high)];
        let three = balls(&centers);
        let middle = centers.iter().sum::<DVec2>() / 3.0;
        let mut most = 0;
        for row in 0..=20 {
            let mut previous = None;
            for step in 0..=200 {
                let p = middle + DVec2::new(0.01 * f64::from(step) - 1.0, 0.1 * f64::from(row) - 1.0);
                let found = radials(&three, [p.x, p.y, 10.0]);
                most = most.max(found.len());
                let weight = |c: &DVec2| -> f64 {
                    let own = found.iter().filter(|r| r.center.truncate().distance(*c) < 8.0);
                    own.map(|r| r.weight).sum()
                };
                let weights = [0, 1, 2].map(|i| weight(&centers[i]));
                assert_near(weights.iter().sum(), 1.0, 1e-9);
                if let Some(previous) = previous.replace(weights) {
                    weights.iter().zip(previous).for_each(|(a, b)| assert_near(*a, b, 0.05));
                }
            }
        }
        assert_eq!(most, 3);
    }

    #[test]
    fn what_is_thinner_than_a_cell_is_not_graded() {
        let bar =
            [[(0.1, 0.1), (0.4, 0.1), (0.4, 0.4), (0.1, 0.4)].map(|(x, y)| Point::from_mm(DVec2::new(x, y)))];
        let bar: Vec<Polygon> = bar.iter().map(|b| b.iter().copied().collect()).collect();
        let area = bar.merged();
        let slabs: Vec<Slab> = (0..1000)
            .map(|i| Slab { bottom: 0.2 * f64::from(i), top: 0.2 * f64::from(i + 1), area: &area })
            .collect();
        let bounds = Rect::from_points([Point::ZERO, Point::from_mm(DVec2::new(200.0, 200.0))]);
        let job = Job::new(CancelToken::default(), Arc::new(()));
        assert!(Field::new(&job, &slabs, bounds, AdaptiveInfillMode::Lobes).unwrap().is_none());
    }

    #[test]
    fn depth_is_relative_to_the_deepest_point() {
        let tall = prism(&[square(0.0, 0.0, 20.0)], 60.0, AdaptiveInfillMode::SmoothBlend);
        for (p, depth) in [
            ([10.0, 10.0, 15.0], 1.0),
            ([10.0, 10.0, 45.0], 1.0),
            ([5.0, 10.0, 30.0], 0.5),
            ([10.0, 10.0, 55.0], 0.5),
            ([0.0, 10.0, 30.0], 0.0),
        ] {
            assert_near(tall.depth(DVec3::from_array(p)), depth, TOLERANCE);
        }
    }

    #[test]
    fn distance_warp_follows_the_depth() {
        // Along each line from the center of a cube the depth falls evenly, as it does for lobes.
        let cube = prism(&[square(0.0, 0.0, 20.0)], 20.0, AdaptiveInfillMode::DistanceWarp);
        assert_near(radials(&cube, [10.0; 3])[0].distance, 0.0, TOLERANCE);
        assert_near(radials(&cube, [15.0, 10.0, 10.0])[0].distance, 0.5, TOLERANCE);
        assert_near(radials(&cube, [10.0, 10.0, 20.0])[0].distance, 1.0, TOLERANCE);
        // In a tall box it stays deep along the axis.
        let tall = prism(&[square(0.0, 0.0, 20.0)], 60.0, AdaptiveInfillMode::DistanceWarp);
        assert!(radials(&tall, [10.0, 10.0, 15.0])[0].distance < 0.25);
        assert_near(radials(&tall, [0.0, 10.0, 30.0])[0].distance, 1.0, TOLERANCE);
    }

    #[test]
    fn shells_split_an_area_by_depth() {
        let outline = square(0.0, 0.0, 40.0);
        let cube = prism(std::slice::from_ref(&outline), 40.0, AdaptiveInfillMode::SteppedShells);
        let area = [outline].merged();
        let growth = Growth { ratio: 0.25, gradient: AdaptiveInfillGradient::Linear };
        let shells = shells(&cube, &area, 20.0, growth);
        assert_eq!(shells.len(), 5);
        assert_near(shells[0].0, 1.0, 1e-9);
        assert_near(shells[4].0, 0.25, 1e-9);
        assert!(shells.is_sorted_by(|a, b| a.0 > b.0));
        let sum: f64 = shells.iter().map(|s| s.1.area()).sum();
        assert_near(sum / area.area(), 1.0, 0.01);
        assert!(shells[4].1.contains(Point::from_mm(DVec2::new(20.0, 20.0))));
    }

    #[test]
    fn sections_normal_to_an_axis_stand_alone() {
        let upright = prism(&[square(0.0, 0.0, 20.0)], 60.0, AdaptiveInfillMode::NormalZ);
        for z in [5.0, 30.0, 55.0] {
            assert_near(radials(&upright, [10.0, 10.0, z])[0].distance, 0.0, TOLERANCE);
            assert_near(radials(&upright, [15.0, 10.0, z])[0].distance, 0.5, TOLERANCE);
            assert_near(radials(&upright, [10.0, 0.0, z])[0].distance, 1.0, TOLERANCE);
        }
        let across = prism(&[square(0.0, 0.0, 20.0)], 60.0, AdaptiveInfillMode::NormalX);
        for x in [3.0, 10.0, 17.0] {
            assert_near(radials(&across, [x, 15.0, 30.0])[0].distance, 0.5, TOLERANCE);
            assert_near(radials(&across, [x, 10.0, 45.0])[0].distance, 0.5, TOLERANCE);
        }
    }
}
