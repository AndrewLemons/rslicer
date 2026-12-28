//! Fewer triangles for the same shape.

use std::borrow::Cow;

use rayon::prelude::*;
use rslicer_geometry::glam::{DVec3, Vec3};
use rustc_hash::FxHashMap;

use crate::random::Mt64;
use crate::topology::{NONE, Topology, VertexEdges};
use crate::{Mesh, MeshError, Monitor};

/// When [`simplify`] stops: at whichever limit comes first.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Simplify {
    pub triangles: usize,
    /// The sum of the squared distances, in mm², between a vertex and the planes of the original triangles it stands for.
    pub max_error: f32,
}

impl Default for Simplify {
    fn default() -> Self {
        Self { triangles: 0, max_error: f32::INFINITY }
    }
}

/// The squared distance to a set of planes, as a function of the point.
#[derive(Clone, Copy, Default)]
struct Quadric {
    xx: f64,
    xy: f64,
    xz: f64,
    yy: f64,
    yz: f64,
    zz: f64,
    linear: DVec3,
    constant: f64,
}

impl Quadric {
    fn plane(normal: DVec3, point: DVec3) -> Self {
        let d = -normal.dot(point);
        Self {
            xx: normal.x * normal.x,
            xy: normal.x * normal.y,
            xz: normal.x * normal.z,
            yy: normal.y * normal.y,
            yz: normal.y * normal.z,
            zz: normal.z * normal.z,
            linear: normal * d,
            constant: d * d,
        }
    }

    fn plus(self, o: Self) -> Self {
        Self {
            xx: self.xx + o.xx,
            xy: self.xy + o.xy,
            xz: self.xz + o.xz,
            yy: self.yy + o.yy,
            yz: self.yz + o.yz,
            zz: self.zz + o.zz,
            linear: self.linear + o.linear,
            constant: self.constant + o.constant,
        }
    }

    fn at(&self, p: DVec3) -> f64 {
        let row = DVec3::new(
            self.xx * p.x + self.xy * p.y + self.xz * p.z,
            self.xy * p.x + self.yy * p.y + self.yz * p.z,
            self.xz * p.x + self.yz * p.y + self.zz * p.z,
        );
        p.dot(row + 2.0 * self.linear) + self.constant
    }

    fn minimum(&self) -> Option<DVec3> {
        let [a, b, c] = [
            DVec3::new(self.xx, self.xy, self.xz),
            DVec3::new(self.xy, self.yy, self.yz),
            DVec3::new(self.xz, self.yz, self.zz),
        ];
        let det = a.dot(b.cross(c));
        // Symmetric, so rows and columns are the same.
        (det.abs() > f64::EPSILON).then(|| {
            let r = -self.linear;
            DVec3::new(r.dot(b.cross(c)), a.dot(r.cross(c)), a.dot(b.cross(r))) / det
        })
    }

    /// The best place for the vertex that an edge collapses to, and the error there.
    fn merged(&self, a: DVec3, b: DVec3) -> (DVec3, f64) {
        let middle = (a + b) * 0.5;
        // On nearly flat surfaces the minimum can be anywhere.
        let reach = 4.0 * a.distance_squared(b);
        let best = match self.minimum().filter(|p| p.distance_squared(middle) <= reach) {
            Some(p) => p,
            None => [middle, a, b]
                .into_iter()
                .min_by(|&p, &q| self.at(p).total_cmp(&self.at(q)))
                .unwrap_or(middle),
        };
        (best, self.at(best).max(0.0))
    }
}

/// A heap over the triangles, smallest key first, whose keys can change.
struct Queue {
    keys: Vec<f32>,
    heap: Vec<u32>,
    places: Vec<u32>,
}

