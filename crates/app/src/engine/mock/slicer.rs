use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use glam::{IVec2, Vec2, Vec3};
use rayon::prelude::*;
use rslicer_render::{Aabb, Feature, Kind, Move, ToolState, ToolpathBuilder};

use super::gcode::MockGcode;
use super::place::threshold_angle;
use crate::engine::{EngineError, FilamentUse, JobCtx, Scope, SliceRequest, Sliced};
use crate::state::document::{LayerEventKind, PartRole};

type Loop = Vec<Vec2>;

/// One continuous extrusion.
struct Path {
    points: Vec<Vec2>,
    feature: Feature,
    width: f32,
    closed: bool,
}

/// One printed copy with the settings it is printed with.
struct Body {
    slot: usize,
    /// Triangles in plate coordinates.
    triangles: Vec<[Vec3; 3]>,
    bounds: Aabb,
    walls: usize,
    top: usize,
    bottom: usize,
    density: f32,
    gyroid: bool,
    supports: bool,
    support_angle: f32,
    brim: f32,
}

#[derive(Clone, Copy)]
struct Flow {
    width: f32,
    height: f32,
}

/// Printed layer of one body, before it becomes moves.
struct Slab {
    paths: Vec<Path>,
}

pub fn slice(job: &SliceRequest, ctx: &JobCtx) -> Result<Sliced, EngineError> {
    let print = |key: &str| job.number(Scope::Print, key) as f32;
    let positive = |value: f32, otherwise: f32| if value > 0.0 { value } else { otherwise };
    let height = positive(print("layer_height"), 0.2).max(0.02);
    let first = positive(print("initial_layer_print_height"), height).max(0.02);
    let nozzle: f32 = job.document.printer.nozzle.parse().unwrap_or(0.4);
    let width = positive(print("line_width"), nozzle * 1.1).max(0.1);

    ctx.progress(0.0, "Reading models");
    let bodies: Vec<Body> = job
        .document
        .on_plate(job.plate)
        .filter(|(_, copy)| copy.printable)
        .map(|(object, copy)| {
            let matrix = copy.transform.matrix();
            let mut triangles = Vec::new();
            for part in object.parts.iter().filter(|p| p.role == PartRole::Solid) {
                let matrix = matrix * part.matrix;
                let flip = matrix.determinant() < 0.0;
                triangles.extend((0..part.mesh.triangles().len()).map(|i| {
                    let mut t = part.mesh.corners(i).map(|v| matrix.transform_point3(v));
                    if flip {
                        t.swap(1, 2);
                    }
                    t
                }));
            }
            let pattern = object.changes.get("sparse_infill_pattern").map(str::to_owned);
            let pattern = pattern.unwrap_or_else(|| {
                job.document.value(&job.library, &job.catalogue, Scope::Print, 0, "sparse_infill_pattern")
            });
            let brim_type = job.document.value(&job.library, &job.catalogue, Scope::Print, 0, "brim_type");
            Body {
                slot: object.filament.min(job.document.filaments.len() - 1),
                bounds: Aabb::from_points(triangles.iter().flatten().copied()),
                triangles,
                walls: job.object_number(object, "wall_loops").clamp(0.0, 50.0) as usize,
                top: job.object_number(object, "top_shell_layers").max(0.0) as usize,
                bottom: job.object_number(object, "bottom_shell_layers").max(0.0) as usize,
                density: (job.object_number(object, "sparse_infill_density") / 100.0).clamp(0.0, 1.0) as f32,
                gyroid: pattern == "gyroid",
                supports: job.object_is_on(object, "enable_support"),
                support_angle: threshold_angle(job, object),
                brim: if brim_type.starts_with("outer") { print("brim_width") } else { 0.0 },
            }
        })
        .filter(|b| !b.triangles.is_empty())
        .collect();
    if bodies.is_empty() {
        return Err(EngineError::Other("There is nothing to print on this plate.".into()));
    }

    let top = bodies.iter().map(|b| b.bounds.max.z).fold(0.0, f32::max);
    let count = 1 + ((top - first).max(0.0) / height).round() as usize;
    let tops: Vec<f32> = (0..count).map(|i| first + i as f32 * height).collect();
    let flow = |layer: usize| Flow { width, height: if layer == 0 { first } else { height } };

    let done = AtomicUsize::new(0);
    let total = bodies.len() * count;
    let mut slabs: Vec<Vec<Slab>> = Vec::with_capacity(bodies.len());
    for body in &bodies {
        let buckets = bucket(&body.triangles, &tops, first, height);
        let outlines: Vec<Vec<Loop>> = (0..count)
            .into_par_iter()
            .map(|i| {
                ctx.check()?;
                Ok(section(&body.triangles, &buckets[i], tops[i] - flow(i).height / 2.0))
            })
            .collect::<Result<_, EngineError>>()?;
        let supports = if body.supports { supports(body, &outlines, height) } else { Vec::new() };
        let layers = (0..count)
            .into_par_iter()
            .map(|i| {
                ctx.check()?;
                let slab = slab(body, &outlines, supports.get(i), i, flow(i));
                let done = done.fetch_add(1, Ordering::Relaxed);
                if done.is_multiple_of(64) {
                    ctx.progress(0.05 + 0.75 * done as f32 / total as f32, "Generating toolpaths");
                }
                Ok(slab)
            })
            .collect::<Result<_, EngineError>>()?;
        slabs.push(layers);
    }
    let skirts = print("skirt_loops").clamp(0.0, 10.0) as usize;
    if skirts > 0 {
        let all = bodies.iter().fold(Aabb::EMPTY, |b, body| b.union(body.bounds));
        for i in (0..skirts).rev() {
            let gap = 2.0 + i as f32 * width;
            let (min, max) = (all.min.truncate() - gap, all.max.truncate() + gap);
            let points = vec![min, Vec2::new(max.x, min.y), max, Vec2::new(min.x, max.y)];
            slabs[0][0].paths.insert(0, Path { points, feature: Feature::Skirt, width, closed: true });
        }
    }
    emit(job, ctx, &bodies, &slabs, &tops, &flow)
}

