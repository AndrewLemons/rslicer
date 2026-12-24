//! Fills the outline of a face with triangles that follow its surface.
//!
//! The outline is triangulated in the parameters of the surface, scaled so that one unit is about as far as a triangle may
//! reach. Points are then added inside of the face where triangles are still too far from the surface, never on its edges.

use rslicer_geometry::glam::{DVec2, DVec3};
use rustc_hash::{FxHashMap, FxHashSet};
use spade::handles::{FixedVertexHandle, VertexHandle};
use spade::{
    CdtEdge, ConstrainedDelaunayTriangulation, HasPosition, Point2, PositionInTriangulation, Triangulation,
};

use crate::budget::Budget;
use crate::divide::Quality;
use crate::error::What;
use crate::layout::{CUT, Corner, Layout, OWN, Trouble};
use crate::limits;
use crate::surface::Surface;

pub struct Filled {
    /// Wound so that `du` × `dv` points at the viewer. Numbers from [`OWN`] on count `own`.
    pub triangles: Vec<[u32; 3]>,
    pub own: Vec<DVec3>,
    /// Why the triangles are not as they should be.
    pub rough: Option<What>,
    /// How far the edges are from the surface.
    pub off: f64,
}

#[derive(Clone, Copy)]
struct Vertex {
    at: Point2<f64>,
    point: u32,
    /// Place and normal of the surface there. Edges can be a little off the surface.
    on: DVec3,
    normal: DVec3,
}

impl HasPosition for Vertex {
    type Scalar = f64;

    fn position(&self) -> Point2<f64> {
        self.at
    }
}

type Net = ConstrainedDelaunayTriangulation<Vertex>;

/// How often points are added to a face.
const ROUNDS: usize = 16;

/// How far apart points inside of a face are, in units of the net.
const STEP: f64 = 0.7;