impl Queue {
    /// Triangles with an infinite key stay out.
    fn new(keys: Vec<f32>) -> Self {
        let heap: Vec<u32> = (0..keys.len() as u32).filter(|&t| keys[t as usize] < f32::INFINITY).collect();
        let mut places = vec![NONE; keys.len()];
        for (place, &t) in heap.iter().enumerate() {
            places[t as usize] = place as u32;
        }
        let mut queue = Self { keys, heap, places };
        for place in (0..queue.heap.len() / 2).rev() {
            queue.sink(place);
        }
        queue
    }

    fn before(&self, a: u32, b: u32) -> bool {
        (self.keys[a as usize], a) < (self.keys[b as usize], b)
    }

    fn put(&mut self, place: usize, t: u32) {
        self.heap[place] = t;
        self.places[t as usize] = place as u32;
    }

    fn sink(&mut self, mut place: usize) {
        let t = self.heap[place];
        loop {
            let mut child = 2 * place + 1;
            if child >= self.heap.len() {
                break;
            }
            if child + 1 < self.heap.len() && self.before(self.heap[child + 1], self.heap[child]) {
                child += 1;
            }
            if !self.before(self.heap[child], t) {
                break;
            }
            self.put(place, self.heap[child]);
            place = child;
        }
        self.put(place, t);
    }

    fn rise(&mut self, mut place: usize) {
        let t = self.heap[place];
        while place > 0 && self.before(t, self.heap[(place - 1) / 2]) {
            self.put(place, self.heap[(place - 1) / 2]);
            place = (place - 1) / 2;
        }
        self.put(place, t);
    }

    fn first(&self) -> Option<(u32, f32)> {
        self.heap.first().map(|&t| (t, self.keys[t as usize]))
    }

    /// Changes a key. An infinite one takes the triangle out.
    fn set(&mut self, t: u32, key: f32) {
        self.keys[t as usize] = key;
        let place = self.places[t as usize];
        if key == f32::INFINITY {
            if place != NONE {
                self.places[t as usize] = NONE;
                let last = self.heap.pop().unwrap_or(t);
                if last != t {
                    self.put(place as usize, last);
                    self.rise(place as usize);
                    self.sink(self.places[last as usize] as usize);
                }
            }
        } else if place == NONE {
            self.heap.push(t);
            self.rise(self.heap.len() - 1);
        } else {
            self.rise(place as usize);
            self.sink(self.places[t as usize] as usize);
        }
    }
}

struct Collapse {
    /// Relative to the center of the mesh, for the sake of precision.
    vertices: Vec<Vec3>,
    triangles: Vec<[u32; 3]>,
    quadrics: Vec<Quadric>,
    /// Vertices at an open edge, which must not move.
    fixed: Vec<bool>,
    /// The triangles around each vertex: a range of `around`.
    spans: Vec<(u32, u32)>,
    around: Vec<u32>,
}