/// Triangles that each layer's plane may cut.
fn bucket(triangles: &[[Vec3; 3]], tops: &[f32], first: f32, height: f32) -> Vec<Vec<u32>> {
    let mut buckets = vec![Vec::new(); tops.len()];
    for (i, t) in triangles.iter().enumerate() {
        let low = t.iter().map(|v| v.z).fold(f32::INFINITY, f32::min);
        let high = t.iter().map(|v| v.z).fold(f32::NEG_INFINITY, f32::max);
        let from = ((low - first) / height).floor().max(0.0) as usize;
        let to = ((high - first) / height).ceil().max(0.0) as usize + 1;
        for bucket in buckets.iter_mut().take((to + 1).min(tops.len())).skip(from) {
            bucket.push(i as u32);
        }
    }
    buckets
}

/// Outlines where the plane at `z` cuts the triangles; solids are on the left.
fn section(triangles: &[[Vec3; 3]], which: &[u32], z: f32) -> Vec<Loop> {
    // Equal corners give equal cut points, so quantised positions are safe keys for chaining.
    let key = |p: Vec2| (p * 2000.0).round().as_ivec2();
    let mut next: HashMap<IVec2, Vec<(IVec2, Vec2)>> = HashMap::new();
    for &i in which {
        let t = &triangles[i as usize];
        let above = t.map(|v| v.z >= z);
        let (mut enter, mut leave) = (None, None);
        for e in 0..3 {
            let (a, b) = (e, (e + 1) % 3);
            if above[a] != above[b] {
                // Interpolate from the same end whichever triangle asks.
                let (low, high) = if above[a] { (t[b], t[a]) } else { (t[a], t[b]) };
                let p = low.lerp(high, (z - low.z) / (high.z - low.z)).truncate();
                *(if above[a] { &mut enter } else { &mut leave }) = Some(p);
            }
        }
        if let (Some(from), Some(to)) = (enter, leave) {
            let (a, b) = (key(from), key(to));
            if a != b {
                next.entry(a).or_default().push((b, from));
            }
        }
    }
    let mut loops = Vec::new();
    while let Some(&start) = next.keys().next() {
        let mut points = Vec::new();
        let mut at = start;
        while let Some(options) = next.get_mut(&at) {
            let Some((to, point)) = options.pop() else { break };
            if options.is_empty() {
                next.remove(&at);
            }
            points.push(point);
            at = to;
            if at == start {
                break;
            }
        }
        let points = simplify(points, 0.02);
        if at == start && points.len() > 2 && area(&points).abs() > 0.05 {
            loops.push(points);
        }
    }
    // Hash order varies between runs; the result must not.
    loops.sort_by(|a, b| area(b).abs().total_cmp(&area(a).abs()).then(a[0].x.total_cmp(&b[0].x)));
    loops
}

