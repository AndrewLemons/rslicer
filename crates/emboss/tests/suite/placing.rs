use crate::common;

use common::*;
use rslicer_emboss::{SurfacePoint, place};
use rslicer_geometry::TransformExt;
use rslicer_geometry::glam::{DAffine3, DVec3};
use rslicer_mesh::shapes;

fn point(normal: DVec3) -> SurfacePoint {
    SurfacePoint { point: DVec3::new(1.0, 2.0, 3.0), normal: normal.normalize() }
}

const NORMALS: [DVec3; 6] =
    [DVec3::X, DVec3::NEG_Y, DVec3::Z, DVec3::NEG_Z, DVec3::new(1.0, 2.0, 0.5), DVec3::new(0.1, -0.1, -3.0)];

fn assert_same(a: &DAffine3, b: &DAffine3) {
    assert!(a.abs_diff_eq(*b, 1e-9), "{a:?} {b:?}");
}

#[test]
fn stands_upright_on_any_surface() {
    for normal in NORMALS {
        let at = place::on_surface(&point(normal));
        assert!((at.matrix3.determinant() - 1.0).abs() < 1e-9);
        assert!((at.matrix3.z_axis - normal.normalize()).length() < 1e-9);
        assert!(place::angle(&at).abs() < 1e-9);
        let up = at.matrix3.y_axis;
        assert!(if normal.normalize().z.abs() > 0.9 { up.y > 0.0 } else { up.z > 0.0 });
        for angle in [-2.0, 0.5, 3.0] {
            assert!((place::angle(&place::turned(&at, angle)) - angle).abs() < 1e-9);
            let mirrored = place::mirrored(&at, false);
            assert!((place::angle(&place::turned(&mirrored, angle)) - angle).abs() < 1e-9);
        }
        assert!(
            (place::raised(&at, 2.0).translation - at.translation - 2.0 * normal.normalize()).length() < 1e-9
        );
    }
}

#[test]
fn dragging_keeps_angle_size_and_mirroring() {
    let scale = DAffine3::from_scale(DVec3::new(2.0, 0.5, 3.0));
    for from in NORMALS {
        let upright = place::turned(&place::on_surface(&point(from)), 0.7);
        for start in [
            upright,
            upright * scale,
            place::mirrored(&upright, false),
            place::mirrored(&(upright * scale), true),
        ] {
            // Dragging nowhere changes nothing.
            let still = SurfacePoint { point: start.translation, normal: from.normalize() };
            assert_same(&place::moved(&start, &still), &start);
            for to in NORMALS {
                let there = SurfacePoint { point: DVec3::new(-4.0, 0.0, 9.0), normal: to.normalize() };
                let moved = place::moved(&start, &there);
                assert_eq!(moved.translation, there.point);
                assert!((moved.matrix3.z_axis.normalize() - there.normal).length() < 1e-9);
                assert!((place::angle(&moved) - place::angle(&start)).abs() < 1e-9);
                assert_eq!(moved.is_mirrored(), start.is_mirrored());
                for (a, b) in [
                    (moved.matrix3.x_axis, start.matrix3.x_axis),
                    (moved.matrix3.y_axis, start.matrix3.y_axis),
                    (moved.matrix3.z_axis, start.matrix3.z_axis),
                ] {
                    assert!((a.length() - b.length()).abs() < 1e-9);
                }
                assert_same(&place::moved(&moved, &still), &start);
            }
        }
    }
}

#[test]
fn measures_and_restores_the_distance() {
    let block = surface(shapes::cuboid(20.0, 20.0, 10.0));
    let top = place::on_surface(&block.hit(DVec3::new(10.0, 10.0, 30.0), DVec3::NEG_Z).unwrap());
    assert_eq!(place::distance(&block, &top, 1.0), Some(0.0));
    for distance in [1.5, -0.5] {
        let measured = place::distance(&block, &place::raised(&top, distance), 1.0).unwrap();
        assert!((measured - distance).abs() < 1e-9);
    }
    let far = place::raised(&top, 8.0);
    assert_eq!(place::distance(&block, &far, 1.0), None);
    assert!(place::distance(&block, &far, 5.0).is_some());
    assert_same(&place::snapped(&block, &far).unwrap(), &top);
    // Beside the block the nearest point has to do.
    let mut beside = top;
    beside.translation = DVec3::new(25.0, 10.0, 12.0);
    let back = place::snapped(&block, &beside).unwrap();
    assert!((back.translation - DVec3::new(20.0, 10.0, 10.0)).length() < 1e-6);
    let view = place::facing(&top, DVec3::NEG_Y);
    assert!((view.matrix3.z_axis - DVec3::NEG_Y).length() < 1e-9 && view.translation == top.translation);
}