/// Collapses edges, those first that change the shape least.
///
/// Returns the new mesh and the largest error made. Open borders stay as they are, and no edge is collapsed where that
/// would turn a triangle over or pinch the surface.
// Orca: QuadricEdgeCollapse.cpp::its_quadric_edge_collapse
pub fn simplify(mesh: &Mesh, limits: Simplify, monitor: Monitor) -> Result<(Mesh, f32), MeshError> {
    monitor.report(0.0)?;
    let bounds = mesh.bounds();
    if mesh.is_empty() {
        return Ok((Mesh::default(), 0.0));
    }
    let center = (bounds.min + bounds.max) * 0.5;
    let mut state = Collapse::new(mesh, center);
    monitor.report(0.1)?;
    let keys = (0..state.triangles.len() as u32)
        .into_par_iter()
        .with_min_len(1024)
        .map(|t| state.next_edge(t, None).map_or(f32::INFINITY, |(_, error)| error))
        .collect();
    let mut queue = Queue::new(keys);
    // The edge of each triangle that its key is for.
    let mut candidates: Vec<u8> = (0..state.triangles.len() as u32)
        .into_par_iter()
        .with_min_len(1024)
        .map(|t| state.next_edge(t, None).map_or(0, |(edge, _)| edge))
        .collect();
    monitor.report(0.2)?;

    let start = state.triangles.len();
    let excess = start.saturating_sub(limits.triangles).max(1);
    let (mut count, mut last_error, mut steps) = (start, 0f32, 0usize);
    while count > limits.triangles
        && let Some((t, error)) = queue.first()
        && error <= limits.max_error
    {
        steps += 1;
        if steps.is_multiple_of(4096) {
            monitor.report(0.2 + 0.8 * (start - count) as f32 / excess as f32)?;
        }
        let edge = candidates[t as usize];
        match state.collapse(t, edge) {
            Some((removed, kept)) => {
                count -= 2;
                last_error = last_error.max(error);
                for t in removed {
                    queue.set(t, f32::INFINITY);
                }
                let (from, to) = state.spans[kept as usize];
                for i in from..to {
                    let t = state.around[i as usize];
                    let next = state.next_edge(t, None);
                    candidates[t as usize] = next.map_or(0, |n| n.0);
                    queue.set(t, next.map_or(f32::INFINITY, |n| n.1));
                }
            }
            None => {
                let next = state.next_edge(t, Some((edge, error)));
                candidates[t as usize] = next.map_or(0, |n| n.0);
                queue.set(t, next.map_or(f32::INFINITY, |n| n.1));
            }
        }
    }
    monitor.report(1.0)?;
    Ok((state.finish(center), last_error))
}

impl Collapse {
    fn new(mesh: &Mesh, center: Vec3) -> Self {
        let vertices: Vec<Vec3> = mesh.vertices().iter().map(|&v| v - center).collect();
        let triangles = mesh.triangles().to_vec();
        let edges = VertexEdges::new(vertices.len(), &triangles);
        let topology = Topology::with_edges(&edges, &triangles);
        let mut fixed = vec![false; vertices.len()];
        for (t, neighbors) in topology.neighbors().iter().enumerate() {
            for e in (0..3).filter(|&e| neighbors[e] == NONE) {
                fixed[triangles[t][e] as usize] = true;
                fixed[triangles[t][(e + 1) % 3] as usize] = true;
            }
        }
        drop(topology);
        let quadrics = (0..vertices.len() as u32)
            .into_par_iter()
            .with_min_len(1024)
            .map(|v| {
                edges.of(v).iter().fold(Quadric::default(), |sum, half| {
                    let [a, b, c] = triangles[*half as usize / 3].map(|v| vertices[v as usize].as_dvec3());
                    match (b - a).cross(c - a).try_normalize() {
                        Some(normal) => sum.plus(Quadric::plane(normal, a)),
                        None => sum,
                    }
                })
            })
            .collect();
        let (starts, mut around) = edges.into_parts();
        around.iter_mut().for_each(|half| *half /= 3);
        let spans = starts.windows(2).map(|w| (w[0], w[1])).collect();
        Self { vertices, triangles, quadrics, fixed, spans, around }
    }

    fn position(&self, v: u32) -> DVec3 {
        self.vertices[v as usize].as_dvec3()
    }

    fn triangles_at(&self, v: u32) -> &[u32] {
        let (from, to) = self.spans[v as usize];
        &self.around[from as usize..to as usize]
    }