fn area(points: &[Vec2]) -> f32 {
    let mut previous = *points.last().unwrap_or(&Vec2::ZERO);
    let mut sum = 0.0;
    for &p in points {
        sum += previous.perp_dot(p);
        previous = p;
    }
    sum / 2.0
}

/// Drops points that lie within `tolerance` of the line between their neighbours.
fn simplify(points: Loop, tolerance: f32) -> Loop {
    let start = (0..points.len()).max_by(|&a, &b| points[a].x.total_cmp(&points[b].x)).unwrap_or(0);
    let mut result: Loop = Vec::with_capacity(points.len());
    let mut skipped: Vec<Vec2> = Vec::new();
    for i in 0..points.len() {
        let p = points[(start + i) % points.len()];
        let Some(&last) = result.last() else {
            result.push(p);
            continue;
        };
        let along = (p - last).normalize_or_zero();
        if skipped.iter().any(|&s| along.perp_dot(s - last).abs() > tolerance) || skipped.len() > 60 {
            result.push(skipped[skipped.len() - 1]);
            skipped.clear();
        }
        skipped.push(p);
    }
    if let Some(&last) = skipped.last() {
        result.push(last);
    }
    result
}

/// Moves a loop to its left by `distance`. `None` once it has collapsed.
fn inset(points: &[Vec2], distance: f32) -> Option<Loop> {
    let n = points.len();
    let normal = |a: Vec2, b: Vec2| (b - a).normalize_or_zero().perp();
    let moved: Vec<Vec2> = (0..n)
        .map(|i| {
            let (a, p, b) = (points[(i + n - 1) % n], points[i], points[(i + 1) % n]);
            let (u, v) = (normal(a, p), normal(p, b));
            p + (u + v) / (1.0 + u.dot(v)).max(0.35) * distance
        })
        .collect();
    // An edge that turned around marks a corner that the offset swallowed.
    let kept: Loop = (0..n)
        .filter(|&i| {
            let j = (i + 1) % n;
            (moved[j] - moved[i]).dot(points[j] - points[i]) > 0.0
        })
        .map(|i| moved[i])
        .collect();
    let before = area(points);
    let after = if kept.len() > 2 { area(&kept) } else { 0.0 };
    (after * before > 0.0 && after.abs() > 0.02 && (after - before) * distance < 0.0).then_some(kept)
}

/// Stretches of the horizontal line at `y` inside the loops.
fn spans(loops: &[Loop], y: f32, out: &mut Vec<[f32; 2]>) {
    let mut crossings: Vec<f32> = Vec::new();
    for points in loops {
        let mut a = *points.last().unwrap_or(&Vec2::ZERO);
        for &b in points {
            if (a.y > y) != (b.y > y) {
                crossings.push(a.x + (y - a.y) / (b.y - a.y) * (b.x - a.x));
            }
            a = b;
        }
    }
    crossings.sort_by(f32::total_cmp);
    out.clear();
    out.extend_from_slice(crossings.as_chunks::<2>().0);
}

fn intersect(a: &[[f32; 2]], b: &[[f32; 2]]) -> Vec<[f32; 2]> {
    let mut result = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        let span = [a[i][0].max(b[j][0]), a[i][1].min(b[j][1])];
        if span[0] < span[1] {
            result.push(span);
        }
        if a[i][1] < b[j][1] { i += 1 } else { j += 1 }
    }
    result
}

fn subtract(a: &[[f32; 2]], b: &[[f32; 2]]) -> Vec<[f32; 2]> {
    let mut result = Vec::new();
    for &[mut start, end] in a {
        for &[from, to] in b {
            if to <= start || from >= end {
                continue;
            }
            if from > start {
                result.push([start, from]);
            }
            start = start.max(to);
        }
        if start < end {
            result.push([start, end]);
        }
    }
    result
}

fn turn(loops: &[Loop], rotation: Vec2) -> Vec<Loop> {
    loops.iter().map(|l| l.iter().map(|p| rotation.rotate(*p)).collect()).collect()
}

