use rslicer_geometry::glam::{DAffine3, DMat3, DVec3, Vec3};
use rslicer_geometry::{Aabb, TransformExt};

use crate::Plane;

/// The shape of the area that a stroke covers. Points are in the coordinates of the mesh, lengths in the world.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Brush {
    /// What a disc covers as seen from `eye`, moved from one point to another. Leaves surfaces alone that face away. Finds
    /// steep triangles that the reference misses.
    // Orca: TriangleSelector.hpp::{Circle, Capsule2D}
    Disc { from: DVec3, to: DVec3, eye: DVec3, radius: f64 },
    /// The inside of a ball moved from one point to another.
    // Orca: TriangleSelector.hpp::{Sphere, Capsule3D}
    Ball { from: DVec3, to: DVec3, radius: f64 },
    /// Between two heights of the world.
    // Orca: TriangleSelector.hpp::HeightRange
    Heights { bottom: f64, top: f64 },
}

/// One movement of the brush.
#[derive(Clone, Copy, Debug)]
pub struct Stroke {
    pub brush: Brush,
    pub to_world: DAffine3,
    /// Divides triangles to follow the outline of the brush. Otherwise paints every triangle it touches as a whole.
    pub divide: bool,
    /// Paints only overhangs: surfaces that face down and are tilted less than this from level, in radians.
    pub overhangs: Option<f64>,
    /// Leaves alone what is above this plane, in the coordinates of the mesh.
    pub clip: Option<Plane>,
}

impl Stroke {
    pub fn new(brush: Brush, to_world: DAffine3) -> Self {
        Self { brush, to_world, divide: true, overhangs: None, clip: None }
    }
}

/// How finely triangles are divided at the outline of a brush, in mm.
const DETAIL: f64 = 0.05;
const HEIGHTS_DETAIL: f64 = 0.1;
/// How far beyond its heights a height range still takes whole triangles in.
const HEIGHTS_MARGIN: f64 = 0.02;

/// An area prepared for asking which triangles are inside.
pub(super) struct Tool {
    shape: Shape,
    /// From the mesh to where lengths are to be measured, unless that is the same.
    space: Option<DAffine3>,
    /// Longest side of a triangle that is not divided any more.
    pub detail: f64,
    /// Paints the smallest triangles too if the outline crosses them.
    pub greedy: bool,
    pub clip: Option<Plane>,
}

enum Shape {
    Round { from: DVec3, to: DVec3, radius: f64, view: Option<DVec3> },
    Heights { bottom: f64, top: f64 },
    Triangle(FlatTriangle),
}

/// A triangle of another mesh.
pub(super) struct FlatTriangle {
    corners: [DVec3; 3],
    normal: DVec3,
}

/// How far another surface may be from a triangle to take its paint, in mm.
pub(super) const TRANSFER_REACH: f64 = 0.01;

impl Tool {
    pub fn new(stroke: &Stroke) -> Self {
        let scale = stroke.to_world.matrix3.x_axis.length();
        let even = [stroke.to_world.matrix3.y_axis, stroke.to_world.matrix3.z_axis]
            .iter()
            .all(|axis| (axis.length() - scale).abs() < 1e-4 * scale);
        // With the same scale in every direction all can stay in the coordinates of the mesh, bar the lengths.
        let space = if even && scale > 0.0 { None } else { Some(stroke.to_world) };
        let place = |p: DVec3| space.map_or(p, |space| space.transform_point3(p));
        let round = |from: DVec3, to: DVec3, radius: f64, eye: Option<DVec3>| {
            let (from, to) = (place(from), place(to));
            let unit = if space.is_none() { scale } else { 1.0 };
            let view = eye.map(|eye| (from - place(eye)).normalize_or(DVec3::NEG_Z));
            (Shape::Round { from, to, radius: radius / unit, view }, space, DETAIL.min(radius / 5.0) / unit)
        };
        let (shape, space, detail) = match stroke.brush {
            Brush::Disc { from, to, eye, radius } => round(from, to, radius, Some(eye)),
            Brush::Ball { from, to, radius } => round(from, to, radius, None),
            Brush::Heights { bottom, top } => {
                (Shape::Heights { bottom, top }, Some(stroke.to_world), HEIGHTS_DETAIL)
            }
        };
        Self { shape, space, detail, greedy: false, clip: stroke.clip }
    }