    /// The edge of a triangle that is cheapest to collapse, among those after `after` in that order.
    fn next_edge(&self, t: u32, after: Option<(u8, f32)>) -> Option<(u8, f32)> {
        let corners = self.triangles[t as usize];
        (0..3u8)
            .filter_map(|e| {
                let (a, b) = (corners[e as usize], corners[(e as usize + 1) % 3]);
                if self.fixed[a as usize] || self.fixed[b as usize] {
                    return None;
                }
                let sum = self.quadrics[a as usize].plus(self.quadrics[b as usize]);
                Some((e, sum.merged(self.position(a), self.position(b)).1 as f32))
            })
            .filter(|&(e, error)| after.is_none_or(|(last, bound)| (error, e) > (bound, last)))
            .min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)))
    }

    /// Collapses an edge if that does no harm. Returns the two triangles that vanished and the vertex that remains.
    fn collapse(&mut self, t: u32, edge: u8) -> Option<([u32; 2], u32)> {
        let corners = self.triangles[t as usize];
        let (a, b) = (corners[edge as usize], corners[(edge as usize + 1) % 3]);
        let mut shared =
            self.triangles_at(a).iter().copied().filter(|&u| self.triangles[u as usize].contains(&b));
        let removed = [shared.next()?, shared.next()?];
        if shared.next().is_some() {
            return None;
        }
        // The ends may have no neighbors in common but the tips of the two triangles between them.
        let ring = |v: u32| {
            self.triangles_at(v).iter().flat_map(|&u| self.triangles[u as usize]).filter(move |&w| w != v)
        };
        let mut common: smallvec::SmallVec<[u32; 8]> = smallvec::SmallVec::new();
        let others: smallvec::SmallVec<[u32; 32]> = ring(b).filter(|&w| w != a).collect();
        for w in ring(a).filter(|w| others.contains(w)) {
            if !common.contains(&w) {
                common.push(w);
            }
        }
        // Two triangles that share all corners would remain of a tetrahedron.
        if common.len() != 2 || self.triangles_at(a).len() + self.triangles_at(b).len() <= 6 {
            return None;
        }
        let quadric = self.quadrics[a as usize].plus(self.quadrics[b as usize]);
        let point = quadric.merged(self.position(a), self.position(b)).0;
        if self.turns_over(a, removed, point) || self.turns_over(b, removed, point) {
            return None;
        }

        self.vertices[a as usize] = point.as_vec3();
        self.quadrics[a as usize] = quadric;
        for i in self.spans[b as usize].0..self.spans[b as usize].1 {
            let t = self.around[i as usize] as usize;
            for v in &mut self.triangles[t] {
                if *v == b {
                    *v = a;
                }
            }
        }
        for tip in common {
            let (from, to) = self.spans[tip as usize];
            let kept = self.pack(from, (from..to).map(|i| i as usize), removed);
            self.spans[tip as usize] = (from, kept);
        }
        // The joint list goes where there is room, or to the end.
        let (own, other) = (self.spans[a as usize], self.spans[b as usize]);
        let list: smallvec::SmallVec<[u32; 32]> = (own.0..own.1)
            .chain(other.0..other.1)
            .map(|i| self.around[i as usize])
            .filter(|t| !removed.contains(t))
            .collect();
        let start = [own, other].into_iter().find(|s| (s.1 - s.0) as usize >= list.len()).map(|s| s.0);
        let start = start.unwrap_or_else(|| {
            let end = self.around.len();
            self.around.resize(end + list.len(), 0);
            end as u32
        });
        self.around[start as usize..start as usize + list.len()].copy_from_slice(&list);
        self.spans[a as usize] = (start, start + list.len() as u32);
        self.spans[b as usize] = (0, 0);
        for t in removed {
            self.triangles[t as usize] = [NONE; 3];
        }
        Some((removed, a))
    }

    /// Moves the entries of `from` to `to` on, except for those in `without`. Returns the end.
    fn pack(&mut self, mut to: u32, from: impl Iterator<Item = usize>, without: [u32; 2]) -> u32 {
        for i in from {
            let t = self.around[i];
            if !without.contains(&t) {
                self.around[to as usize] = t;
                to += 1;
            }
        }
        to
    }

    /// Whether moving a vertex would turn a triangle by a lot or make it a needle.
    fn turns_over(&self, v: u32, without: [u32; 2], to: DVec3) -> bool {
        self.triangles_at(v).iter().filter(|t| !without.contains(t)).any(|&t| {
            let corners = self.triangles[t as usize];
            let k = corners.iter().position(|&c| c == v).unwrap_or(0);
            let [p, q] = [1, 2].map(|i| self.position(corners[(k + i) % 3]));
            let (d1, d2) = ((p - to).normalize_or_zero(), (q - to).normalize_or_zero());
            if d1.dot(d2).abs() > 1.0 - 1e-7 {
                return true;
            }
            let before = (p - self.position(v)).cross(q - self.position(v)).normalize_or_zero();
            d1.cross(d2).normalize_or_zero().dot(before) < 0.2
        })
    }

    fn finish(self, center: Vec3) -> Mesh {
        let mut target = vec![NONE; self.vertices.len()];
        let mut triangles: Vec<[u32; 3]> = self.triangles.into_iter().filter(|t| t[0] != NONE).collect();
        for &v in triangles.as_flattened() {
            target[v as usize] = 0;
        }
        let mut vertices = Vec::new();
        for (v, to) in target.iter_mut().enumerate().filter(|t| *t.1 != NONE) {
            *to = vertices.len() as u32;
            vertices.push(self.vertices[v] + center);
        }
        for v in triangles.as_flattened_mut() {
            *v = target[*v as usize];
        }
        Mesh::from_valid(vertices, triangles)
    }
}

