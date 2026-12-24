//! Places that travel moves had better avoid, because lines there may have curled up.

use rayon::prelude::*;
use rslicer_geometry::{AreaOps, MITER, MultiPolygon, Point, Segment, SegmentTree, UNITS_PER_MM};
use rslicer_print::{
    FlowRole, Hazards, IslandLayer, Job, LayerId, Layered, ObjectContext, Role, SliceError, Toolpaths,
};

/// How far, in line widths, a layer may reach over the one below before that counts.
const MIN_OVERHANG: f64 = 0.3;

/// Lines are looked at in parts of at most this length in mm.
const MAX_LENGTH: f64 = 16.0;

/// Less curling than this in mm does not matter.
const MIN_CURL: f32 = 0.1;

/// Lengths in mm over which the turning of a line is measured.
const WINDOWS: [f64; 3] = [3.0, 9.0, 16.0];

pub fn hazards(
    job: &Job,
    object: &ObjectContext,
    islands: &Layered<IslandLayer>,
    walls: &Layered<Toolpaths>,
) -> Result<Layered<Hazards>, SliceError> {
    let layers = 0..object.plan.len();
    let id = |i| LayerId::from_index(i);
    let overhangs: Vec<MultiPolygon> =
        layers.into_par_iter().map(|i| overhangs(object, islands, id(i))).collect();
    job.check()?;
    let mut curled = curled(job, object, islands, walls)?;
    curled.resize_with(overhangs.len(), Vec::new);
    let layers = overhangs.into_iter().zip(curled);
    Ok(Layered::from(layers.map(|(overhangs, curled)| Hazards { overhangs, curled }).collect::<Vec<_>>()))
}

// Orca: PrintObject.cpp::PrintObject::detect_overhangs_for_lift
fn overhangs(object: &ObjectContext, islands: &Layered<IslandLayer>, layer: LayerId) -> MultiPolygon {
    let Some(below) = islands.below(layer) else { return MultiPolygon::new() };
    let nozzle = object.tools.nozzles().first().map_or(0.0, |nozzle| nozzle.diameter);
    let width = object.config.slicing.line_width.over(nozzle) * UNITS_PER_MM;
    let grown = below.areas().offset(MIN_OVERHANG * width);
    let mut out = islands[layer].areas().difference(&grown).offset_twice(-0.1 * width, 0.1 * width, MITER);
    out.shrink_to_fit();
    out
}

/// Part of an outer wall. Lengths are in mm.
struct Part {
    ends: [Point; 2],
    line_width: f32,
    /// Turning per mm, positive around convex corners.
    curvature: f32,
    /// To the nearest outer wall of the layer below, negative if that one reaches further out.
    distance: f32,
    /// The index of that wall's part.
    below: u32,
}

// Orca: PrintObject.cpp::PrintObject::estimate_curled_extrusions
fn curled(
    job: &Job,
    object: &ObjectContext,
    islands: &Layered<IslandLayer>,
    walls: &Layered<Toolpaths>,
) -> Result<Vec<Vec<([Point; 2], f32)>>, SliceError> {
    let speeds = || object.regions.iter().map(|region| &region.config.speed);
    let wanted = speeds().any(|speed| speed.enable_overhang_speed.iter().any(|&on| on))
        && speeds().any(|speed| speed.slowdown_for_curled_perimeters.iter().any(|&on| on));
    if !wanted {
        return Ok(Vec::new());
    }
    // Which parts there are depends on the layer below only by its outline, so layers can be split up independently.
    let lines: Vec<Vec<Outline>> = walls
        .as_slice()
        .par_iter()
        .enumerate()
        .map(|(i, w)| outlines(object, w, LayerId::from_index(i)))
        .collect();
    let trees: Vec<SegmentTree> = lines
        .par_iter()
        .map(|lines| SegmentTree::from_segments(lines.iter().flat_map(Outline::segments)))
        .collect();
    job.check()?;
    let mut parts: Vec<Vec<Part>> = (0..lines.len())
        .into_par_iter()
        .map(|i| {
            let below = i.checked_sub(1).map(|below| &trees[below]);
            lines[i].iter().flat_map(|line| line.parts(below)).collect()
        })
        .collect();
    job.check()?;
    let trees: Vec<SegmentTree> = parts
        .par_iter()
        .map(|parts| SegmentTree::from_segments(parts.iter().map(|p| Segment::new(p.ends[0], p.ends[1]))))
        .collect();
    parts.par_iter_mut().enumerate().skip(1).for_each(|(i, parts)| {
        let edges = SegmentTree::from(islands[LayerId::from_index(i - 1)].areas());
        for part in parts {
            let middle = part.ends[0].midpoint(part.ends[1]);
            let Some(near) = trees[i - 1].nearest(middle) else { continue };
            part.below = near.segment as u32;
            let inside =
                edges.signed_distance(middle) / UNITS_PER_MM + 0.5 * f64::from(part.line_width) < 0.0;
            let distance = middle.distance(near.point) / UNITS_PER_MM;
            part.distance = if inside { -distance } else { distance } as f32;
        }
    });
    job.check()?;

    let mut out = Vec::with_capacity(parts.len());
    let mut below: Vec<f32> = Vec::new();
    for (i, parts) in parts.iter().enumerate() {
        let height = object.plan[LayerId::from_index(i)].height as f32;
        let curl = |part: &Part| part.curl(height, below.get(part.below as usize).copied().unwrap_or(0.0));
        let heights: Vec<f32> = parts.iter().map(curl).collect();
        let worst = parts.iter().zip(&heights).filter(|&(_, &height)| height > MIN_CURL);
        out.push(worst.map(|(part, &height)| (part.ends, height)).collect());
        below = heights;
    }
    Ok(out)
}