/// With `is_last`, outlines that cross themselves are filled all the same.
pub fn fill(
    surface: &Surface,
    layout: Layout,
    points: &[DVec3],
    mut quality: Quality,
    budget: &Budget,
    is_last: bool,
) -> Result<Filled, Trouble> {
    let Layout { mut rings, mut own } = layout;
    rings.retain(|ring| ring.len() > 1);
    let corners = || rings.iter().flatten();
    if corners().next().is_none() {
        return Ok(Filled { triangles: Vec::new(), own, rough: None, off: 0.0 });
    }
    if corners().count() > limits::FACE_POINTS {
        return Err(Trouble::Fail("its outline has too many points at this deflection"));
    }
    let low = corners().fold(DVec2::INFINITY, |low, c| low.min(c.uv));
    let high = corners().fold(DVec2::NEG_INFINITY, |high, c| high.max(c.uv));
    let is_flat = surface.is_plane();
    let mut scale = if is_flat {
        DVec2::splat(1.0 / (high - low).max_element().max(1e-12))
    } else {
        scale(surface, low, high, quality)
    };
    // Before any work is done, whether that many triangles would be too many.
    let areas = rings.iter().map(|ring| {
        let sides = (0..ring.len()).map(|i| (ring[i].uv - low, ring[(i + 1) % ring.len()].uv - low));
        (sides.map(|(a, b)| a.perp_dot(b)).sum::<f64>() / 2.0).abs()
    });
    let (largest, all) = areas.fold((0f64, 0.0), |(largest, all), area| (largest.max(area), all + area));
    let least = |scale: DVec2| (2.0 * largest - all) * scale.x * scale.y / (STEP * STEP);
    let mut rough = None;
    while !is_flat && (high - low).min_element() > 0.0 && least(scale) > 0.7 * limits::FACE_POINTS as f64 {
        if quality.deflection > 100.0 {
            return Err(Trouble::Fail("it needs too many points at this deflection"));
        }
        // A quarter of the triangles.
        quality.deflection *= 4.0;
        quality.angle = (2.0 * quality.angle).min(1.5);
        scale = self::scale(surface, low, high, quality);
        rough = Some(What::Coarse);
    }
    let inner = if is_flat { 0.0 } else { least(scale).max(0.0) };
    let _room = budget.room(corners().count() + inner as usize);
    budget.work(16 * corners().count() * surface.shape.cost()).map_err(Trouble::Stop)?;
    let on_edges = corners().filter(|c| c.point < OWN);
    let off = on_edges.map(|c| (surface.eval(c.uv.x, c.uv.y).0 - points[c.point as usize]).length());
    let off = off.filter(|off| off.is_finite()).fold(0.0, f64::max);
    let to_net = |uv: DVec2| {
        let q = (uv - low) * scale;
        // Numbers next to zero are refused.
        let clean = |x: f64| if x.abs() < 1e-30 { 0.0 } else { x };
        Point2::new(clean(q.x), clean(q.y))
    };
    let vertex = |uv: DVec2, point: u32| Vertex {
        at: to_net(uv),
        point,
        on: if is_flat { DVec3::ZERO } else { surface.eval(uv.x, uv.y).0 },
        normal: if is_flat { DVec3::ZERO } else { surface.normal(uv.x, uv.y) },
    };

    let mut vertices: Vec<Vertex> = Vec::new();
    let mut by_place: FxHashMap<[u64; 2], u32> = FxHashMap::default();
    let mut by_point: FxHashMap<u32, Vec<u32>> = FxHashMap::default();
    // Sides that are there twice are cuts, which nothing ends at.
    let mut sides: FxHashMap<[u32; 2], u32> = FxHashMap::default();
    let mut tangled: FxHashSet<u32> = FxHashSet::default();
    let mut is_tangled = false;
    for ring in &rings {
        let mut around = Vec::with_capacity(ring.len());
        for (i, corner) in ring.iter().enumerate() {
            let new = vertex(corner.uv, corner.point);
            // The same point again in the same place, but for rounding.
            let same = by_point.entry(corner.point).or_default();
            let found = same.iter().copied().find(|v| {
                let at = vertices[*v as usize].at;
                (at.x - new.at.x).abs() + (at.y - new.at.y).abs() < 1e-7
            });
            let index = found.unwrap_or_else(|| {
                let index = vertices.len() as u32;
                let key = [(new.at.x + 0.0).to_bits(), (new.at.y + 0.0).to_bits()];
                if let Some(other) = by_place.insert(key, index) {
                    // Another point is exactly here.
                    is_tangled = true;
                    let before = ring[(i + ring.len() - 1) % ring.len()].edge;
                    tangled.extend([corner.edge, before].into_iter().filter(|e| *e != CUT));
                    return other;
                }
                same.push(index);
                vertices.push(new);
                index
            });
            around.push(index);
        }
        for i in 0..around.len() {
            let (a, b) = (around[i], around[(i + 1) % around.len()]);
            if a != b {
                let key = [a.min(b), a.max(b)];
                if sides.remove(&key).is_none() {
                    sides.insert(key, ring[i].edge);
                }
            }
        }
    }
    if sides.is_empty() && !is_tangled {
        return Ok(Filled { triangles: Vec::new(), own, rough: None, off: 0.0 });
    }

    let mut order: Vec<[u32; 2]> = sides.keys().copied().collect();
    order.sort_unstable();
    let mut net = None;
    if !is_tangled {
        let edges = order.iter().map(|side| side.map(|v| v as usize)).collect();
        let loaded = Net::try_bulk_load_cdt(vertices, edges, |_| {});
        let loaded = loaded.map_err(|_| Trouble::Fail("its outline is not a number"))?;
        for side in &order {
            let [a, b] = side.map(|v| FixedVertexHandle::from_index(v as usize));
            let there = loaded.get_edge_from_neighbors(a, b).is_some_and(|e| e.is_constraint_edge());
            if !there {
                is_tangled = true;
                let crossed = loaded.get_conflicting_edges_between_vertices(a, b).filter_map(|e| {
                    let [a, b] = e.vertices().map(|v| v.index() as u32);
                    sides.get(&[a.min(b), a.max(b)]).copied()
                });
                tangled.extend(crossed.chain([sides[side]]).filter(|e| *e != CUT));
            }
        }
        net = Some(loaded);
    }
    let Some(mut net) = net.filter(|_| !is_tangled) else {
        if !is_last && !tangled.is_empty() {
            let mut edges: Vec<u32> = tangled.into_iter().collect();
            edges.sort_unstable();
            return Err(Trouble::Edges(edges));
        }
        budget.work(rings.iter().map(Vec::len).sum::<usize>().min(4000).pow(2) / 4).map_err(Trouble::Stop)?;
        let triangles = close(&rings, scale).ok_or(Trouble::Fail("its outline crosses itself"))?;
        budget.triangles(triangles.len()).map_err(Trouble::Stop)?;
        return Ok(Filled { triangles, own, rough: Some(What::Crossed), off });
    };

    let mut charged = 0;
    let mut is_inside = inside(&net);
    if !is_flat {
        let from_net = |p: Point2<f64>| DVec2::new(p.x, p.y) / scale + low;
        // Each point makes two more triangles. Finding out where they are needed is most of the work.
        let mut charge = |own: &[DVec3], count: usize, work: usize| {
            if own.len() + count > limits::FACE_POINTS {
                return Err(Trouble::Fail("it needs too many points at this deflection"));
            }
            charged += 2 * count;
            budget.triangles(2 * count).map_err(Trouble::Stop)?;
            budget.work(work * count * surface.shape.cost()).map_err(Trouble::Stop)
        };
        let places = seeds(&net, (high - low) * scale);
        if !places.is_empty() {
            charge(&own, places.len(), 8)?;
            // All at once, which is much faster than one by one for as many as these.
            let mut vertices: Vec<Vertex> = net.vertices().map(|v| *v.data()).collect();
            for at in places {
                let new = Vertex { at, ..vertex(from_net(at), OWN + own.len() as u32) };
                if new.on.is_finite() {
                    own.push(new.on);
                    vertices.push(new);
                }
            }
            let edges = order.iter().map(|side| side.map(|v| v as usize)).collect();
            let loaded = Net::try_bulk_load_cdt(vertices, edges, |_| {});
            if let Some(loaded) = loaded.ok().filter(|loaded| loaded.num_constraints() == order.len()) {
                net = loaded;
                is_inside = inside(&net);
            }
        }
        for _ in 0..ROUNDS {
            let places = too_far(&net, &is_inside, surface, quality, &from_net);
            if places.is_empty() {
                break;
            }
            if own.len() + places.len() > limits::FACE_POINTS {
                rough = Some(What::Coarse);
                break;
            }
            charge(&own, places.len(), 24)?;
            for (at, hint) in places {
                // Splitting an edge would open a gap to the next face.
                let hint = match net.locate_with_hint(at, hint) {
                    PositionInTriangulation::OnFace(face) => closest(net.face(face).vertices(), at),
                    PositionInTriangulation::OnEdge(edge)
                        if !net.directed_edge(edge).is_constraint_edge() =>
                    {
                        net.directed_edge(edge).from().fix()
                    }
                    _ => continue,
                };
                let new = Vertex { at, ..vertex(from_net(at), OWN + own.len() as u32) };
                if new.on.is_finite() && net.insert_with_hint(new, hint).is_ok() {
                    own.push(new.on);
                }
            }
            is_inside = inside(&net);
        }
    }
    let triangles: Vec<[u32; 3]> = net
        .inner_faces()
        .filter(|face| is_inside[face.index()])
        .map(|face| face.vertices().map(|v| v.data().point))
        .filter(|[a, b, c]| a != b && b != c && c != a)
        .collect();
    budget.triangles(triangles.len().saturating_sub(charged)).map_err(Trouble::Stop)?;
    Ok(Filled { triangles, own, rough, off })
}

