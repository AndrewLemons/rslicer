//! Cutting a mesh in two with a plane, and joints between the halves.

use std::f64::consts::TAU;

use rslicer_geometry::glam::{DAffine3, DMat3, DVec2, DVec3, Vec3};
use rslicer_geometry::{ExPolygon, Point, Ring, cross3, rotation_from_euler, triangulate};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::boolean::{BooleanOp, boolean};
use crate::ears::clip_ears;
use crate::topology::NONE;
use crate::{Mesh, MeshError, Monitor, shapes};

/// The points where `normal · p == offset`. The normal has unit length and points to the upper side.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plane {
    pub normal: DVec3,
    pub offset: f64,
}

/// One side of a cut.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CutPart {
    pub mesh: Mesh,
    /// The triangle of the original mesh that each triangle is a piece of, or [`NONE`] on the cut face.
    pub sources: Vec<u32>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cut {
    pub upper: CutPart,
    pub lower: CutPart,
}

/// Vertices this close to the plane count as on it, in mm, so that no needle-thin triangles arise.
const ON_PLANE: f64 = 1e-4;

impl Plane {
    pub const fn horizontal(z: f64) -> Self {
        Self { normal: DVec3::Z, offset: z }
    }

    pub fn through(point: DVec3, normal: DVec3) -> Self {
        let normal = normal.normalize_or(DVec3::Z);
        Self { normal, offset: normal.dot(point) }
    }

    /// The XY plane of a coordinate frame, with its Z axis pointing up.
    pub fn of_frame(frame: &DAffine3) -> Self {
        Self::through(frame.translation, frame.matrix3.x_axis.cross(frame.matrix3.y_axis))
    }

    pub fn height(&self, p: DVec3) -> f64 {
        self.normal.dot(p) - self.offset
    }

    pub fn shifted(self, by: f64) -> Self {
        Self { offset: self.offset + by, ..self }
    }

    /// Two directions that span the plane, right-handed with the normal.
    pub(crate) fn axes(&self) -> (DVec3, DVec3) {
        // Axis-aligned planes keep axis-aligned coordinates.
        let seed = if self.normal.z.abs() > 0.5 { DVec3::X } else { DVec3::Z };
        let x = (seed - self.normal * seed.dot(self.normal)).normalize();
        (x, self.normal.cross(x))
    }
}

/// Cuts a mesh along a plane and closes the cut faces.
///
/// Faces that lie in the plane are part of the cut faces. Both parts are closed if the mesh is.
// Orca: TriangleMeshSlicer.cpp::cut_mesh
pub fn cut(mesh: &Mesh, plane: Plane) -> Cut {
    cut_with(mesh, plane, true)
}

/// Like [`cut`], but leaves the cut open.
pub fn cut_open(mesh: &Mesh, plane: Plane) -> Cut {
    cut_with(mesh, plane, false)
}

fn cut_with(mesh: &Mesh, plane: Plane, closed: bool) -> Cut {
    let heights: Vec<f64> = mesh
        .vertices()
        .iter()
        .map(|v| plane.height(v.as_dvec3()))
        .map(|h| if h.abs() <= ON_PLANE { 0.0 } else { h })
        .collect();
    let mut upper = Side::new(mesh, plane, &heights);
    let mut lower = Side::new(mesh, plane, &heights);
    for (t, &triangle) in mesh.triangles().iter().enumerate() {
        let h = triangle.map(|v| heights[v as usize]);
        let (above, below) = (h.iter().any(|&h| h > 0.0), h.iter().any(|&h| h < 0.0));
        match (above, below) {
            (false, false) => {}
            (true, false) => upper.add(t as u32, &triangle.map(Corner::Vertex)),
            (false, true) => lower.add(t as u32, &triangle.map(Corner::Vertex)),
            (true, true) => {
                let (mut over, mut under) = (Vec::with_capacity(4), Vec::with_capacity(4));
                for i in 0..3 {
                    let j = (i + 1) % 3;
                    let corner = Corner::Vertex(triangle[i]);
                    if h[i] >= 0.0 {
                        over.push(corner);
                    }
                    if h[i] <= 0.0 {
                        under.push(corner);
                    }
                    if h[i] * h[j] < 0.0 {
                        let crossing =
                            Corner::Crossing(triangle[i].min(triangle[j]), triangle[i].max(triangle[j]));
                        over.push(crossing);
                        under.push(crossing);
                    }
                }
                upper.add(t as u32, &over);
                lower.add(t as u32, &under);
            }
        }
    }
    Cut { upper: upper.finish(closed, false), lower: lower.finish(closed, true) }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Corner {
    Vertex(u32),
    /// Of the plane with the edge between two vertices, the lower one first.
    Crossing(u32, u32),
}

/// Collects the triangles on one side of the plane.
struct Side<'m> {
    mesh: &'m Mesh,
    plane: Plane,
    heights: &'m [f64],
    index: FxHashMap<Corner, u32>,
    vertices: Vec<Vec3>,
    on_plane: Vec<bool>,
    triangles: Vec<[u32; 3]>,
    sources: Vec<u32>,
}