    /// Paints what lies on a triangle.
    pub fn on_triangle(corners: [Vec3; 3]) -> Option<Self> {
        let corners = corners.map(Vec3::as_dvec3);
        let [a, b, c] = corners;
        let normal = (b - a).cross(c - a).try_normalize()?;
        let centre = (a + b + c) / 3.0;
        let edges = [(a, b), (b, c), (c, a)];
        let inner = edges.iter().map(|&(a, b)| (centre - a).cross((b - a).normalize_or_zero()).length());
        let radius = inner.fold(f64::INFINITY, f64::min).max(0.1);
        Some(Self {
            shape: Shape::Triangle(FlatTriangle { corners, normal }),
            space: None,
            detail: DETAIL.min(radius / 5.0),
            greedy: true,
            clip: None,
        })
    }

    /// Where lengths are to be measured.
    pub fn place(&self, corners: [Vec3; 3]) -> [DVec3; 3] {
        corners.map(|p| self.space.map_or(p.as_dvec3(), |space| space.transform_point3(p.as_dvec3())))
    }

    /// Whether the brush can get at a surface with this normal of the mesh.
    pub fn reaches(&self, normal: DVec3) -> bool {
        match &self.shape {
            Shape::Round { view: Some(view), .. } => {
                let normal = self.space.map_or(normal, |space| normal_matrix(&space) * normal);
                normal.dot(*view) < 0.0
            }
            Shape::Triangle(triangle) => triangle.normal.dot(normal) >= 5f64.to_radians().cos(),
            _ => true,
        }
    }

    pub fn clips(&self, corners: &[Vec3; 3]) -> [bool; 3] {
        corners.map(|p| self.clip.is_some_and(|clip| clip.height(p.as_dvec3()) > 0.0))
    }

    pub fn contains(&self, p: DVec3) -> bool {
        match &self.shape {
            &Shape::Round { from, to, radius, view } => {
                let flat = |v: DVec3| view.map_or(v, |view| v - view * v.dot(view));
                let (from, to, p) = (flat(from), flat(to), flat(p));
                closest_on_segment(from, to, p).distance_squared(p) < radius * radius
            }
            Shape::Heights { bottom, top } => p.z > bottom - HEIGHTS_MARGIN && p.z < top + HEIGHTS_MARGIN,
            Shape::Triangle(triangle) => triangle.contains(p),
        }
    }

    pub fn touches(&self, corners: &[DVec3; 3]) -> bool {
        match &self.shape {
            &Shape::Round { from, to, radius, view } => {
                let flat = |v: DVec3| view.map_or(v, |view| v - view * v.dot(view));
                distance_squared(flat(from), flat(to), corners.map(flat)) < radius * radius
            }
            Shape::Heights { bottom, top } => {
                !(corners.iter().all(|p| p.z < bottom - 1e-4) || corners.iter().all(|p| p.z > top + 1e-4))
            }
            Shape::Triangle(triangle) => triangle.overlaps(corners),
        }
    }
}

/// Turns normals along with a surface. The results need not have unit length.
pub(crate) fn normal_matrix(space: &DAffine3) -> DMat3 {
    let sign = if space.is_mirrored() { -1.0 } else { 1.0 };
    // The cofactors, which exist even if the matrix cannot be inverted.
    let DMat3 { x_axis: x, y_axis: y, z_axis: z } = space.matrix3;
    DMat3::from_cols(y.cross(z), z.cross(x), x.cross(y)) * sign
}

pub(crate) fn closest_on_segment(a: DVec3, b: DVec3, p: DVec3) -> DVec3 {
    let along = b - a;
    let length = along.length_squared();
    if length > 0.0 { a + along * ((p - a).dot(along) / length).clamp(0.0, 1.0) } else { a }
}