/// Meshes with more triangles than this are made coarser before rough estimates.
const DENSE: usize = 4_000_000;
/// About as many cells of the grid for that are on the surface.
const CELLS: f64 = 500_000.0;

/// A stand-in for rough estimates such as visibility: a mesh of more than four million triangles with vertices joined that
/// are close together, others as they are. The outcome need not be closed.
///
/// Edges get about 1/700 as long as the side of a square with the area of the surface.
pub fn coarsened(mesh: &Mesh) -> Cow<'_, Mesh> {
    if mesh.triangles().len() <= DENSE { Cow::Borrowed(mesh) } else { Cow::Owned(join_close(mesh, CELLS)) }
}

fn join_close(mesh: &Mesh, cells: f64) -> Mesh {
    let area: f64 =
        (0..mesh.triangles().len()).into_par_iter().map(|t| mesh.area_vector(t).length() * 0.5).sum();
    let size = (area / cells).sqrt();
    if size <= 0.0 || !size.is_finite() {
        return mesh.clone();
    }
    let low = mesh.bounds().min.as_dvec3();
    let mut found = FxHashMap::default();
    let mut sums: Vec<(DVec3, f64)> = Vec::new();
    let joined: Vec<u32> = mesh
        .vertices()
        .iter()
        .map(|&v| {
            let from_low = v.as_dvec3() - low;
            let joined = *found.entry((from_low / size).as_i64vec3()).or_insert(sums.len() as u32);
            if joined as usize == sums.len() {
                sums.push((DVec3::ZERO, 0.0));
            }
            let sum = &mut sums[joined as usize];
            *sum = (sum.0 + from_low, sum.1 + 1.0);
            joined
        })
        .collect();
    drop(found);
    let vertices = sums.iter().map(|&(sum, count)| (low + sum / count).as_vec3()).collect();
    let triangles = mesh.triangles().iter().map(|t| t.map(|v| joined[v as usize]));
    let triangles = triangles.filter(|[a, b, c]| a != b && b != c && c != a).collect();
    Mesh::from_valid(vertices, triangles)
}