impl<'m> Side<'m> {
    fn new(mesh: &'m Mesh, plane: Plane, heights: &'m [f64]) -> Self {
        Self {
            mesh,
            plane,
            heights,
            index: FxHashMap::default(),
            vertices: Vec::new(),
            on_plane: Vec::new(),
            triangles: Vec::new(),
            sources: Vec::new(),
        }
    }

    fn vertex(&mut self, corner: Corner) -> u32 {
        *self.index.entry(corner).or_insert_with(|| {
            let position = |v: u32| self.mesh.vertices()[v as usize].as_dvec3();
            let (at, on_plane) = match corner {
                Corner::Vertex(v) => (self.mesh.vertices()[v as usize], self.heights[v as usize] == 0.0),
                Corner::Crossing(a, b) => {
                    let (ha, hb) = (self.heights[a as usize], self.heights[b as usize]);
                    let p = position(a).lerp(position(b), ha / (ha - hb));
                    ((p - self.plane.normal * self.plane.height(p)).as_vec3(), true)
                }
            };
            self.vertices.push(at);
            self.on_plane.push(on_plane);
            self.vertices.len() as u32 - 1
        })
    }

    /// Adds a triangle or quadrangle.
    fn add(&mut self, source: u32, corners: &[Corner]) {
        let ids: Vec<u32> = corners.iter().map(|&c| self.vertex(c)).collect();
        match ids[..] {
            [a, b, c] => self.push([a, b, c], source),
            [a, b, c, d] => {
                let distance =
                    |i: u32, j: u32| self.vertices[i as usize].distance_squared(self.vertices[j as usize]);
                if distance(a, c) <= distance(b, d) {
                    self.push([a, b, c], source);
                    self.push([a, c, d], source);
                } else {
                    self.push([a, b, d], source);
                    self.push([b, c, d], source);
                }
            }
            _ => unreachable!("a plane cuts a triangle into triangles and quadrangles"),
        }
    }

    fn push(&mut self, triangle: [u32; 3], source: u32) {
        self.triangles.push(triangle);
        self.sources.push(source);
    }

    fn finish(mut self, closed: bool, faces_up: bool) -> CutPart {
        if closed {
            let rim = self.rim();
            if !rim.is_empty() {
                let (x, y) = self.plane.axes();
                // Mirrored for the face that looks down, so that its outlines are counter-clockwise too.
                let x = if faces_up { x } else { -x };
                let place = |v: u32| {
                    let p = self.vertices[v as usize].as_dvec3();
                    Point::from_mm(DVec2::new(p.dot(x), p.dot(y)))
                };
                for triangle in triangulate_loops(&rim, place) {
                    self.push(triangle, NONE);
                }
            }
        }
        CutPart { mesh: Mesh::from_valid(self.vertices, self.triangles), sources: self.sources }
    }

    /// The loops of edges on the plane that lack a triangle on their other side, in the direction that triangle needs.
    fn rim(&self) -> Vec<Vec<u32>> {
        let mut open: Vec<[u32; 2]> = Vec::new();
        let mut waiting: FxHashMap<[u32; 2], Vec<usize>> = FxHashMap::default();
        for t in &self.triangles {
            for i in 0..3 {
                let (a, b) = (t[i], t[(i + 1) % 3]);
                if !(self.on_plane[a as usize] && self.on_plane[b as usize]) {
                    continue;
                }
                if let Some(twin) = waiting.get_mut(&[a, b]).and_then(Vec::pop) {
                    open[twin] = [NONE; 2];
                } else {
                    waiting.entry([b, a]).or_default().push(open.len());
                    open.push([b, a]);
                }
            }
        }
        open.retain(|e| e[0] != NONE);
        chain(&open)
    }
}