/// The points of two segments that are closest to each other.
// Ericson, Real-Time Collision Detection, 5.1.9.
pub(crate) fn closest_between_segments([a, b]: [DVec3; 2], [c, d]: [DVec3; 2]) -> [DVec3; 2] {
    let (u, v, w) = (b - a, d - c, a - c);
    let (uu, uv, vv) = (u.length_squared(), u.dot(v), v.length_squared());
    let across = uu * vv - uv * uv;
    let s = if across > 1e-12 * uu * vv {
        ((uv * v.dot(w) - vv * u.dot(w)) / across).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let on_second = closest_on_segment(c, d, a + u * s);
    let on_first = closest_on_segment(a, b, on_second);
    [on_first, closest_on_segment(c, d, on_first)]
}

fn inside(p: DVec3, [a, b, c]: [DVec3; 3], normal: DVec3) -> bool {
    [(a, b), (b, c), (c, a)].iter().all(|&(a, b)| (b - a).cross(p - a).dot(normal) >= 0.0)
}

fn distance_squared(p: DVec3, q: DVec3, corners: [DVec3; 3]) -> f64 {
    let [a, b, c] = corners;
    let normal = (b - a).cross(c - a);
    if let Some(unit) = normal.try_normalize() {
        let (hp, hq) = ((p - a).dot(unit), (q - a).dot(unit));
        // Where the segment passes through the plane, and below or above its ends.
        if hp * hq < 0.0 && inside(p.lerp(q, hp / (hp - hq)), corners, normal) {
            return 0.0;
        }
        let below = [(p, hp), (q, hq)].into_iter().filter(|&(p, h)| inside(p - unit * h, corners, normal));
        if let Some(h) = below.map(|(_, h)| h * h).reduce(f64::min) {
            return h.min(to_edges(p, q, corners));
        }
    }
    to_edges(p, q, corners)
}

fn to_edges(p: DVec3, q: DVec3, [a, b, c]: [DVec3; 3]) -> f64 {
    [[a, b], [b, c], [c, a]]
        .map(|edge| {
            let [x, y] = closest_between_segments([p, q], edge);
            x.distance_squared(y)
        })
        .into_iter()
        .fold(f64::INFINITY, f64::min)
}

impl FlatTriangle {
    fn contains(&self, p: DVec3) -> bool {
        inside(p, self.corners, self.normal)
    }

    /// Whether some of another triangle is close and above or below this one. Touching does not count.
    fn overlaps(&self, other: &[DVec3; 3]) -> bool {
        // The part of it that is close enough.
        let height = |p: DVec3| (p - self.corners[0]).dot(self.normal);
        let mut near: Vec<DVec3> = other.to_vec();
        for sign in [1.0, -1.0] {
            let room = |p: DVec3| TRANSFER_REACH - sign * height(p);
            let mut kept = Vec::with_capacity(near.len() + 1);
            for i in 0..near.len() {
                let (p, q) = (near[i], near[(i + 1) % near.len()]);
                let (hp, hq) = (room(p), room(q));
                if hp >= 0.0 {
                    kept.push(p);
                }
                if hp * hq < 0.0 {
                    kept.push(p.lerp(q, hp / (hp - hq)));
                }
            }
            near = kept;
        }
        if near.len() < 3 {
            return false;
        }
        // Convex outlines overlap unless a side of one has the other entirely beyond it.
        let slack = 1e-4;
        let own = self.corners;
        let apart_from_own = (0..3).any(|i| {
            let out = (own[(i + 1) % 3] - own[i]).cross(self.normal).normalize_or_zero();
            near.iter().all(|p| (*p - own[i]).dot(out) > -slack)
        });
        let centre = near.iter().sum::<DVec3>() / near.len() as f64;
        let apart_from_other = (0..near.len()).any(|i| {
            let (p, q) = (near[i], near[(i + 1) % near.len()]);
            let Some(out) = (q - p).cross(self.normal).try_normalize() else { return false };
            let out = if (p - centre).dot(out) < 0.0 { -out } else { out };
            own.iter().all(|c| (*c - p).dot(out) > -slack)
        });
        !apart_from_own && !apart_from_other
    }

    pub fn bounds(corners: [Vec3; 3]) -> Aabb<Vec3> {
        let reach = Vec3::splat(TRANSFER_REACH as f32);
        let bounds: Aabb<Vec3> = corners.into_iter().collect();
        Aabb { min: bounds.min - reach, max: bounds.max + reach }
    }
}