/// Whether each face is inside of an odd number of outlines.
fn inside(net: &Net) -> Vec<bool> {
    let mut is_inside = vec![false; net.num_all_faces()];
    let mut seen = vec![false; net.num_all_faces()];
    let outer = net.outer_face();
    seen[outer.index()] = true;
    let mut open: Vec<_> = net.convex_hull().map(|edge| (edge.fix(), false)).collect();
    // Edges of the hull have the outer face on their left.
    while let Some((edge, was_inside)) = open.pop() {
        let edge = net.directed_edge(edge);
        let next = edge.rev();
        let face = next.face();
        if seen[face.index()] {
            continue;
        }
        let now = was_inside != edge.is_constraint_edge();
        seen[face.index()] = true;
        is_inside[face.index()] = now;
        open.extend([next.next().fix(), next.prev().fix()].map(|edge| (edge, now)));
    }
    is_inside
}

/// How much one unit is along `u` and `v`, so that a triangle can be about as large as that.
fn scale(surface: &Surface, low: DVec2, high: DVec2, quality: Quality) -> DVec2 {
    let size = (high - low).max(DVec2::splat(1e-12));
    let mut steps = [Vec::new(), Vec::new()];
    for i in 0..5 {
        for j in 0..5 {
            let at = low + size * DVec2::new(f64::from(i) + 0.5, f64::from(j) + 0.5) / 5.0;
            for (axis, steps) in steps.iter_mut().enumerate() {
                let mut step = size[axis];
                for _ in 0..24 {
                    let mut half = DVec2::ZERO;
                    half[axis] = step / 2.0;
                    let (a, b) = ((at - half).max(low), (at + half).min(high));
                    let (p, q) = (surface.eval(a.x, a.y).0, surface.eval(b.x, b.y).0);
                    let off = [0.3, 0.5, 0.7].map(|t| {
                        let m = a.lerp(b, t);
                        let normal = surface.normal(m.x, m.y);
                        (surface.eval(m.x, m.y).0 - p.lerp(q, t)).dot(normal).abs()
                    });
                    let off = off.into_iter().fold(0.0, f64::max);
                    let angle = surface.normal(a.x, a.y).angle_between(surface.normal(b.x, b.y));
                    let is_short = (p - q).length() < quality.deflection;
                    // How much of the step is good, if it was a circle.
                    let good = (quality.deflection / off).sqrt();
                    let good = if angle > 0.0 && !is_short { good.min(quality.angle / angle) } else { good };
                    if good.is_nan() || good >= 0.99 {
                        break;
                    }
                    step *= good.clamp(0.1, 0.95);
                }
                steps.push(step);
            }
        }
    }
    let [u, v] = steps.map(|mut steps| {
        steps.sort_by(f64::total_cmp);
        steps[steps.len() / 4].max(1e-12)
    });
    DVec2::new(1.0 / u, 1.0 / v)
}