/// Joins directed edges into loops. Those that do not close are closed by a straight edge.
fn chain(edges: &[[u32; 2]]) -> Vec<Vec<u32>> {
    let mut starts: FxHashMap<u32, Vec<usize>> = FxHashMap::default();
    let mut balance: FxHashMap<u32, i32> = FxHashMap::default();
    for (i, &[a, b]) in edges.iter().enumerate().rev() {
        starts.entry(a).or_default().push(i);
        *balance.entry(a).or_default() += 1;
        *balance.entry(b).or_default() -= 1;
    }
    let mut used = vec![false; edges.len()];
    let mut loops = Vec::new();
    // Open chains must be followed from their beginning.
    let begins_chain = |i: usize| balance[&edges[i][0]] > 0;
    for seed in (0..edges.len()).filter(|&i| begins_chain(i)).chain(0..edges.len()) {
        if used[seed] {
            continue;
        }
        let mut points: Vec<u32> = Vec::new();
        let mut at = seed;
        loop {
            used[at] = true;
            points.push(edges[at][0]);
            let end = edges[at][1];
            // Where loops touch themselves, split them there.
            if let Some(start) = points.iter().position(|&p| p == end) {
                loops.push(points.split_off(start));
            }
            let next = starts.get_mut(&end).and_then(|list| {
                while let Some(i) = list.pop() {
                    if !used[i] {
                        return Some(i);
                    }
                }
                None
            });
            match next {
                Some(next) => at = next,
                None => {
                    if !points.is_empty() {
                        points.push(end);
                        loops.push(points);
                    }
                    break;
                }
            }
        }
    }
    loops.retain(|l| l.len() >= 3);
    loops
}

/// Triangulates the area inside loops of vertices, using each edge of the loops exactly once.
///
/// `place` tells where a vertex lies in the plane. Counter-clockwise loops are outlines, clockwise loops are holes. The
/// triangles are counter-clockwise and join the loops edge to edge, also where points lie in line or coincide.
pub fn triangulate_loops(loops: &[Vec<u32>], place: impl Fn(u32) -> Point) -> Vec<[u32; 3]> {
    let rings: Vec<Vec<Point>> = loops.iter().map(|l| l.iter().map(|&v| place(v)).collect()).collect();
    let areas: Vec<i128> = rings.iter().map(|r| Ring::new(r).twice_area()).collect();
    let mut outers: Vec<usize> = (0..loops.len()).filter(|&i| areas[i] > 0).collect();
    // Smallest first, so that the first one around a hole is the innermost.
    outers.sort_by_key(|&i| areas[i]);
    let mut holes: Vec<Vec<usize>> = vec![Vec::new(); loops.len()];
    for hole in (0..loops.len()).filter(|&i| areas[i] < 0) {
        let owner = outers.iter().copied().find(|&outer| {
            areas[outer] >= -areas[hole] && {
                let outer = Ring::new(&rings[outer]);
                rings[hole].iter().filter(|&&p| outer.contains(p)).count() * 2 > rings[hole].len()
            }
        });
        // A hole in nothing is the outline of a solid seen from inside. Leave it open.
        if let Some(owner) = owner {
            holes[owner].push(hole);
        }
    }
    outers.sort_unstable();
    let mut triangles = Vec::new();
    // Slits without area still need faces to join their two sides.
    for slit in (0..loops.len()).filter(|&i| areas[i] == 0) {
        triangles.extend(loops[slit][1..].windows(2).map(|w| [loops[slit][0], w[0], w[1]]));
    }
    for outer in outers {
        let members: Vec<usize> = std::iter::once(outer).chain(holes[outer].iter().copied()).collect();
        let area = ExPolygon::from_rings(members.iter().map(|&i| Ring::new(&rings[i])));
        let ids: Vec<u32> = members.iter().flat_map(|&i| loops[i].iter().copied()).collect();
        let first = triangles.len();
        let points = area.as_ref().points();
        let covered = |triangles: &[[u32; 3]]| -> i128 {
            let twice =
                |t: &[u32; 3]| cross3(points[t[0] as usize], points[t[1] as usize], points[t[2] as usize]);
            triangles.iter().map(|t| i128::from(twice(t))).sum()
        };
        let whole: i128 = members.iter().map(|&i| areas[i]).sum();
        let mut found = triangulate(area.as_ref());
        if covered(&found) != whole {
            let members: Vec<&[Point]> = members.iter().map(|&i| &rings[i][..]).collect();
            if let Some(exact) = clip_ears(&members).filter(|t| covered(t) == whole) {
                found = exact;
            }
        }
        triangles.extend(found.into_iter().map(|t| t.map(|i| ids[i as usize])));
        let rim = members.iter().flat_map(|&i| {
            let points = &loops[i];
            (0..points.len()).map(move |j| [points[j], points[(j + 1) % points.len()]])
        });
        insert_skipped(&mut triangles, first, rim, &place);
    }
    triangles
}