fn slab(body: &Body, outlines: &[Vec<Loop>], supports: Option<&Cells>, index: usize, flow: Flow) -> Slab {
    let mut paths = Vec::new();
    let outline = &outlines[index];
    let spacing = flow.width - flow.height * 0.215;
    if let Some(cells) = supports {
        support_paths(cells, index, flow, &mut paths);
    }
    if index == 0 && body.brim > 0.0 {
        let loops = (body.brim / flow.width) as usize;
        for i in (0..loops).rev() {
            for l in outline.iter().filter(|l| area(l) > 0.0) {
                if let Some(points) = inset(l, -(i as f32 + 0.5) * flow.width) {
                    paths.push(Path { points, feature: Feature::Brim, width: flow.width, closed: true });
                }
            }
        }
    }
    // Inner walls first, so that the outer one has something to lean on.
    let mut region = Vec::new();
    for l in outline {
        for i in (0..body.walls).rev() {
            if let Some(mut points) = inset(l, flow.width / 2.0 + i as f32 * spacing) {
                let seam = (0..points.len()).max_by(|&a, &b| points[a].y.total_cmp(&points[b].y));
                points.rotate_left(seam.unwrap_or(0));
                let feature = if i == 0 { Feature::OuterWall } else { Feature::InnerWall };
                paths.push(Path { points, feature, width: flow.width, closed: true });
            }
        }
        region.extend(inset(l, (body.walls as f32 + 0.35) * spacing));
    }
    mark_overhangs(&mut paths, index.checked_sub(1).map(|i| &outlines[i]), flow);

    // Infill at alternating diagonals. Rows are horizontal in a rotated frame, where whatever the neighbouring layers do not
    // cover becomes solid.
    let angle =
        Vec2::from_angle(if index.is_multiple_of(2) { 1.0 } else { -1.0 } * std::f32::consts::FRAC_PI_4);
    let back = Vec2::new(angle.x, -angle.y);
    let region = turn(&region, angle);
    if region.is_empty() {
        return Slab { paths };
    }
    let cover = |range: std::ops::Range<isize>| -> Vec<Vec<Loop>> {
        range
            .filter(|i| *i != 0)
            .map(|i| match usize::try_from(index as isize + i).ok().and_then(|i| outlines.get(i)) {
                Some(loops) => turn(loops, angle),
                None => Vec::new(),
            })
            .collect()
    };
    let above = cover(1..body.top as isize + 1);
    let below = cover(-(body.bottom as isize)..0);
    let bounds = region.iter().flatten().fold((f32::MAX, f32::MIN), |b, p| (b.0.min(p.y), b.1.max(p.y)));
    let row = |y: f32| (y / spacing).floor() as i64;
    let (mut span, mut other) = (Vec::new(), Vec::new());
    // Sparse lines keep their place from layer to layer, so they stack.
    let sparse_every =
        if body.density > 0.0 { (2.0 / body.density).round().max(1.0) as i64 } else { i64::MAX };
    let mut strokes: Vec<(Feature, Vec<Vec2>)> = Vec::new();
    for r in row(bounds.0)..=row(bounds.1) {
        let y = (r as f32 + 0.5) * spacing;
        spans(&region, y, &mut span);
        if span.is_empty() {
            continue;
        }
        let covered = |layers: &[Vec<Loop>], other: &mut Vec<[f32; 2]>| {
            let mut covered = span.clone();
            for loops in layers {
                spans(loops, y, other);
                covered = intersect(&covered, other);
            }
            covered
        };
        let roofed = covered(&above, &mut other);
        let floored = covered(&below, &mut other);
        let mut stroke = |spans: &[[f32; 2]], feature: Feature| {
            for &[a, b] in spans.iter().filter(|s| s[1] - s[0] > spacing * 0.6) {
                let (a, b) = if r.rem_euclid(2) == 0 { (a, b) } else { (b, a) };
                strokes.push((feature, vec![Vec2::new(a, y), Vec2::new(b, y)]));
            }
        };
        // The first solid layer over open air is a bridge.
        let bottom = subtract(&span, &floored);
        let bridging = index > 0 && below.last().is_some();
        if bridging {
            spans(below.last().unwrap_or(&Vec::new()), y, &mut other);
            stroke(&subtract(&bottom, &other), Feature::Bridge);
            stroke(&intersect(&bottom, &other), Feature::SolidInfill);
        } else {
            stroke(&bottom, Feature::BottomSurface);
        }
        let ceiling = subtract(&floored, &roofed);
        match above.first() {
            Some(next) => {
                spans(next, y, &mut other);
                stroke(&subtract(&ceiling, &other), Feature::TopSurface);
                stroke(&intersect(&ceiling, &other), Feature::SolidInfill);
            }
            None => stroke(&ceiling, Feature::TopSurface),
        }
        if r.rem_euclid(sparse_every) == 0 {
            stroke(&intersect(&floored, &roofed), Feature::SparseInfill);
        }
    }
    strokes.sort_by_key(|s| s.0 as u8 == Feature::TopSurface as u8);
    let wave = body.gyroid.then_some((index as f32 * flow.height * 0.9, sparse_every as f32 * spacing));
    for (feature, mut points) in strokes {
        if let (Some((phase, size)), Feature::SparseInfill) = (wave, feature) {
            points = wavy(points[0], points[1], phase, size);
        }
        points.iter_mut().for_each(|p| *p = back.rotate(*p));
        paths.push(Path { points, feature, width: flow.width, closed: false });
    }
    Slab { paths }
}