/// Collapses short edges in random order until no more than `target` triangles remain. Much faster than [`simplify`], but
/// only good enough for rough estimates such as visibility. The outcome need not be closed. Starts from the mesh that
/// [`coarsened`] gives.
///
/// # Errors
///
/// [`MeshError::Canceled`] if `monitor` asks for it.
// Orca: ShortEdgeCollapse.cpp::its_short_edge_collpase, followed to the letter, as seams depend on what remains.
pub fn collapse_short_edges(mesh: &Mesh, target: usize, monitor: Monitor<'_>) -> Result<Mesh, MeshError> {
    let mesh = &*coarsened(mesh);
    if mesh.triangles().len() <= target {
        return Ok(mesh.clone());
    }
    monitor.check()?;
    let (vertices, triangles) = (mesh.vertices(), mesh.triangles());
    let mut neighbors = Topology::new(mesh).into_neighbors();
    monitor.check()?;
    let flatness = flatness(vertices, triangles);
    let mut merged: Vec<u32> = (0..vertices.len() as u32).collect();
    let mut removed = vec![false; triangles.len()];
    let mut random = Mt64::new(27_644_437);
    let mut left: Vec<u32> = (0..triangles.len() as u32).collect();
    let (mut ratio, mut length) = (1f32, 0.2f32);
    while left.len() > target {
        // Grows faster when little could be collapsed.
        length = (length as f64 * (2.0 - ratio as f64)) as f32;
        random.shuffle(&mut left);
        let mut excess = left.len() as i64 - target as i64;
        for (i, &t) in left.iter().enumerate() {
            if i % 65_536 == 0 {
                monitor.check()?;
            }
            if removed[t as usize] {
                continue;
            }
            let corners = triangles[t as usize];
            for e in 0..3 {
                let mut keep = resolve(&mut merged, corners[e]);
                let mut lose = resolve(&mut merged, corners[(e + 1) % 3]);
                if vertices[keep as usize].distance_squared(vertices[lose as usize]) > length * length {
                    continue;
                }
                if flatness[lose as usize] < flatness[keep as usize] {
                    std::mem::swap(&mut keep, &mut lose);
                }
                merged[lose as usize] = keep;
                let other = neighbors[t as usize][e];
                for (t, other) in [(t, other), (other, t)] {
                    if t != NONE {
                        removed[t as usize] = true;
                        bypass(&mut neighbors, t, other);
                    }
                }
                excess -= 2;
                break;
            }
            if excess <= 0 {
                break;
            }
        }
        let before = left.len();
        left.retain(|&t| !removed[t as usize]);
        ratio = (before - left.len()) as f32 / before as f32;
    }

    let mut target = vec![NONE; vertices.len()];
    let (mut kept, mut out) = (Vec::new(), Vec::with_capacity(left.len()));
    for t in left {
        let [a, b, c] = triangles[t as usize].map(|v| resolve(&mut merged, v));
        if a != b && b != c && c != a {
            out.push([a, b, c].map(|v| {
                let to = &mut target[v as usize];
                if *to == NONE {
                    *to = kept.len() as u32;
                    kept.push(vertices[v as usize]);
                }
                *to
            }));
        }
    }
    Ok(Mesh::from_valid(kept, out))
}

/// The vertex that stands for this one by now.
fn resolve(merged: &mut [u32], v: u32) -> u32 {
    let mut end = v;
    while merged[end as usize] != end {
        end = merged[end as usize];
    }
    let mut at = v;
    while at != end {
        at = std::mem::replace(&mut merged[at as usize], end);
    }
    end
}

/// Makes the neighbors of a vanished triangle, except for `other`, neighbors of each other.
fn bypass(neighbors: &mut [[u32; 3]], t: u32, other: u32) {
    let [a, b, c] = neighbors[t as usize];
    let first = if a != other { a } else { b };
    let second = if c != other { c } else { b };
    for (at, to) in [(first, second), (second, first)] {
        // The reference mistakes triangle 0 for a missing one.
        if at != NONE
            && at != 0
            && let Some(n) = neighbors[at as usize].iter_mut().find(|n| **n == t)
        {
            *n = to;
        }
    }
}

