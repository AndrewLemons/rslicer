//! Placing a drawing on a model.
//!
//! A placement maps the frame of the drawing to that of the object: X to the right, Y up along the surface, Z out of it.
//!
//! All functions keep the size, the proportions and the mirroring of a drawing. Do the calculations in world coordinates
//! when the object is turned, so that "up" is what the user sees as up: multiply by the transform of the instance first and
//! by its inverse afterwards.

use rslicer_geometry::TransformExt;
use rslicer_geometry::glam::{DAffine3, DMat3, DQuat, DVec3};

use crate::{Surface, SurfacePoint};

/// On surfaces steeper than this towards the plate, the drawing stands upright; on flatter ones its top points to the back
/// of the plate. The Z of the normal.
// Orca: GLGizmoEmboss.cpp, UP_LIMIT
pub const UP_LIMIT: f64 = 0.9;

/// The direction along a surface that counts as up.
// Orca: Emboss.cpp::suggest_up
pub fn up(normal: DVec3) -> DVec3 {
    let up = if normal.z.abs() > UP_LIMIT { DVec3::Y } else { DVec3::Z };
    normal.cross(up).cross(normal).normalize_or(DVec3::Y)
}

/// Upright on a surface.
// Orca: Emboss.cpp::create_transformation_onto_surface
pub fn on_surface(at: &SurfacePoint) -> DAffine3 {
    let up = up(at.normal);
    let linear = DMat3::from_cols(up.cross(at.normal), up, at.normal);
    DAffine3 { matrix3: linear, translation: at.point }
}

/// How far the drawing is turned from upright, in radians, counter-clockwise as seen from the front.
// Orca: Emboss.cpp::calc_up. The sign is that of `turned`, also for mirrored placements.
pub fn angle(placement: &DAffine3) -> f64 {
    let normal = front(placement);
    let actual = placement.matrix3.y_axis.normalize_or(DVec3::Y);
    let upright = up(normal);
    let angle = upright.cross(actual).dot(normal).atan2(upright.dot(actual));
    if placement.is_mirrored() { -angle } else { angle }
}

/// Turns the drawing about its own Z axis, by radians.
pub fn turned(placement: &DAffine3, angle: f64) -> DAffine3 {
    *placement * DAffine3::from_rotation_z(angle)
}

/// Moves the drawing out of the surface by a distance in mm of the object.
pub fn raised(placement: &DAffine3, distance: f64) -> DAffine3 {
    let mut moved = *placement;
    moved.translation += front(placement) * distance;
    moved
}

/// Moves a drawing to another point, turns it to face `towards`, and keeps its angle to upright.
///
/// Call it with the placement from the start of a drag every time, or rounding adds up. If the drawing floated above the
/// surface, [`raised`] by the [`distance`] from the start brings it back there.
// Orca: SurfaceDrag.cpp::get_volume_transformation
pub fn moved(from: &DAffine3, to: &SurfacePoint) -> DAffine3 {
    let Some(normal) = to.normal.try_normalize() else { return *from };
    let mut linear = from.matrix3;
    // A drawing leaning over after uneven scaling is put straight.
    let straight = linear.x_axis.cross(linear.y_axis).normalize_or(DVec3::Z);
    linear.z_axis = straight * linear.z_axis.dot(straight);
    let kept = angle(from);
    let face = DQuat::from_rotation_arc(linear.z_axis.normalize_or(DVec3::Z), normal);
    let placed = DAffine3 { matrix3: DMat3::from_quat(face) * linear, translation: to.point };
    // Then turn about the normal, in the space around the drawing, so that uneven scales do not matter.
    let wrong = kept - angle(&placed);
    let about = if placed.is_mirrored() { -wrong } else { wrong };
    let mut turned = placed;
    turned.matrix3 = DMat3::from_axis_angle(normal, about) * placed.matrix3;
    turned
}

/// Turns the drawing about its origin so that its front faces the viewer. `towards` points from the drawing to the camera.
// Orca: SurfaceDrag.cpp::face_selected_volume_to_camera
pub fn facing(placement: &DAffine3, towards: DVec3) -> DAffine3 {
    moved(placement, &SurfacePoint { point: placement.translation, normal: towards })
}

/// Swaps left and right of the drawing, or top and bottom.
pub fn mirrored(placement: &DAffine3, vertically: bool) -> DAffine3 {
    let flip = if vertically { DVec3::new(1.0, -1.0, 1.0) } else { DVec3::new(-1.0, 1.0, 1.0) };
    *placement * DAffine3::from_scale(flip)
}

/// How far the drawing is above the surface, or if negative below it, in mm. `None` if there is no surface within reach:
/// twice the depth or 3 mm.
// Orca: SurfaceDrag.cpp::calc_distance
pub fn distance(surface: &Surface, placement: &DAffine3, depth: f64) -> Option<f64> {
    let (origin, front) = (placement.translation, front(placement));
    let below = surface.hit(origin, -front).map(|hit| origin.distance(hit.point));
    let above = surface.hit(origin, front).map(|hit| -origin.distance(hit.point));
    let nearest = below.into_iter().chain(above).min_by(|a, b| a.abs().total_cmp(&b.abs()))?;
    (nearest.abs() <= (2.0 * depth).max(10f64.sqrt())).then_some(if nearest.abs() < 0.01 {
        0.0
    } else {
        nearest
    })
}

/// Puts a drawing that lost the surface, for instance after a change of the model, back on it: straight along its Z axis if
/// possible, or else to the nearest point.
// Orca: SurfaceDrag.cpp::calc_surface_offset
pub fn snapped(surface: &Surface, placement: &DAffine3) -> Option<DAffine3> {
    let (origin, front) = (placement.translation, front(placement));
    let hits = [surface.hit(origin, -front), surface.hit(origin, front)];
    let straight = hits
        .into_iter()
        .flatten()
        .min_by(|a, b| a.point.distance(origin).total_cmp(&b.point.distance(origin)));
    let point = straight.or_else(|| surface.nearest(origin))?.point;
    Some(DAffine3 { translation: point, ..*placement })
}

/// The direction out of the surface.
fn front(placement: &DAffine3) -> DVec3 {
    placement.matrix3.z_axis.normalize_or(DVec3::Z)
}