impl Part {
    /// How far this line curls up, on top of one that curled up by `below`.
    // Orca: Support/SupportSpotsGenerator.cpp::estimate_curled_up_height
    fn curl(&self, height: f32, below: f32) -> f32 {
        let (distance, width) = (self.distance, self.line_width);
        let mut curl = if distance.abs() < 3.0 * width { (below - 0.75 * height).max(0.0) } else { 0.0 };
        if distance > 0.2 * width && distance < 1.1 * width {
            // The part in the air shrinks to a round shape, half of which stands out.
            curl += (((height + distance) / 2.0 - height) / 2.0).max(0.0);
            if self.curvature > 0.01 {
                // Around convex corners, tension pulls the free edge up.
                let held = (1.0 / self.curvature / 100.0).sqrt() * width;
                curl += (distance * distance - held * held).max(0.0).sqrt();
            }
            curl = curl.min(10.0 * height);
        }
        curl
    }
}

struct Outline {
    points: Vec<Point>,
    closed: bool,
    line_width: f64,
    /// 1 if the material is on the left, -1 if on the right.
    side: f64,
}

fn outlines(object: &ObjectContext, walls: &Toolpaths, layer: LayerId) -> Vec<Outline> {
    let mut out = Vec::new();
    for group in walls.groups() {
        let Ok(flow) = object.flow(group.info().region, FlowRole::OuterWall, layer) else { continue };
        for chain in group.chains().filter(|chain| chain.roles().contains(Role::OuterWall)) {
            let points = chain.points().to_vec();
            let closed = chain.is_closed();
            let is_ccw = rslicer_geometry::Ring::new(&points).is_ccw();
            let side = if closed && is_ccw == chain.info().hole { -1.0 } else { 1.0 };
            out.push(Outline { points, closed, line_width: flow.width(), side });
        }
    }
    out
}

impl Outline {
    fn segments(&self) -> impl Iterator<Item = Segment> + '_ {
        self.points.windows(2).map(|ends| Segment::new(ends[0], ends[1]))
    }

    /// Cuts the line where it crosses those of the layer below, and to a length for which one estimate is enough.
    // Orca: GCode/ExtrusionProcessor.hpp::estimate_points_properties
    fn parts(&self, below: Option<&SegmentTree>) -> Vec<Part> {
        let min_length = 0.25 * self.line_width * UNITS_PER_MM;
        let is_off = |p: Point| {
            below.and_then(|below| below.nearest(p)).is_none_or(|near| near.point.distance(p) > 10.0)
        };
        let mut points = vec![self.points[0]];
        let mut off = is_off(points[0]);
        let add = |points: &mut Vec<Point>, from: Point, p: Point, to: Point| {
            if from.distance(p) > min_length && p.distance(to) > min_length {
                points.push(p);
            }
        };
        for line in self.segments() {
            let was_off = std::mem::replace(&mut off, is_off(line.b));
            let mut stops = vec![line.a];
            if let Some(below) = below.filter(|_| off != was_off) {
                for crossing in below.crossings(line) {
                    add(&mut stops, line.a, crossing.point, line.b);
                }
            }
            stops.push(line.b);
            for ends in stops.windows(2) {
                let count = (ends[0].distance(ends[1]) / (MAX_LENGTH * UNITS_PER_MM)) as usize;
                let step =
                    (ends[1].as_f64() - ends[0].as_f64()).normalize_or_zero() * MAX_LENGTH * UNITS_PER_MM;
                for i in 1..=count {
                    add(&mut points, ends[0], Point::from_f64(ends[0].as_f64() + step * i as f64), ends[1]);
                }
                points.push(ends[1]);
            }
        }
        let curvatures = self.curvatures(&points);
        let part = |i: usize| Part {
            ends: [points[i], points[i + 1]],
            line_width: self.line_width as f32,
            curvature: ((curvatures[i] + curvatures[i + 1]) / 2.0) as f32,
            distance: f32::INFINITY,
            below: 0,
        };
        (0..points.len() - 1).map(part).collect()
    }

    /// The sharpest turning at each point, over any of the [`WINDOWS`].
    fn curvatures(&self, points: &[Point]) -> Vec<f64> {
        let mut along = vec![0.0; points.len()];
        for i in 1..points.len() {
            along[i] = along[i - 1] + points[i - 1].distance(points[i]) / UNITS_PER_MM;
        }
        let total = along[points.len() - 1];
        // The place at a length, given in ascending order.
        let place = |hint: &mut usize, mut length: f64| {
            if self.closed {
                length = length.rem_euclid(total);
            } else {
                length = length.clamp(0.0, total);
            }
            if along[*hint] > length {
                *hint = 0;
            }
            while *hint + 2 < points.len() && along[*hint + 1] < length {
                *hint += 1;
            }
            let (a, b) = (points[*hint].as_f64(), points[*hint + 1].as_f64());
            let t = (length - along[*hint]) / (along[*hint + 1] - along[*hint]).max(1e-9);
            a.lerp(b, t.clamp(0.0, 1.0))
        };
        let mut out = vec![0.0_f64; points.len()];
        if total <= 1e-4 || points.len() < 2 {
            return out;
        }
        for window in WINDOWS {
            let (mut back, mut front) = (0, 0);
            for (i, value) in out.iter_mut().enumerate() {
                let p = points[i].as_f64();
                let before = p - place(&mut back, along[i] - window / 2.0);
                let after = place(&mut front, along[i] + window / 2.0) - p;
                let curvature = self.side * before.angle_to(after) / window;
                if curvature.is_finite() && curvature.abs() > value.abs() {
                    *value = curvature;
                }
            }
        }
        out
    }
}