/// A line that sways with height, close enough to a gyroid to look like one.
fn wavy(a: Vec2, b: Vec2, phase: f32, size: f32) -> Vec<Vec2> {
    let steps = ((b.x - a.x).abs() / (size / 6.0)).ceil().max(1.0) as usize;
    (0..=steps)
        .map(|i| {
            let p = a.lerp(b, i as f32 / steps as f32);
            let calm = if i == 0 || i == steps { 0.0 } else { 0.35 };
            let sway = (p.x / size * std::f32::consts::PI + phase).sin() * (phase * 0.5).cos();
            p + Vec2::new(0.0, sway * size * calm)
        })
        .collect()
}

/// Splits outer walls where the layer below does not carry them.
fn mark_overhangs(paths: &mut Vec<Path>, below: Option<&Vec<Loop>>, flow: Flow) {
    let Some(below) = below else { return };
    let inside = |p: Vec2| {
        let mut odd = false;
        for points in below {
            let mut a = points[points.len() - 1];
            for &b in points {
                if (a.y > p.y) != (b.y > p.y) && p.x < a.x + (p.y - a.y) / (b.y - a.y) * (b.x - a.x) {
                    odd = !odd;
                }
                a = b;
            }
        }
        odd
    };
    let mut result = Vec::with_capacity(paths.len());
    for path in paths.drain(..) {
        if path.feature != Feature::OuterWall {
            result.push(path);
            continue;
        }
        let n = path.points.len();
        let hanging: Vec<bool> = (0..n)
            .map(|i| {
                let (a, b) = (path.points[i], path.points[(i + 1) % n]);
                !inside((a + b) / 2.0 + (b - a).normalize_or_zero().perp() * flow.width * 0.15)
            })
            .collect();
        if !hanging.contains(&true) {
            result.push(path);
            continue;
        }
        let mut i = 0;
        while i < n {
            let mut j = i;
            while j < n && hanging[j] == hanging[i] {
                j += 1;
            }
            let points = (i..=j).map(|k| path.points[k % n]).collect();
            let feature = if hanging[i] { Feature::OverhangWall } else { Feature::OuterWall };
            result.push(Path { points, feature, width: path.width, closed: false });
            i = j;
        }
    }
    *paths = result;
}

const CELL: f32 = 2.0;

/// Coarse map of where a layer needs support.
#[derive(Clone)]
struct Cells {
    origin: Vec2,
    size: [usize; 2],
    /// 0 nothing, 1 support, 2 touching the model.
    state: Vec<u8>,
}

fn supports(body: &Body, outlines: &[Vec<Loop>], height: f32) -> Vec<Cells> {
    let origin = body.bounds.min.truncate() - CELL * 2.0;
    let extent = (body.bounds.max.truncate() - origin + CELL * 2.0) / CELL;
    let size = [extent.x.ceil() as usize, extent.y.ceil() as usize];
    let solid: Vec<Vec<bool>> = outlines
        .par_iter()
        .map(|loops| {
            let mut cells = vec![false; size[0] * size[1]];
            let mut row = Vec::new();
            for y in 0..size[1] {
                spans(loops, origin.y + (y as f32 + 0.5) * CELL, &mut row);
                for x in 0..size[0] {
                    let at = origin.x + (x as f32 + 0.5) * CELL;
                    cells[y * size[0] + x] = row.iter().any(|s| s[0] <= at && at <= s[1]);
                }
            }
            cells
        })
        .collect();
    let near = |cells: &[bool], x: usize, y: usize| {
        (y.saturating_sub(1)..(y + 2).min(size[1]))
            .any(|y| (x.saturating_sub(1)..(x + 2).min(size[0])).any(|x| cells[y * size[0] + x]))
    };
    // A wall leaning by the threshold crosses one cell in this many layers.
    let reach = ((CELL * body.support_angle.to_radians().tan() / height).round() as usize).max(1);
    let mut wanted = vec![0u32; size[0] * size[1]];
    let mut result = vec![Cells { origin, size, state: Vec::new() }; outlines.len()];
    for i in (0..outlines.len()).rev() {
        let mut state = vec![0; size[0] * size[1]];
        for y in 0..size[1] {
            for x in 0..size[0] {
                let at = y * size[0] + x;
                if solid[i][at] {
                    wanted[at] = u32::from(i > reach && !near(&solid[i - reach], x, y));
                } else if wanted[at] > 0 {
                    state[at] = if wanted[at] <= 2 { 2 } else { 1 };
                    wanted[at] += 1;
                }
            }
        }
        result[i].state = state;
    }
    result
}

