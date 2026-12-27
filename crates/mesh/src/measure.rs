//! Points, edges, circles and faces of a mesh, and the distances and angles between them.

use std::f64::consts::{FRAC_PI_2, TAU};
use std::sync::Arc;

use rslicer_geometry::glam::{DAffine3, DVec3};

use crate::Mesh;
use crate::cut::Plane;
use crate::faces::Faces;
use crate::paint::{closest_between_segments, closest_on_segment, normal_matrix};

/// Something on a mesh that can be measured.
// Orca: Measure.hpp::SurfaceFeature
#[derive(Clone, Debug, PartialEq)]
pub enum Feature {
    Point(DVec3),
    Edge {
        ends: [DVec3; 2],
        /// Of the regular polygon that this is a side of.
        center: Option<DVec3>,
    },
    /// Also stands for arcs.
    Circle {
        center: DVec3,
        normal: DVec3,
        radius: f64,
    },
    Face {
        normal: DVec3,
        /// Somewhere in the middle.
        point: DVec3,
        /// The straight parts of its outline.
        edges: Arc<[[DVec3; 2]]>,
    },
}

/// Two points and the distance between them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Span {
    pub from: DVec3,
    pub to: DVec3,
}

/// The angle between two arms that start near `apex`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Angle {
    pub radians: f64,
    /// Where the lines through the arms meet, or where the first passes the second.
    pub apex: DVec3,
    /// Each points away from the apex.
    pub arms: [[DVec3; 2]; 2],
    /// Whether the lines do meet.
    pub coplanar: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Measurement {
    /// Between the points where the features are closest.
    pub nearest: Option<Span>,
    /// At a right angle to the line or plane that an edge or face is on, which may be beyond its ends.
    pub perpendicular: Option<Span>,
    pub angle: Option<Angle>,
}

impl Span {
    pub fn length(&self) -> f64 {
        self.from.distance(self.to)
    }

    fn reversed(self) -> Self {
        Self { from: self.to, to: self.from }
    }

    fn shorter(self, other: Self) -> Self {
        if other.length() < self.length() { other } else { self }
    }
}

/// Finds the features of a mesh.
// Orca: Measure.cpp::MeasuringImpl
pub struct Features {
    mesh: Arc<Mesh>,
    faces: Faces,
}

/// How close to an edge or circle a point must be to mean it, in mm.
const REACH: f64 = 0.5;
/// How well points must fit a circle, in mm.
const ROUND: f64 = 0.05;

impl Features {
    pub fn new(mesh: Arc<Mesh>) -> Self {
        Self { faces: Faces::new(&mesh), mesh }
    }

    pub fn face_count(&self) -> u32 {
        self.faces.normals.len() as u32
    }

    /// The flat face that a triangle belongs to.
    pub fn face_of(&self, triangle: u32) -> u32 {
        self.faces.of(triangle)
    }

    pub fn triangles(&self, face: u32) -> &[u32] {
        self.faces.triangles(face)
    }

    /// The features of a face: those of its outlines, and last the face itself.
    // Orca: Measure.cpp::extract_features
    pub fn of_face(&self, face: u32) -> Vec<Feature> {
        let normal = self.faces.normals[face as usize];
        let borders = self.faces.borders(&self.mesh, face);
        let mut features = Vec::new();
        for border in &borders {
            outline_features(border, normal, &mut features);
        }
        let count = borders.iter().map(Vec::len).sum::<usize>();
        let point = if count > 0 {
            borders.iter().flatten().sum::<DVec3>() / count as f64
        } else {
            self.mesh.corners(self.triangles(face)[0] as usize)[0].as_dvec3()
        };
        let edges = features
            .iter()
            .filter_map(|f| if let Feature::Edge { ends, .. } = f { Some(*ends) } else { None })
            .collect();
        features.push(Feature::Face { normal, point, edges });
        features
    }

