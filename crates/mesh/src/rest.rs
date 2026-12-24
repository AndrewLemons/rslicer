//! Faces that an object can lie on.

use rslicer_geometry::glam::{DAffine3, DMat3, DVec3};

use crate::convex_hull;
use crate::cut::rotation_between;
use crate::faces::Faces;
use crate::paint::normal_matrix;

/// A flat face of the convex hull of an object. Directions and points are in the coordinates of the object.
// Orca: LayOnFace.hpp::LayOnFacePlane
#[derive(Clone, Debug, PartialEq)]
pub struct RestingFace {
    /// Points outwards.
    pub normal: DVec3,
    pub centre: DVec3,
    /// Convex, counter-clockwise from outside.
    pub outline: Vec<DVec3>,
    /// As placed, in mm².
    pub area: f64,
    /// 1 if the face points straight down as the object is placed, -1 if up.
    pub downward: f64,
}

/// Faces must be at least this large, in mm² and mm as placed.
const MIN_AREA: f64 = 5.0;
const MIN_SIDE: f64 = 1.0;
/// Pointed faces are of no use either. In degrees.
const MIN_ANGLE: f64 = 1.0;

/// The faces that an object with these points can lie on, the largest first. `placement` turns, scales and mirrors the
/// object on the plate.
// Orca: LayOnFace.cpp::lay_on_face_planes
pub fn resting_faces(points: impl IntoIterator<Item = DVec3>, placement: &DAffine3) -> Vec<RestingFace> {
    let hull = convex_hull(points);
    let faces = Faces::new(&hull);
    let normals = normal_matrix(placement);
    let mut out = Vec::new();
    for face in 0..faces.normals.len() as u32 {
        let borders = faces.borders(&hull, face);
        let Some(outline) = borders.into_iter().max_by_key(Vec::len) else { continue };
        let placed: Vec<DVec3> = outline.iter().map(|&p| placement.transform_vector3(p)).collect();
        let n = placed.len();
        if n == 3 && (0..3).any(|i| placed[i].distance(placed[(i + 1) % 3]) < MIN_SIDE) {
            continue;
        }
        // Twice the area as a vector.
        let span = |points: &[DVec3]| -> DVec3 {
            (1..n - 1).map(|i| (points[i] - points[0]).cross(points[i + 1] - points[0])).sum()
        };
        let area = 0.5 * span(&placed).length();
        let pointed = (0..n).any(|i| {
            let [before, after] = [n - 1, 1].map(|k| (placed[(i + k) % n] - placed[i]).normalize_or_zero());
            before.dot(after) > MIN_ANGLE.to_radians().cos()
        });
        if area < MIN_AREA || pointed {
            continue;
        }
        // More precise than the normal of a single triangle, of which some are tiny.
        let normal = span(&outline).normalize_or_zero();
        let downward = -(normals * normal).normalize_or_zero().z;
        let centre = outline.iter().sum::<DVec3>() / n as f64;
        out.push(RestingFace { normal, centre, outline, area, downward });
    }
    out.sort_by(|a, b| b.area.total_cmp(&a.area));
    out
}

/// The largest face. Of several, like the top and the bottom of a box, the one that points down already, so that flat
/// objects stay as they are.
// Orca: LayOnFace.cpp::find_largest_plane
pub fn largest_resting_face(faces: &[RestingFace]) -> Option<&RestingFace> {
    let enough = faces.first()?.area * (1.0 - 1e-3);
    faces.iter().take_while(|f| f.area >= enough).reduce(|a, b| if b.downward > a.downward { b } else { a })
}

/// The face that points most in a direction, in the coordinates of the object.
// Orca: LayOnFace.cpp::find_plane_by_normal
pub fn resting_face_towards(faces: &[RestingFace], direction: DVec3) -> Option<&RestingFace> {
    faces.iter().reduce(|a, b| if b.normal.dot(direction) > a.normal.dot(direction) { b } else { a })
}

/// The face at a point of the object, no farther away than `tolerance` in mm as placed.
// Orca: LayOnFace.cpp::find_plane_at_point
pub fn resting_face_at<'a>(
    faces: &'a [RestingFace],
    placement: &DAffine3,
    point: DVec3,
    tolerance: f64,
) -> Option<&'a RestingFace> {
    let normals = normal_matrix(placement);
    // Mirroring turns outlines the other way.
    let turn = if placement.matrix3.determinant() < 0.0 { -1.0 } else { 1.0 };
    let place = |p: DVec3| placement.transform_vector3(p);
    faces.iter().find(|face| {
        let normal = (normals * face.normal).normalize_or_zero();
        let n = face.outline.len();
        (place(point) - place(face.centre)).dot(normal).abs() <= tolerance
            && (0..n).all(|i| {
                let (a, b) = (place(face.outline[i]), place(face.outline[(i + 1) % n]));
                let inwards = normal.cross((b - a) * turn).normalize_or_zero();
                (place(point) - a).dot(inwards) >= -tolerance
            })
    })
}

/// How to turn an object, after `placement`, for a face with this normal to point down. What points up is turned over
/// about the X axis, which leaves the object where it is.
// Orca: LayOnFace.cpp::lay_on_face_rotation
pub fn lay_flat(normal: DVec3, placement: &DAffine3) -> DMat3 {
    rotation_between((normal_matrix(placement) * normal).normalize_or(DVec3::NEG_Z), DVec3::NEG_Z)
}