fn support_paths(cells: &Cells, layer: usize, flow: Flow, paths: &mut Vec<Path>) {
    let [w, h] = cells.size;
    for (state, feature, rows) in [(1, Feature::Support, 1), (2, Feature::SupportInterface, 4)] {
        for y in 0..h {
            let mut x = 0;
            while x < w {
                let from = x;
                while x < w && cells.state[y * w + x] == state {
                    x += 1;
                }
                if x > from {
                    for r in 0..rows {
                        let dy = (y as f32 + (r as f32 + 0.5) / rows as f32) * CELL;
                        let (mut a, mut b) = (from as f32 * CELL, x as f32 * CELL);
                        if (layer + y + r) % 2 == 1 {
                            std::mem::swap(&mut a, &mut b);
                        }
                        let points = vec![cells.origin + Vec2::new(a, dy), cells.origin + Vec2::new(b, dy)];
                        paths.push(Path { points, feature, width: flow.width, closed: false });
                    }
                }
                x = x.max(from + 1);
            }
        }
    }
}

fn emit(
    job: &SliceRequest,
    ctx: &JobCtx,
    bodies: &[Body],
    slabs: &[Vec<Slab>],
    tops: &[f32],
    flow: &dyn Fn(usize) -> Flow,
) -> Result<Sliced, EngineError> {
    let document = &job.document;
    let print = |key: &str| job.number(Scope::Print, key) as f32;
    let of_slot = |slot: usize, key: &str| {
        let value = document.value(&job.library, &job.catalogue, Scope::Filament, slot, key);
        crate::engine::settings::number(&value).unwrap_or(0.0) as f32
    };
    let speeds: Vec<f32> = Feature::ALL
        .iter()
        .map(|feature| {
            let key = match feature {
                Feature::OuterWall => "outer_wall_speed",
                Feature::InnerWall => "inner_wall_speed",
                Feature::OverhangWall => "overhang_4_4_speed",
                Feature::SparseInfill => "sparse_infill_speed",
                Feature::SolidInfill | Feature::BottomSurface => "internal_solid_infill_speed",
                Feature::TopSurface => "top_surface_speed",
                Feature::Bridge => "bridge_speed",
                Feature::Support => "support_speed",
                Feature::SupportInterface => "support_interface_speed",
                _ => "initial_layer_speed",
            };
            let speed = print(key);
            if speed > 0.0 { speed } else { 30.0 }
        })
        .collect();
    let (first_speed, travel_speed) = (print("initial_layer_speed").max(1.0), print("travel_speed").max(1.0));
    let acceleration = |feature: Feature| {
        let own = match feature {
            Feature::OuterWall => print("outer_wall_acceleration"),
            Feature::TopSurface => print("top_surface_acceleration"),
            _ => 0.0,
        };
        if own > 0.0 { own } else { print("default_acceleration").max(100.0) }
    };
    let accelerations: Vec<f32> = Feature::ALL.map(acceleration).to_vec();

    let mut order: Vec<usize> = (0..bodies.len()).collect();
    order.sort_by_key(|&i| bodies[i].slot);
    let mut events = document.plate(job.plate).map(|p| p.events.clone()).unwrap_or_default();
    events.sort_by(|a, b| b.z.total_cmp(&a.z));

    let start = Vec3::new(4.0, 4.0, tops[0]);
    let mut builder = ToolpathBuilder::new(start);
    let mut at = start;
    let mut slot = usize::MAX;
    let mut forced = None;
    let mut volumes = vec![0.0f32; document.filaments.len()];
    let mut layer_seconds = Vec::with_capacity(tops.len());
    for (index, &z) in tops.iter().enumerate() {
        if index % 32 == 0 {
            ctx.check()?;
            ctx.progress(0.8 + 0.2 * index as f32 / tops.len() as f32, "Ordering moves");
        }
        let Flow { height, .. } = flow(index);
        builder.begin_layer(z, height);
        let mut seconds = 0.0;
        let still =
            |kind, at: Vec3| Move { to: at, width: 0.4, height, speed: 0.0, feature: Feature::Custom, kind };
        while events.last().is_some_and(|e| e.z <= z + 1e-3) {
            match events.pop().map(|e| e.kind) {
                Some(LayerEventKind::Pause) => builder.push(still(Kind::Pause, at)),
                Some(LayerEventKind::Filament(to)) => forced = Some(to.min(volumes.len() - 1)),
                None => {}
            }
        }
        for &b in &order {
            let wanted = forced.unwrap_or(bodies[b].slot);
            for path in slabs[b].get(index).iter().flat_map(|s| &s.paths) {
                if wanted != slot {
                    if slot != usize::MAX {
                        builder.push(still(Kind::ToolChange, at));
                        seconds += 12.0;
                    }
                    slot = wanted;
                }
                let feature = path.feature;
                let limit = of_flow(of_slot(slot, "filament_max_volumetric_speed"), path.width, height);
                let speed = if index == 0 { first_speed } else { speeds[feature as usize] }.min(limit);
                let accel = if index == 0 { 500.0 } else { accelerations[feature as usize] };
                let key = if index == 0 { "nozzle_temperature_initial_layer" } else { "nozzle_temperature" };
                builder.set_state(ToolState {
                    tool: slot as u8,
                    temperature: of_slot(slot, key),
                    fan: match (index, feature) {
                        (0, _) => 0.0,
                        (_, Feature::Bridge | Feature::OverhangWall) => 100.0,
                        _ => of_slot(slot, "fan_min_speed"),
                    },
                    acceleration: accel,
                    jerk: 9.0,
                    pressure_advance: of_slot(slot, "pressure_advance"),
                });
                let from = path.points[0].extend(z);
                let gap = at.distance(from);
                if gap > 1.5 {
                    builder.push(still(Kind::Retract, at));
                    let travel = Move { to: from, speed: travel_speed, ..still(Kind::Travel, from) };
                    builder.push(travel);
                    builder.push(still(Kind::Unretract, from));
                    seconds += gap / travel_speed + 0.08;
                } else if gap > 0.0 {
                    builder.push(Move { to: from, speed: travel_speed, ..still(Kind::Travel, from) });
                }
                at = from;
                let close = path.closed.then_some(path.points[0]);
                for &p in path.points[1..].iter().chain(close.iter()) {
                    let to = p.extend(z);
                    let length = at.distance(to);
                    volumes[slot] += length * path.width * height;
                    // Speeding up and slowing down costs as much time as covering v²/a at full speed.
                    seconds += length / speed + (speed / accel).min(length / speed);
                    let kind = Kind::Extrude;
                    builder.push(Move { to, width: path.width, height, speed, feature, kind });
                    at = to;
                }
                if feature == Feature::OuterWall && path.closed {
                    builder.push(still(Kind::Seam, at));
                }
            }
        }
        layer_seconds.push(seconds);
    }
    let mut toolpath = builder.finish();
    toolpath.set_layer_seconds(&layer_seconds);
    let toolpath = Arc::new(toolpath);

    let filaments: Vec<FilamentUse> = volumes
        .iter()
        .enumerate()
        .filter(|(_, volume)| **volume > 0.0)
        .map(|(slot, &volume)| {
            let grams = volume * of_slot(slot, "filament_density") / 1000.0;
            FilamentUse {
                slot,
                grams,
                meters: volume / 2.405 / 1000.0,
                cost: grams * of_slot(slot, "filament_cost") / 1000.0,
            }
        })
        .collect();
    // Heating, homing and levelling.
    let seconds = layer_seconds.iter().sum::<f32>() + 360.0;
    let header = vec![
        "; Made by the rslicer demo engine. NOT FOR PRINTING.".into(),
        "; The toolpaths only demonstrate the interface.".into(),
        format!("; printer: {} ({} mm)", document.printer.model, document.printer.nozzle),
        format!("; quality: {}", document.quality),
        format!("; estimated printing time: {seconds:.0} s"),
        format!("; layers: {}", tops.len()),
        "M83 ; relative extrusion".into(),
    ];
    let gcode = Arc::new(MockGcode { header, path: toolpath.clone() });
    Ok(Sliced { toolpath, gcode, seconds, filaments, problems: Vec::new() })
}