/// For each vertex the smallest cosine between its normal and that of a triangle around it. Sharp corners shape the mesh
/// most.
// Orca: NormalUtils.cpp::create_normals_nelson_weighted
fn flatness(vertices: &[Vec3], triangles: &[[u32; 3]]) -> Vec<f32> {
    // Many corners of a model are equally sharp, so rounding decides between them. Hence Eigen's order of summation.
    let dot = |a: Vec3, b: Vec3| a.x * b.x + (a.y * b.y + a.z * b.z);
    let unit = |v: Vec3| if dot(v, v) > 0.0 { v / dot(v, v).sqrt() } else { v };
    let mut normals = vec![(Vec3::ZERO, 0f32); vertices.len()];
    for t in triangles {
        let [a, b, c] = t.map(|v| vertices[v as usize]);
        let normal = unit((b - a).cross(c - a));
        let [ab, bc, ca] = [a - b, b - c, c - a].map(|v| dot(v, v).sqrt());
        for (&v, weight) in t.iter().zip([ab * ca, ab * bc, bc * ca]) {
            let sum = &mut normals[v as usize];
            *sum = (sum.0 + normal * weight, sum.1 + weight);
        }
    }
    let mut flatness = vec![1f32; vertices.len()];
    for t in triangles {
        let [a, b, c] = t.map(|v| vertices[v as usize]);
        let normal = unit(unit((b - a).cross(c - b)));
        for &v in t {
            let (sum, weight) = normals[v as usize];
            flatness[v as usize] = flatness[v as usize].min(dot(normal, sum / weight));
        }
    }
    flatness
}

/// Points spread evenly over the surface of a mesh.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SurfaceSamples {
    pub positions: Vec<Vec3>,
    pub normals: Vec<Vec3>,
    pub triangles: Vec<u32>,
    pub total_area: f32,
}

/// Picks random points on the surface, the same ones each time.
// Orca: TriangleSetSampling.cpp::sample_its_uniform_parallel
pub fn sample_surface(mesh: &Mesh, count: usize) -> SurfaceSamples {
    let mut total = 0f32;
    let sums: Vec<f32> = (0..mesh.triangles().len())
        .map(|t| {
            let [a, b, c] = mesh.corners(t);
            total = (total as f64 + 0.5 * (b - a).cross(c - a).length() as f64) as f32;
            total
        })
        .collect();
    if total <= 0.0 {
        return SurfaceSamples::default();
    }
    let mut random = Mt64::new(27_644_437);
    let mut samples = SurfaceSamples { total_area: total, ..Default::default() };
    for _ in 0..count {
        let [pick, u, v] = [random.unit(), random.unit(), random.unit()];
        let first = sums.partition_point(|&sum| sum as f64 <= pick * total as f64).min(sums.len() - 1);
        // Of triangles too small to add to the sum, the last one counts.
        let t = first + sums[first + 1..].iter().take_while(|&&sum| sum == sums[first]).count();
        let [a, b, c] = mesh.corners(t);
        let u = u.sqrt();
        samples.positions.push(a * (1.0 - u) as f32 + b * (u * (1.0 - v)) as f32 + c * (v * u) as f32);
        samples.normals.push((b - a).cross(c - b).normalize_or_zero());
        samples.triangles.push(t as u32);
    }
    samples
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shapes;

    #[test]
    fn close_vertices_are_joined() {
        let ball = shapes::sphere(50.0, 600);
        assert!(matches!(coarsened(&ball), Cow::Borrowed(_)));
        let coarse = join_close(&ball, 20_000.0);
        let count = coarse.triangles().len();
        assert!((20_000..90_000).contains(&count), "{count} triangles");
        assert!(coarse.vertices().iter().all(|v| (v.length() - 50.0).abs() < 1e-2));
        assert!((coarse.volume() / ball.volume() - 1.0).abs() < 1e-3, "{}", coarse.volume());
        let outwards = |t: usize| coarse.normal(t).dot(coarse.corners(t)[0]) > 0.0;
        let inwards = (0..count).filter(|&t| !outwards(t)).count();
        assert!(inwards * 100 < count, "{inwards} of {count} triangles are turned over");
        // Without any area.
        let point = Mesh::new(vec![Vec3::ONE; 3], vec![[0, 1, 2]]).unwrap();
        assert_eq!(join_close(&point, 10.0), point);
    }
}