/// The triangulation leaves out triangles without area, and with them vertices in the middle of a straight run. Splits
/// the triangles along such runs, so that the result joins itself and the rim edge to edge.
fn insert_skipped(
    triangles: &mut Vec<[u32; 3]>,
    first: usize,
    rim: impl Iterator<Item = [u32; 2]>,
    place: impl Fn(u32) -> Point,
) {
    let mut edges: FxHashMap<[u32; 2], usize> = FxHashMap::default();
    for (i, t) in triangles.iter().enumerate().skip(first) {
        for e in 0..3 {
            edges.insert([t[e], t[(e + 1) % 3]], i);
        }
    }
    // The directed edges that some triangle should have but none has, by their start.
    let mut wanted: FxHashMap<u32, Vec<u32>> = FxHashMap::default();
    let mut rim_edges: FxHashSet<[u32; 2]> = FxHashSet::default();
    for [a, b] in rim {
        rim_edges.insert([a, b]);
        if !edges.contains_key(&[a, b]) {
            wanted.entry(a).or_default().push(b);
        }
    }
    let mut unmatched = Vec::new();
    for t in &triangles[first..] {
        for e in 0..3 {
            let [a, b] = [t[e], t[(e + 1) % 3]];
            if !rim_edges.contains(&[a, b]) && !edges.contains_key(&[b, a]) {
                wanted.entry(b).or_default().push(a);
                unmatched.push([a, b]);
            }
        }
    }
    let between = |a: u32, b: u32| place(b).as_f64() - place(a).as_f64();
    unmatched.sort_by(|x, y| {
        between(y[0], y[1]).length_squared().total_cmp(&between(x[0], x[1]).length_squared())
    });
    for [a, b] in unmatched {
        let whole = between(a, b);
        let mut run = vec![a];
        let mut end = a;
        while end != b {
            // One small step at a time along the edge.
            let done = between(a, end).dot(whole);
            let next = wanted.get(&end).into_iter().flatten().copied().filter(|&v| {
                let to = between(a, v);
                let ahead = to.dot(whole);
                // Points can coincide after rounding.
                to.perp_dot(whole) == 0.0
                    && (ahead > done || ahead == done && !run.contains(&v))
                    && ahead <= whole.length_squared()
            });
            match next.min_by(|&v, &w| between(end, v).dot(whole).total_cmp(&between(end, w).dot(whole))) {
                Some(next) => end = next,
                None => break,
            }
            run.push(end);
        }
        if end != b || run.len() < 3 {
            continue;
        }
        let whole = edges[&[a, b]];
        let Some(apex) = triangles[whole].into_iter().find(|&v| v != a && v != b) else { continue };
        for (k, step) in run.windows(2).enumerate() {
            if let Some(ends) = wanted.get_mut(&step[0])
                && let Some(i) = ends.iter().position(|&v| v == step[1])
            {
                ends.swap_remove(i);
            }
            let piece = [step[0], step[1], apex];
            let index = if k == 0 { whole } else { triangles.len() };
            if k == 0 {
                triangles[index] = piece;
            } else {
                triangles.push(piece);
            }
            for e in 0..3 {
                edges.insert([piece[e], piece[(e + 1) % 3]], index);
            }
        }
    }
}

/// Dovetail joint along a cut. Lengths in mm, angles in radians.
// Orca: CutUtils.hpp::Cut::Groove
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dovetail {
    pub depth: f64,
    /// At the narrow end.
    pub width: f64,
    /// Between the flanks and the cut plane; below a right angle the joint locks.
    pub flank_angle: f64,
    /// Narrows the groove along its length, so that it wedges.
    pub taper: f64,
    /// Number of grooves side by side, along X.
    pub count: usize,
    /// Between grooves.
    pub gap: f64,
    /// Play between tongue and groove.
    pub depth_tolerance: f64,
    pub width_tolerance: f64,
}