    /// The feature under a pointer: a corner, edge or circle if one is close, else the face.
    // Orca: Measure.cpp::MeasuringImpl::get_feature
    pub fn at(&self, triangle: u32, point: DVec3) -> Feature {
        let mut features = self.of_face(self.face_of(triangle));
        let distance = |f: &Feature| match f {
            Feature::Face { .. } => f64::INFINITY,
            _ => measure(f, &Feature::Point(point)).nearest.map_or(f64::INFINITY, |span| span.length()),
        };
        let closest = (0..features.len())
            .map(|i| (i, distance(&features[i])))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .filter(|c| c.1 < REACH);
        let feature = features.swap_remove(closest.map_or(features.len() - 1, |c| c.0));
        if let Feature::Edge { ends, .. } = feature {
            let near = (0.1 * ends[0].distance(ends[1])).clamp(0.025, 0.5);
            if let Some(&end) = ends.iter().find(|end| end.distance(point) < near) {
                return Feature::Point(end);
            }
        }
        feature
    }
}

/// The circle that fits points in a plane best, and how far they are from it, on average.
fn fit_circle(points: &[DVec3], normal: DVec3) -> Option<(DVec3, f64, f64)> {
    let (x, y) = Plane { normal, offset: 0.0 }.axes();
    let middle = points.iter().sum::<DVec3>() / points.len() as f64;
    let flat: Vec<(f64, f64)> = points.iter().map(|&p| ((p - middle).dot(x), (p - middle).dot(y))).collect();
    // Least squares on u² + v² = 2au + 2bv + c. The means of u and v are 0.
    let (mut uu, mut uv, mut vv, mut ru, mut rv, mut rr) = (0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
    for &(u, v) in &flat {
        let r = u * u + v * v;
        (uu, uv, vv) = (uu + u * u, uv + u * v, vv + v * v);
        (ru, rv, rr) = (ru + r * u, rv + r * v, rr + r);
    }
    let det = uu * vv - uv * uv;
    if det <= 1e-9 * (uu + vv).powi(2) {
        return None;
    }
    let (a, b) = (0.5 * (ru * vv - rv * uv) / det, 0.5 * (rv * uu - ru * uv) / det);
    let radius = (rr / flat.len() as f64 + a * a + b * b).sqrt();
    let off = flat.iter().map(|&(u, v)| ((u - a).hypot(v - b) - radius).powi(2)).sum::<f64>();
    Some((middle + x * a + y * b, radius, (off / flat.len() as f64).sqrt()))
}

fn outline_features(border: &[DVec3], normal: DVec3, out: &mut Vec<Feature>) {
    let n = border.len();
    if n < 3 {
        return;
    }
    let at = |i: usize| border[i % n];
    // From each point to the next.
    let lengths: Vec<f64> = (0..n).map(|i| at(i).distance(at(i + 1))).collect();
    let alike = |a: f64, b: f64| (a - b).abs() <= 0.01 * a.max(b) + 0.005;

    if n > 4
        && (0..n).all(|i| alike(lengths[i], lengths[(i + 1) % n]))
        && let Some((center, radius, error)) = fit_circle(border, normal)
        && error < ROUND
    {
        if n > 8 {
            out.push(Feature::Circle { center, normal, radius });
        } else {
            out.extend((0..n).map(|i| Feature::Edge { ends: [at(i), at(i + 1)], center: Some(center) }));
        }
        return;
    }

    // How much the outline turns at each point. Arcs turn by the same angle again and again.
    let turns: Vec<f64> = (0..n)
        .map(|i| {
            let (before, after) = (at(i) - at(i + n - 1), at(i + 1) - at(i));
            before.cross(after).dot(normal).atan2(before.dot(after))
        })
        .collect();
    let mut in_arc = vec![false; n];
    let breaks: Vec<usize> = (0..n).filter(|&i| (turns[i] - turns[(i + n - 1) % n]).abs() > 0.01).collect();
    for (k, &first) in breaks.iter().enumerate() {
        // The points of the run, not counting those where it starts and ends.
        let run = match (breaks[(k + 1) % breaks.len()] + n - first) % n {
            0 => n,
            run => run,
        };
        if run < 4
            || run + 2 > n + 1
            || !(first..first + run - 2).all(|i| alike(lengths[i % n], lengths[(i + 1) % n]))
        {
            continue;
        }
        let points: Vec<DVec3> = (0..run + 2).map(|i| at(first + n - 1 + i)).collect();
        let edges = (0..=run).map(|i| (first + n - 1 + i) % n);
        let length: f64 = edges.clone().map(|i| lengths[i]).sum();
        if let Some((center, radius, error)) = fit_circle(&points, normal)
            && error < ROUND
            && length / radius > 0.9 * FRAC_PI_2
        {
            out.push(Feature::Circle { center, normal, radius });
            edges.for_each(|i| in_arc[i] = true);
        }
    }

    // Straight runs of the other edges, starting where one begins.
    let direction = |i: usize| (at(i + 1) - at(i)).normalize_or_zero();
    let begins = |i: usize| {
        let before = (i + n - 1) % n;
        !in_arc[i] && (in_arc[before] || direction(before).dot(direction(i)) < 1.0 - 1e-6)
    };
    for first in (0..n).filter(|&i| begins(i)) {
        let mut last = first + 1;
        while !in_arc[last % n] && !begins(last % n) {
            last += 1;
        }
        out.push(Feature::Edge { ends: [at(first), at(last)], center: None });
    }
}

impl Feature {
    pub fn transformed(&self, by: &DAffine3) -> Self {
        let place = |p: DVec3| by.transform_point3(p);
        let turn = |normal: DVec3| (normal_matrix(by) * normal).normalize_or(normal);
        match self {
            &Self::Point(p) => Self::Point(place(p)),
            &Self::Edge { ends, center } => Self::Edge { ends: ends.map(place), center: center.map(place) },
            &Self::Circle { center, normal, radius } => {
                let (x, y) = Plane { normal, offset: 0.0 }.axes();
                let scale = 0.5 * (by.transform_vector3(x).length() + by.transform_vector3(y).length());
                Self::Circle { center: place(center), normal: turn(normal), radius: radius * scale }
            }
            Self::Face { normal, point, edges } => Self::Face {
                normal: turn(*normal),
                point: place(*point),
                edges: edges.iter().map(|ends| ends.map(place)).collect(),
            },
        }
    }

    /// The point that stands for the feature when measuring to its middle.
    pub fn center(&self) -> DVec3 {
        match *self {
            Self::Point(p) => p,
            Self::Edge { ends, center } => center.unwrap_or((ends[0] + ends[1]) * 0.5),
            Self::Circle { center, .. } => center,
            Self::Face { point, .. } => point,
        }
    }
}

fn parallel(a: DVec3, b: DVec3) -> bool {
    a.dot(b).abs() > 1.0 - 1e-9
}

/// Measures from one feature to another.
///
/// Circles count as lines, not as discs; to measure from the middle, pass [`Feature::center`] as a point.
// Orca: Measure.cpp::get_measurement
pub fn measure(from: &Feature, to: &Feature) -> Measurement {
    use Feature::*;
    match (from, to) {
        (&Point(a), &Point(b)) => nearest(Span { from: a, to: b }),
        (&Point(p), Edge { ends: [a, b], .. }) => {
            let along = (b - a).normalize_or_zero();
            Measurement {
                nearest: Some(Span { from: p, to: closest_on_segment(*a, *b, p) }),
                perpendicular: Some(Span { from: p, to: a + along * (p - a).dot(along) }),
                angle: None,
            }
        }
        (&Point(p), &Circle { center, normal, radius }) => {
            nearest(Span { from: p, to: on_circle(center, normal, radius, p) })
        }
        (&Point(p), &Face { normal, point, .. }) => {
            Measurement { perpendicular: Some(onto_plane(p, normal, point)), ..Default::default() }
        }
        (Edge { ends: a, .. }, Edge { ends: b, .. }) => {
            let [from, to] = closest_between_segments(*a, *b);
            Measurement { angle: angle_between(*a, *b), ..nearest(Span { from, to }) }
        }
        (Edge { ends: [a, b], .. }, &Circle { center, normal, radius }) => {
            nearest(closest_to_circle(center, normal, radius, |p| closest_on_segment(*a, *b, p)).reversed())
        }
        (Edge { ends, .. }, Face { normal, point, edges }) => {
            let [a, b] = *ends;
            let direction = (b - a).normalize_or_zero();
            if direction.dot(*normal).abs() < 1e-6 {
                return Measurement {
                    perpendicular: Some(
                        onto_plane(a, *normal, *point).shorter(onto_plane(b, *normal, *point)),
                    ),
                    ..Default::default()
                };
            }
            let spans = edges.iter().map(|&edge| {
                let [from, to] = closest_between_segments(*ends, edge);
                Span { from, to }
            });
            Measurement {
                nearest: spans.reduce(Span::shorter),
                perpendicular: None,
                angle: Some(angle_to_plane(*ends, *normal, *point)),
            }
        }
        (&Circle { center, normal, radius }, &Circle { center: c, normal: n, radius: r }) => {
            nearest(closest_to_circle(center, normal, radius, |p| on_circle(c, n, r, p)))
        }
        (&Circle { center, normal, radius }, Face { normal: n, point, edges }) => {
            let spans = edges
                .iter()
                .map(|&[a, b]| closest_to_circle(center, normal, radius, |p| closest_on_segment(a, b, p)));
            Measurement {
                nearest: spans.reduce(Span::shorter),
                perpendicular: parallel(normal, *n).then(|| onto_plane(center, *n, *point)),
                angle: None,
            }
        }
        (&Face { normal, point, .. }, &Face { normal: n, point: p, .. }) => {
            if parallel(normal, n) {
                Measurement { perpendicular: Some(onto_plane(point, n, p)), ..Default::default() }
            } else {
                Measurement {
                    angle: Some(angle_between_planes([normal, n], [point, p])),
                    ..Default::default()
                }
            }
        }
        _ => {
            let Measurement { nearest, perpendicular, angle } = measure(to, from);
            Measurement {
                nearest: nearest.map(Span::reversed),
                perpendicular: perpendicular.map(Span::reversed),
                angle: angle.map(|a| Angle { arms: [a.arms[1], a.arms[0]], ..a }),
            }
        }
    }
}

/// How far to move and turn one face to put it against another.
// Orca: Measure.cpp::get_assembly_action
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mating {
    /// From the first face to the second, along the normal of the first, if they are parallel.
    pub distance: Option<f64>,
    /// Between the first normal and the opposite of the second.
    pub radians: f64,
}

/// What it takes to put two faces against each other. `None` for other features.
pub fn mate(first: &Feature, second: &Feature) -> Option<Mating> {
    let (&Feature::Face { normal: a, point: p, .. }, &Feature::Face { normal: b, point: q, .. }) =
        (first, second)
    else {
        return None;
    };
    Some(if parallel(a, b) {
        Mating { distance: Some((q - p).dot(a)), radians: 0.0 }
    } else {
        Mating { distance: None, radians: (-a.dot(b)).clamp(-1.0, 1.0).acos() }
    })
}

fn nearest(span: Span) -> Measurement {
    Measurement { nearest: Some(span), ..Default::default() }
}

fn onto_plane(p: DVec3, normal: DVec3, point: DVec3) -> Span {
    Span { from: p, to: p - normal * (p - point).dot(normal) }
}

fn on_circle(center: DVec3, normal: DVec3, radius: f64, p: DVec3) -> DVec3 {
    let out = p - center;
    let flat = out - normal * out.dot(normal);
    // From the axis all points are equally far.
    let flat =
        if flat.length() > 1e-9 * radius { flat.normalize() } else { Plane { normal, offset: 0.0 }.axes().0 };
    center + flat * radius
}

/// From the point of a circle that is closest to something, given how to find the point of that closest to another.
fn closest_to_circle(center: DVec3, normal: DVec3, radius: f64, other: impl Fn(DVec3) -> DVec3) -> Span {
    let (x, y) = Plane { normal, offset: 0.0 }.axes();
    let span = |angle: f64| {
        let from = center + (x * angle.cos() + y * angle.sin()) * radius;
        Span { from, to: other(from) }
    };
    // There are at most a few minima. Finds them by sampling, then narrows them down.
    const SAMPLES: usize = 128;
    let step = TAU / SAMPLES as f64;
    let lengths: Vec<f64> = (0..SAMPLES).map(|i| span(i as f64 * step).length()).collect();
    let mut best = span(0.0);
    for i in 0..SAMPLES {
        if lengths[i] > lengths[(i + 1) % SAMPLES] || lengths[i] > lengths[(i + SAMPLES - 1) % SAMPLES] {
            continue;
        }
        let (mut low, mut high) = ((i as f64 - 1.0) * step, (i as f64 + 1.0) * step);
        for _ in 0..60 {
            let (a, b) = (low + (high - low) / 3.0, high - (high - low) / 3.0);
            if span(a).length() < span(b).length() {
                high = b;
            } else {
                low = a;
            }
        }
        best = best.shorter(span(0.5 * (low + high))).shorter(span(i as f64 * step));
    }
    best
}

/// Turns an edge to point away from a point.
fn away_from(apex: DVec3, [a, b]: [DVec3; 2]) -> [DVec3; 2] {
    if apex.distance_squared(a) > apex.distance_squared(b) { [b, a] } else { [a, b] }
}

// Orca: Measure.cpp::angle_edge_edge
fn angle_between(first: [DVec3; 2], second: [DVec3; 2]) -> Option<Angle> {
    let [u, v] = [first, second].map(|[a, b]| (b - a).normalize_or_zero());
    if u == DVec3::ZERO || v == DVec3::ZERO || parallel(u, v) {
        return None;
    }
    // The point of the first line closest to the second, and the other way round.
    let (w, uv) = (first[0] - second[0], u.dot(v));
    let across = 1.0 - uv * uv;
    let apex = first[0] + u * ((uv * v.dot(w) - u.dot(w)) / across);
    let passing = second[0] + v * ((v.dot(w) - uv * u.dot(w)) / across);
    let arms = [away_from(apex, first), away_from(passing, second)];
    let [u, v] = arms.map(|[a, b]| (b - a).normalize_or_zero());
    Some(Angle { radians: u.angle_between(v), apex, arms, coplanar: apex.distance(passing) < 1e-4 })
}

/// Between an edge and its projection.
// Orca: Measure.cpp::angle_edge_plane
fn angle_to_plane(edge: [DVec3; 2], normal: DVec3, point: DVec3) -> Angle {
    let direction = edge[1] - edge[0];
    let apex = edge[0] + direction * ((point - edge[0]).dot(normal) / direction.dot(normal));
    let edge = away_from(apex, edge);
    let direction = (edge[1] - edge[0]).normalize_or_zero();
    let flat = direction - normal * direction.dot(normal);
    let (out, radians) = match flat.try_normalize().filter(|_| !parallel(direction, normal)) {
        Some(out) => (out, direction.angle_between(out)),
        // Straight up or down, so any direction will do.
        None => ((point - apex).try_normalize().unwrap_or(Plane { normal, offset: 0.0 }.axes().0), FRAC_PI_2),
    };
    let reach = [edge[0], edge[1]].map(|p| apex + out * apex.distance(p));
    Angle { radians, apex, arms: [edge, reach], coplanar: true }
}

// Orca: Measure.cpp::angle_plane_plane
fn angle_between_planes(normals: [DVec3; 2], points: [DVec3; 2]) -> Angle {
    let line = normals[0].cross(normals[1]).normalize();
    // The point of both planes that is closest to the first given point.
    let in_first = line.cross(normals[0]);
    let start = points[0] + in_first * ((points[1] - points[0]).dot(normals[1]) / in_first.dot(normals[1]));
    let feet = points.map(|p| start + line * (p - start).dot(line));
    let reach = points[0].distance(feet[0]).max(points[1].distance(feet[1])).max(10.0);
    let arms = [0, 1].map(|i| {
        let out = (points[i] - feet[i]).normalize_or(line.cross(normals[i]));
        [feet[i] + out * reach, feet[i] + out * (2.0 * reach)]
    });
    let [u, v] = arms.map(|[a, b]| (b - a).normalize_or_zero());
    Angle { radians: u.angle_between(v), apex: feet[0], arms, coplanar: feet[0].distance(feet[1]) < 1e-4 }
}
