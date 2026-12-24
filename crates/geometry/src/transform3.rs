use glam::{DAffine3, DMat3, DVec3, EulerRot};

/// An affine transform taken apart: first `stretch`, then `rotation`, then `translation`.
///
/// Edit a field and [`Decomposed::compose`] to change one aspect and keep the others.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Decomposed {
    pub translation: DVec3,
    /// A proper rotation.
    pub rotation: DMat3,
    /// Diagonal for plain scaling, with a negative entry for a mirrored axis. Other entries are skew.
    pub stretch: DMat3,
}

pub trait TransformExt {
    /// Assembles mirror, scale, rotation about x, then y, then z, and translation, applied in that order.
    // Orca: Geometry.cpp::assemble_transform
    fn assemble(translation: DVec3, euler: DVec3, scale: DVec3, mirror: DVec3) -> Self;
    /// Splits into translation, rotation and stretch. A singular transform keeps everything in the stretch.
    fn decompose(&self) -> Decomposed;
    /// Whether the transform turns the inside of a mesh out.
    fn is_mirrored(&self) -> bool;
}

impl TransformExt for DAffine3 {
    fn assemble(translation: DVec3, euler: DVec3, scale: DVec3, mirror: DVec3) -> Self {
        Decomposed {
            translation,
            rotation: rotation_from_euler(euler),
            stretch: DMat3::from_diagonal(scale * mirror),
        }
        .compose()
    }

    // Orca: Geometry.cpp::extract_rotation_scale
    fn decompose(&self) -> Decomposed {
        let translation = self.translation;
        let linear = self.matrix3;
        if !self.is_mirrored() {
            let rotation = nearest_rotation(linear).unwrap_or(DMat3::IDENTITY);
            return Decomposed { translation, rotation, stretch: symmetric(rotation.transpose() * linear) };
        }
        // The mirror can go on any axis. Take the one that leaves the least rotation; the margin prefers x on ties.
        let mut best: Option<(f64, DMat3, DMat3)> = None;
        for axis in 0..3 {
            let mut flip = DVec3::ONE;
            flip[axis] = -1.0;
            let flip = DMat3::from_diagonal(flip);
            let flipped = linear * flip;
            let Some(rotation) = nearest_rotation(flipped) else { continue };
            let trace = rotation.x_axis.x + rotation.y_axis.y + rotation.z_axis.z;
            if best.is_none_or(|(t, ..)| trace > t + 1e-4) {
                best = Some((trace, rotation, symmetric(rotation.transpose() * flipped) * flip));
            }
        }
        let (_, rotation, stretch) = best.unwrap_or((0.0, DMat3::IDENTITY, linear));
        Decomposed { translation, rotation, stretch }
    }

    fn is_mirrored(&self) -> bool {
        self.matrix3.determinant() < 0.0
    }
}

impl Decomposed {
    pub fn compose(&self) -> DAffine3 {
        DAffine3 { matrix3: self.rotation * self.stretch, translation: self.translation }
    }

    /// Rotation about x, then y, then z, in radians.
    pub fn euler(&self) -> DVec3 {
        euler_angles(self.rotation)
    }

    /// Scale factors without the mirror.
    pub fn scale(&self) -> DVec3 {
        self.signed_scale().abs()
    }

    /// 1 or -1 per axis.
    pub fn mirror(&self) -> DVec3 {
        self.signed_scale().signum()
    }

    pub fn set_scale(&mut self, scale: DVec3) {
        self.stretch = DMat3::from_diagonal(scale * self.mirror());
    }

    fn signed_scale(&self) -> DVec3 {
        DVec3::new(self.stretch.x_axis.x, self.stretch.y_axis.y, self.stretch.z_axis.z)
    }

    /// Whether axes that were perpendicular no longer are.
    pub fn has_skew(&self) -> bool {
        let off_diagonal = self.stretch - DMat3::from_diagonal(self.signed_scale());
        let size = self.signed_scale().abs().max_element();
        off_diagonal.to_cols_array().iter().any(|v| v.abs() > 1e-9 * size)
    }

    /// Replaces scale and skew by a uniform scale of the same volume.
    // Orca: Geometry.cpp::Transformation::reset_skew
    pub fn remove_skew(&mut self) {
        let volume = self.stretch.determinant().abs();
        self.stretch = DMat3::from_diagonal(volume.cbrt() * self.mirror());
    }
}