impl Default for Dovetail {
    fn default() -> Self {
        Self {
            depth: 2.0,
            width: 8.0,
            flank_angle: TAU / 6.0,
            taper: 0.0,
            count: 1,
            gap: 1.0,
            depth_tolerance: 0.1,
            width_tolerance: 0.1,
        }
    }
}

impl Dovetail {
    /// How much width a groove takes at most in an object of the given radius.
    // Orca: CutUtils.cpp::Cut::calculate_groove_width
    pub fn outer_width(&self, object_radius: f64) -> f64 {
        let flanks = if self.flank_angle.abs() < 1e-4 {
            2.0 * self.depth
        } else {
            2.0 * self.depth / self.flank_angle.tan()
        };
        self.width + flanks.max(0.0) + 2.0 * 1.125 * object_radius * self.taper.tan()
    }
}

/// Cuts a closed mesh in two parts that slide together. The tongues belong to the upper part.
///
/// The grooves run along the Y axis of `frame` and are centered on its XY plane.
// Orca: CutUtils.cpp::Cut::perform_with_groove
pub fn cut_dovetail(
    mesh: &Mesh,
    frame: &DAffine3,
    joint: &Dovetail,
    monitor: Monitor,
) -> Result<[Mesh; 2], MeshError> {
    let to_frame = frame.inverse();
    let local = mesh.transformed(&to_frame)?;
    let bounds = local.bounds();
    if local.is_empty() {
        return Ok(Default::default());
    }
    let radius = bounds.size().as_dvec3().length() * 0.5;
    let half_depth = 0.5 * joint.depth;
    let outer_width = joint.outer_width(radius);
    // Far enough to contain the mesh with every groove, wherever the plane is.
    let reach = bounds.min.as_dvec3().abs().max(bounds.max.as_dvec3().abs()).max_element()
        + joint.depth
        + joint.count as f64 * (outer_width + joint.gap)
        + 1.0;

    let tool = |depth_play: f64, width_play: f64| -> Result<Mesh, MeshError> {
        let block = |z: [f64; 2]| {
            let size = 2.0 * reach;
            shapes::cuboid(size, size, z[1] - z[0]).translated(DVec3::new(-reach, -reach, z[0]))
        };
        let side = 0.5 * (joint.width + joint.depth / joint.flank_angle.tan()) - 0.5 * width_play;
        let mut solid = block([half_depth, 2.0 * reach])?;
        for i in 0..joint.count {
            let x = (i as f64 - 0.5 * (joint.count as f64 - 1.0)) * (joint.gap + outer_width);
            let mut tongue = block([depth_play - half_depth, half_depth])?;
            // Neighboring grooves share the space between them.
            let territory = 0.5 * (joint.gap + outer_width);
            let mut limits = Vec::new();
            if i > 0 {
                limits.push(Plane::through(DVec3::X * (x - territory), DVec3::NEG_X));
            }
            if i + 1 < joint.count {
                limits.push(Plane::through(DVec3::X * (x + territory), DVec3::X));
            }
            for sign in [-1.0, 1.0] {
                let turn = rotation_from_euler(DVec3::new(0.0, sign * joint.flank_angle, sign * joint.taper));
                limits.push(Plane::through(DVec3::X * (x + sign * side), turn * DVec3::Z));
            }
            for limit in limits {
                tongue = cut(&tongue, limit).lower.mesh;
            }
            solid = boolean(BooleanOp::Union, &solid, &tongue, monitor)?;
        }
        Ok(solid)
    };
    let upper = boolean(
        BooleanOp::Intersection,
        &local,
        &tool(joint.depth_tolerance, joint.width_tolerance)?,
        monitor,
    )?;
    let lower = boolean(BooleanOp::Difference, &local, &tool(0.0, 0.0)?, monitor)?;
    Ok([upper.transformed(frame)?, lower.transformed(frame)?])
}

/// Connector holes reach this far out of the cut face, in mm, so that the face is open there.
// Orca: CutUtils.hpp::CONNECTOR_HOLE_OVERLAP
pub const HOLE_OVERLAP: f64 = 0.05;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ConnectorKind {
    /// A peg on the lower part.
    #[default]
    Plug,
    /// A separate pin that goes into both parts.
    Dowel,
    /// A split peg on the lower part that locks into place.
    Snap,
}