type Place = (Point2<f64>, FixedVertexHandle);

/// The search for a place goes from corner to corner, so it matters to start at one that is near.
fn closest(
    vertices: [VertexHandle<'_, Vertex, (), CdtEdge<()>, ()>; 3],
    at: Point2<f64>,
) -> FixedVertexHandle {
    let distance = |v: &VertexHandle<'_, Vertex, (), CdtEdge<()>, ()>| v.position().distance_2(at);
    let [a, b, c] = vertices;
    let nearer = if distance(&b) < distance(&a) { b } else { a };
    if distance(&c) < distance(&nearer) { c.fix() } else { nearer.fix() }
}

/// A regular pattern of points for faces that bend in both directions. `size` is that of the net.
fn seeds(net: &Net, size: DVec2) -> Vec<Point2<f64>> {
    let mut places = Vec::new();
    let (nx, ny) = ((size.x / STEP).ceil(), (size.y / STEP).ceil());
    // Most of a huge net is outside, or it would have been refused. Points are added where they are needed all the same.
    if size.min_element() < 1.2 || nx * ny > 4.0 * limits::FACE_POINTS as f64 {
        return places;
    }
    let (count, height) = (ny as usize, size.y / ny);
    // Where each row crosses the outline. In between it is inside and outside in turn.
    let mut crossings: Vec<Vec<f64>> = vec![Vec::new(); count + 1];
    let mut left = 4 * limits::FACE_POINTS;
    let cell = |p: Point2<f64>| [(p.x / (0.4 * STEP)).floor() as i32, (p.y / (0.4 * STEP)).floor() as i32];
    let mut taken: FxHashSet<[i32; 2]> = FxHashSet::default();
    for edge in net.undirected_edges().filter(|edge| edge.is_constraint_edge()) {
        let [a, b] = edge.positions();
        taken.extend([cell(a), cell(b)]);
        let (a, b) = if a.y < b.y { (a, b) } else { (b, a) };
        // A row at the height of a corner crosses only what goes up from there.
        let rows = (a.y / height).ceil() as usize..((b.y / height).ceil() as usize).min(count + 1);
        for row in rows {
            let Some(rest) = left.checked_sub(1) else { return places };
            left = rest;
            crossings[row].push(a.x + (b.x - a.x) * (row as f64 * height - a.y) / (b.y - a.y));
        }
    }
    let width = size.x / nx;
    for (row, crossings) in crossings.iter_mut().enumerate().skip(1) {
        crossings.sort_by(f64::total_cmp);
        let shift = if row % 2 == 0 { 0.25 } else { 0.75 };
        for [from, to] in crossings.as_chunks::<2>().0 {
            let first = ((from / width - shift).floor() + 1.0).max(0.0) as usize;
            let points =
                (first..nx as usize).map(|i| Point2::new((i as f64 + shift) * width, row as f64 * height));
            // Not next to the points of the outline.
            places.extend(points.take_while(|p| p.x < *to).filter(|p| {
                let [x, y] = cell(*p);
                !(0..9).any(|k| taken.contains(&[x + k % 3 - 1, y + k / 3 - 1]))
            }));
        }
    }
    places
}

/// Where triangles are too far from the surface.
fn too_far(
    net: &Net,
    is_inside: &[bool],
    surface: &Surface,
    quality: Quality,
    from_net: &impl Fn(Point2<f64>) -> DVec2,
) -> Vec<Place> {
    let is_bad = |a: &Vertex, b: &Vertex| {
        let length = (a.on - b.on).length();
        if length < 2.0 * quality.deflection {
            return false;
        }
        let angle = a.normal.angle_between(b.normal);
        if angle > 1.1 * quality.angle {
            return true;
        }
        let middle = from_net(Point2::new((a.at.x + b.at.x) / 2.0, (a.at.y + b.at.y) / 2.0));
        let off = surface.eval(middle.x, middle.y).0 - (a.on + b.on) / 2.0;
        off.dot(surface.normal(middle.x, middle.y)).abs() > quality.deflection
    };
    let mut places = Vec::new();
    let mut is_split = vec![false; net.num_undirected_edges()];
    for edge in net.undirected_edges() {
        if edge.is_constraint_edge() || !is_inside[edge.as_directed().face().index()] {
            continue;
        }
        let [a, b] = edge.vertices();
        if is_bad(a.data(), b.data()) {
            is_split[edge.index()] = true;
            let (p, q) = (a.position(), b.position());
            places.push((Point2::new((p.x + q.x) / 2.0, (p.y + q.y) / 2.0), a.fix()));
        }
    }
    for face in net.inner_faces() {
        let sides = face.adjacent_edges();
        if !is_inside[face.index()] || sides.iter().any(|e| is_split[e.as_undirected().index()]) {
            continue;
        }
        let [a, b, c] = face.vertices().map(|v| *v.data());
        let normal = (b.on - a.on).cross(c.on - a.on);
        let longest = [a.on - b.on, b.on - c.on, c.on - a.on].iter().map(|s| s.length()).fold(0.0, f64::max);
        if normal.length() < 2.0 * quality.deflection * longest {
            continue;
        }
        let center = face.center();
        let uv = from_net(center);
        let up = surface.normal(uv.x, uv.y);
        let off = surface.eval(uv.x, uv.y).0 - (a.on + b.on + c.on) / 3.0;
        if off.dot(up).abs() > quality.deflection || normal.dot(up) < 0.5 * normal.length() {
            places.push((center, face.vertices()[0].fix()));
        }
    }
    places
}

/// Fills outlines that cross themselves with triangles that use each side once, wherever these end up.
fn close(rings: &[Vec<Corner>], scale: DVec2) -> Option<Vec<[u32; 3]>> {
    const MOST: usize = 4000;
    let mut rings: Vec<&Vec<Corner>> = rings.iter().collect();
    let place = |c: &Corner| c.uv * scale;
    if rings.iter().map(|ring| ring.len() + 2).sum::<usize>() > MOST {
        return None;
    }
    let area = |ring: &[Corner]| -> f64 {
        (0..ring.len()).map(|i| place(&ring[i]).perp_dot(place(&ring[(i + 1) % ring.len()]))).sum()
    };
    rings.sort_by(|a, b| area(b).abs().total_cmp(&area(a).abs()));
    let is_reversed = area(rings.first()?) < 0.0;
    // Mirrored, so that corners turn left.
    let place = |c: &Corner| c.uv * scale * DVec2::new(if is_reversed { -1.0 } else { 1.0 }, 1.0);
    let mut rings = rings.into_iter();
    let mut around = rings.next()?.clone();
    for ring in rings {
        let pairs = (0..around.len()).flat_map(|i| (0..ring.len()).map(move |j| (i, j)));
        let length = |(i, j): &(usize, usize)| (place(&around[*i]) - place(&ring[*j])).length_squared();
        let (i, j) = pairs.min_by(|a, b| length(a).total_cmp(&length(b)))?;
        let there = ring[j..].iter().chain(&ring[..=j]).copied();
        let back = around[i];
        around.splice(i + 1..i + 1, there.chain([back]));
    }
    let mut triangles = Vec::with_capacity(around.len());
    while around.len() > 2 {
        let n = around.len();
        let mut best = (0, f64::NEG_INFINITY);
        for i in 0..n {
            let [a, b, c] = [(i + n - 1) % n, i, (i + 1) % n].map(|k| place(&around[k]));
            let turn = (b - a).perp_dot(c - a);
            let size = (b - a).length_squared() + (c - b).length_squared() + (a - c).length_squared();
            let mut worth = turn / size.max(1e-300);
            if worth > best.1 && worth > 0.0 {
                let is_in = |p: DVec2| {
                    (b - a).perp_dot(p - a) > 0.0
                        && (c - b).perp_dot(p - b) > 0.0
                        && (a - c).perp_dot(p - c) > 0.0
                };
                if around.iter().any(|corner| is_in(place(corner))) {
                    worth -= 1.0;
                }
            }
            if worth > best.1 {
                best = (i, worth);
            }
        }
        let i = best.0;
        let triangle = [(i + n - 1) % n, i, (i + 1) % n].map(|k| around[k].point);
        if triangle[0] != triangle[1] && triangle[1] != triangle[2] && triangle[2] != triangle[0] {
            triangles.push(triangle);
        }
        around.remove(i);
    }
    // The outline runs backwards, and so do the triangles that were cut from it.
    if is_reversed {
        triangles.iter_mut().for_each(|t| t.swap(1, 2));
    }
    Some(triangles)
}