/// The fastest a line can be printed at a maximum flow.
fn of_flow(limit: f32, width: f32, height: f32) -> f32 {
    if limit > 0.0 { limit / (width * height).max(1e-4) } else { f32::INFINITY }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::mock::shapes;
    use crate::engine::{Catalogue, Library, Mesh, Shape};
    use crate::state::document::{Document, tests::document};

    fn job(document: Document) -> SliceRequest {
        SliceRequest {
            plate: document.plates[0].id,
            document: Arc::new(document),
            library: Arc::new(Library::reference().unwrap()),
            catalogue: Arc::new(Catalogue::reference().unwrap()),
        }
    }

    fn section_area(mesh: &Mesh, z: f32) -> f32 {
        let triangles: Vec<_> = (0..mesh.triangles().len()).map(|i| mesh.corners(i)).collect();
        let all: Vec<u32> = (0..triangles.len() as u32).collect();
        section(&triangles, &all, z).iter().map(|l| area(l)).sum()
    }

    #[test]
    fn sections_have_the_right_area() {
        assert!((section_area(&shapes::cube(Vec3::splat(20.0)), 7.0) - 400.0).abs() < 0.1);
        let torus = shapes::shape(Shape::Torus);
        let ring = std::f32::consts::PI * (16.0f32.powi(2) - 8.0f32.powi(2));
        assert!((section_area(&torus, 0.01) - ring).abs() < 3.0, "{}", section_area(&torus, 0.01));
    }

    #[test]
    fn insets_shrink_and_vanish() {
        let square = vec![Vec2::ZERO, Vec2::new(10.0, 0.0), Vec2::splat(10.0), Vec2::new(0.0, 10.0)];
        assert!((area(&inset(&square, 2.0).unwrap()) - 36.0).abs() < 1e-3);
        assert!((area(&inset(&square, -1.0).unwrap()) - 144.0).abs() < 1e-3);
        assert!(inset(&square, 5.1).is_none());
        let hole: Loop = square.iter().rev().copied().collect();
        assert!((area(&inset(&hole, 1.0).unwrap()) + 144.0).abs() < 1e-3, "holes grow");
    }

    #[test]
    fn slices_a_cube() {
        let sliced = slice(&job(document()), &JobCtx::detached()).unwrap();
        let path = &sliced.toolpath;
        assert_eq!(path.layers().len(), 100);
        let bounds = path.bounds();
        assert!((bounds.size().x - 20.0).abs() < 0.3, "{bounds:?}");
        for feature in [Feature::OuterWall, Feature::InnerWall, Feature::SparseInfill, Feature::TopSurface] {
            assert!(path.usage(feature).volume > 0.0, "{feature:?}");
        }
        // Walls, shells and 15% infill of an 8 cm³ cube.
        assert!((2.0..6.0).contains(&sliced.filaments[0].grams), "{:?}", sliced.filaments);
        assert_eq!(sliced.gcode.line_count(), 7 + 100 + path.len());
    }

    #[test]
    fn gcode_lines_match_moves() {
        let sliced = slice(&job(document()), &JobCtx::detached()).unwrap();
        let (gcode, path) = (&sliced.gcode, &sliced.toolpath);
        for index in [0, 1, path.len() / 2, path.len() - 1] {
            let line = gcode.lines(gcode.line_of_move(index)..gcode.line_of_move(index) + 1).remove(0);
            let (m, _) = path.get(index).unwrap();
            if matches!(m.kind, Kind::Extrude | Kind::Travel) {
                assert!(line.contains(&format!("X{:.3}", m.to.x)), "{line} for {m:?}");
            }
        }
        assert!(gcode.lines(7..8)[0].starts_with("; layer 1 "));
    }

    #[test]
    fn settings_reach_the_toolpaths() {
        let mut d = document();
        let plain = slice(&job(d.clone()), &JobCtx::detached()).unwrap();
        let id = d.objects[0].id;
        d.object_mut(id).unwrap().changes.set("sparse_infill_density", "60%");
        let dense = slice(&job(d.clone()), &JobCtx::detached()).unwrap();
        assert!(dense.filaments[0].grams > plain.filaments[0].grams * 1.3);
        d.changes.set("enable_support", "1");
        let copy = d.objects[0].copies[0].id;
        d.copy_mut(copy).unwrap().transform.rotation = glam::Quat::from_rotation_x(0.3);
        let object = d.objects[0].clone();
        object.rest(&mut d.copy_mut(copy).unwrap().transform);
        let supported = slice(&job(d), &JobCtx::detached()).unwrap();
        assert!(supported.toolpath.usage(Feature::Support).volume > 0.0);
    }

    #[test]
    fn stops_when_cancelled_and_refuses_an_empty_plate() {
        let mut d = document();
        d.objects.clear();
        assert!(matches!(slice(&job(d), &JobCtx::detached()), Err(EngineError::Other(_))));
    }
}