/// Something that joins the two parts of a cut.
// Orca: Model.hpp::CutConnector, CutUtils.cpp::process_connector_cut
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Connector {
    pub kind: ConnectorKind,
    /// Narrows toward the ends.
    pub tapered: bool,
    /// Of the cross-section: 3, 4, 6, or many for a circle.
    pub sides: usize,
    pub radius: f64,
    /// How far it reaches into each part it has a hole in.
    pub depth: f64,
    /// Added to the radius of holes.
    pub radius_tolerance: f64,
    /// Added to the depth of the hole, for a dowel split between both holes.
    pub depth_tolerance: f64,
    /// For snaps: half the width of the slit, as a fraction of the radius.
    pub snap_gap: f64,
    /// For snaps: how much wider the middle is, as a fraction of the radius.
    pub snap_bulge: f64,
}

impl Default for Connector {
    fn default() -> Self {
        Self {
            kind: ConnectorKind::Plug,
            tapered: false,
            sides: 180,
            radius: 2.5,
            depth: 3.0,
            radius_tolerance: 0.0,
            depth_tolerance: 0.1,
            snap_gap: 0.3,
            snap_bulge: 0.15,
        }
    }
}

impl Connector {
    /// The connector itself, with the cut plane at Z = 0 and the upper part above it. A dowel is centered on the plane, the
    /// others stand on it.
    pub fn body(&self) -> Mesh {
        match self.kind {
            ConnectorKind::Dowel => self.dowel(self.radius, 2.0 * self.depth),
            ConnectorKind::Plug => self.plug(self.radius, self.depth),
            ConnectorKind::Snap => shapes::snap(self.radius, self.depth, self.snap_gap, self.snap_bulge),
        }
    }

    /// What to subtract from the upper part.
    pub fn upper_hole(&self) -> Mesh {
        let radius = self.radius + self.radius_tolerance;
        match self.kind {
            ConnectorKind::Dowel => cut(&self.wide_dowel(), Plane::horizontal(-HOLE_OVERLAP)).upper.mesh,
            ConnectorKind::Plug | ConnectorKind::Snap => {
                let depth = self.depth + self.depth_tolerance + HOLE_OVERLAP;
                let hole = if self.kind == ConnectorKind::Snap {
                    shapes::cylinder(radius, depth, 360)
                } else {
                    self.plug(radius, depth)
                };
                shifted(hole, -HOLE_OVERLAP)
            }
        }
    }

    /// What to subtract from the lower part, for a dowel. Otherwise the body is added to it.
    pub fn lower_hole(&self) -> Option<Mesh> {
        (self.kind == ConnectorKind::Dowel)
            .then(|| cut(&self.wide_dowel(), Plane::horizontal(HOLE_OVERLAP)).lower.mesh)
    }

    fn plug(&self, radius: f64, height: f64) -> Mesh {
        if self.tapered {
            shapes::frustum(radius, height, self.sides)
        } else {
            shapes::cylinder(radius, height, self.sides)
        }
    }

    fn dowel(&self, radius: f64, length: f64) -> Mesh {
        if self.tapered {
            shapes::double_cone(radius, 0.5 * length, self.sides)
        } else {
            shifted(shapes::cylinder(radius, length, self.sides), -0.5 * length)
        }
    }

    fn wide_dowel(&self) -> Mesh {
        self.dowel(self.radius + self.radius_tolerance, 2.0 * self.depth + self.depth_tolerance)
    }
}

fn shifted(mesh: Mesh, z: f64) -> Mesh {
    let (mut vertices, triangles) = mesh.into_parts();
    for v in &mut vertices {
        v.z = (v.z as f64 + z) as f32;
    }
    Mesh::from_valid(vertices, triangles)
}

/// The rotation that turns `from` onto `to`, both of unit length.
pub(crate) fn rotation_between(from: DVec3, to: DVec3) -> DMat3 {
    let axis = from.cross(to);
    let cos = from.dot(to);
    if cos < -1.0 + 1e-9 {
        // Any perpendicular axis will do. X is what users expect for a face on top.
        let side = if from.x.abs() < 0.9 { DVec3::X } else { DVec3::Y };
        let axis = (side - from * side.dot(from)).normalize();
        return DMat3::from_axis_angle(axis, std::f64::consts::PI);
    }
    let skew = DMat3::from_cols(
        DVec3::new(0.0, axis.z, -axis.y),
        DVec3::new(-axis.z, 0.0, axis.x),
        DVec3::new(axis.y, -axis.x, 0.0),
    );
    DMat3::IDENTITY + skew + skew * skew * (1.0 / (1.0 + cos))
}