/// The matrix that rotates about x, then y, then z.
pub fn rotation_from_euler(angles: DVec3) -> DMat3 {
    DMat3::from_euler(EulerRot::ZYX, angles.z, angles.y, angles.x)
}

/// Inverse of [`rotation_from_euler`].
// Orca: Geometry.cpp::extract_euler_angles
pub fn euler_angles(rotation: DMat3) -> DVec3 {
    let (z, y, x) = rotation.to_euler(EulerRot::ZYX);
    DVec3::new(x, y, z)
}

fn symmetric(m: DMat3) -> DMat3 {
    (m + m.transpose()) * 0.5
}

/// The rotation factor of the polar decomposition, by Newton's iteration. `None` when the matrix is singular.
fn nearest_rotation(m: DMat3) -> Option<DMat3> {
    let determinant = m.determinant();
    let size = m.to_cols_array().iter().fold(0.0f64, |s, v| s.max(v.abs()));
    if !determinant.is_finite() || determinant.abs() <= 1e-14 * size.powi(3) {
        return None;
    }
    let mut r = m * determinant.abs().cbrt().recip();
    // Converges quadratically; badly stretched matrices halve their error per step first.
    for _ in 0..60 {
        let next = (r + r.inverse().transpose()) * 0.5;
        let change = (next - r).to_cols_array().iter().fold(0.0f64, |s, v| s.max(v.abs()));
        r = next;
        if change < 1e-15 {
            break;
        }
    }
    Some(r)
}

#[cfg(test)]
mod tests {
    use std::f64::consts::{FRAC_PI_2, FRAC_PI_4};

    use super::*;

    fn close(a: DMat3, b: DMat3) -> bool {
        a.abs_diff_eq(b, 1e-9)
    }

    // Orca: test_geometry.cpp Transformation cases.
    #[test]
    fn round_trips_parts() {
        let translation = DVec3::new(10.0, -20.0, 5.0);
        for euler in [DVec3::ZERO, DVec3::new(0.3, -0.7, 2.5), DVec3::new(-1.0, 1.2, -0.4)] {
            for scale in [DVec3::ONE, DVec3::new(2.0, 0.5, 30.0)] {
                let m = DAffine3::assemble(translation, euler, scale, DVec3::ONE);
                let d = m.decompose();
                assert!(d.euler().abs_diff_eq(euler, 1e-9), "{} {euler}", d.euler());
                assert!(d.scale().abs_diff_eq(scale, 1e-9));
                assert_eq!((d.mirror(), d.has_skew()), (DVec3::ONE, false));
                assert!(d.compose().abs_diff_eq(m, 1e-9));
            }
        }
    }

    #[test]
    fn mirror_goes_on_the_axis_with_least_rotation() {
        for axis in 0..3 {
            let mut mirror = DVec3::ONE;
            mirror[axis] = -1.0;
            let m =
                DAffine3::assemble(DVec3::ZERO, DVec3::new(0.0, 0.0, 0.2), DVec3::new(1.0, 2.0, 3.0), mirror);
            let d = m.decompose();
            assert!(m.is_mirrored());
            assert_eq!(d.mirror(), mirror);
            assert!(close(d.rotation, rotation_from_euler(DVec3::new(0.0, 0.0, 0.2))));
            assert!(d.compose().abs_diff_eq(m, 1e-9));
        }
    }

    #[test]
    fn skew_is_detected_and_removed() {
        let scaled = DAffine3::from_scale(DVec3::new(3.0, 1.0, 1.0));
        let m = scaled * DAffine3::from_rotation_z(FRAC_PI_4);
        let mut d = m.decompose();
        assert!(d.has_skew());
        assert!(d.compose().abs_diff_eq(m, 1e-9));
        d.remove_skew();
        assert!(!d.compose().decompose().has_skew());
        assert!((d.compose().matrix3.determinant() - 3.0).abs() < 1e-9);
    }

    #[test]
    fn extreme_input() {
        let flat = DAffine3::from_scale(DVec3::new(1.0, 1.0, 0.0));
        assert_eq!(flat.decompose().rotation, DMat3::IDENTITY);
        assert!(flat.decompose().compose().abs_diff_eq(flat, 1e-12));
        let lopsided =
            DAffine3::from_rotation_x(FRAC_PI_2) * DAffine3::from_scale(DVec3::new(1e3, 1e-3, 1.0));
        assert!(lopsided.decompose().scale().abs_diff_eq(DVec3::new(1e3, 1e-3, 1.0), 1e-9));
    }
}
