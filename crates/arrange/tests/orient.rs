use std::f64::consts::PI;
use std::sync::atomic::{AtomicBool, Ordering};

use rslicer_arrange::orient::{OrientOptions, Oriented, Prefer, orient};
use rslicer_arrange::{Cancelled, Monitor};
use rslicer_geometry::glam::{DAffine3, DQuat, DVec2, DVec3, EulerRot, Vec3};
use rslicer_mesh::Mesh;

/// Extrudes an outline in XZ (counterclockwise, star-shaped about its first corner) along Y.
fn prism(outline: &[(f32, f32)], depth: f32) -> Mesh {
    let n = outline.len();
    let at = |i: usize, y: f32| Vec3::new(outline[i % n].0, y, outline[i % n].1);
    let mut soup = Vec::new();
    for i in 0..n {
        soup.push([at(i, 0.0), at(i + 1, depth), at(i + 1, 0.0)]);
        soup.push([at(i, 0.0), at(i, depth), at(i + 1, depth)]);
    }
    for i in 1..n - 1 {
        soup.push([at(0, 0.0), at(i + 1, 0.0), at(i, 0.0)]);
        soup.push([at(0, depth), at(i, depth), at(i + 1, depth)]);
    }
    Mesh::from_soup(&soup).unwrap()
}

/// A leaning wall: the outline grows sideways with height, by more than the support angle allows.
fn leaning() -> Mesh {
    prism(&[(0.0, 0.0), (10.0, 0.0), (50.0, 20.0), (40.0, 20.0)], 10.0)
}

/// A plate on a foot, like a mushroom.
fn mushroom() -> Mesh {
    let foot = [(12.0, 10.0), (12.0, 0.0), (18.0, 0.0), (18.0, 10.0)];
    let plate = [(30.0, 10.0), (30.0, 14.0), (0.0, 14.0), (0.0, 10.0)];
    prism(&[foot, plate].concat(), 30.0)
}

fn turn(mesh: &Mesh, by: DQuat) -> Mesh {
    mesh.transformed(&DAffine3::from_quat(by)).unwrap()
}

fn run(mesh: &Mesh, options: &OrientOptions) -> Oriented {
    orient(mesh, None, options, Monitor::NONE).unwrap()
}

/// The direction of the mesh that ends up on top.
fn up(oriented: &Oriented) -> DVec3 {
    oriented.rotation.inverse() * DVec3::Z
}

#[test]
fn good_orientations_stay() {
    let cube = prism(&[(0.0, 0.0), (20.0, 0.0), (20.0, 20.0), (0.0, 20.0)], 20.0);
    for prefer in [Prefer::LeastArea, Prefer::LeastVolume] {
        let options = OrientOptions { prefer, ..Default::default() };
        let result = run(&cube, &options);
        assert_eq!(result.rotation, DQuat::IDENTITY);
        assert_eq!(result.rating, result.before);
        assert_eq!(result.rating.overhang, 0.0);
    }
}

#[test]
fn a_mushroom_is_turned_over() {
    let result = run(&mushroom(), &OrientOptions::default());
    assert!(result.before.overhang > 0.0);
    assert_eq!(result.rating.overhang, 0.0);
    assert!(up(&result).z < 0.5, "{:?}", up(&result));
}

#[test]
fn any_start_ends_equally_well() {
    for (m, mesh) in [mushroom(), leaning()].iter().enumerate() {
        let best = run(mesh, &OrientOptions::default()).rating.cost;
        for i in 0..20 {
            let a = f64::from(i);
            let start = turn(mesh, DQuat::from_euler(EulerRot::XYZ, a * 0.7, a * 1.3, a * 2.1));
            let result = run(&start, &OrientOptions::default());
            assert!(
                (result.rating.cost - best).abs() < best * 0.02,
                "{m} {i}: {} {best}",
                result.rating.cost
            );
            // The rotation does what the rating says: the turned mesh rates the same as it lies.
            let again = run(&turn(&start, result.rotation), &OrientOptions::default());
            assert!((again.before.cost - result.rating.cost).abs() < best * 0.02);
        }
    }
}

#[test]
fn important_faces_avoid_support() {
    let mesh = leaning();
    let marked: Vec<bool> =
        (0..mesh.triangles().len()).map(|t| mesh.area_vector(t).normalize().z < -0.5).collect();
    let options = OrientOptions { support_angle: 60.0, ..Default::default() };
    let plain = orient(&mesh, None, &options, Monitor::NONE).unwrap();
    let careful = orient(&mesh, Some(&marked), &options, Monitor::NONE).unwrap();
    assert!(careful.before.overhang > plain.before.overhang * 3.9);
}

#[test]
fn overhangs_face_the_air() {
    // Overhangs of 45 degrees that stay whichever end is down.
    let mesh = prism(&[(0.0, 0.0), (40.0, 0.0), (50.0, 10.0), (10.0, 10.0)], 40.0);
    for angle in [0.0, 0.5, PI / 2.0, PI, -2.0] {
        let air = DVec2::from_angle(angle);
        let options = OrientOptions { cooling: Some(air), ..Default::default() };
        let rotation = run(&mesh, &options).rotation;
        let turned = turn(&mesh, rotation);
        let hang: DVec2 = (0..turned.triangles().len())
            .map(|t| turned.area_vector(t))
            .filter(|v| (-0.97..-0.6427).contains(&v.normalize().z))
            .map(|v| v.truncate())
            .sum();
        assert!(hang.length() > 1.0);
        assert!(hang.normalize().dot(air) > 0.999, "{angle}: {hang}");
    }
}

#[test]
fn threads_do_not_matter() {
    let mesh = turn(&mushroom(), DQuat::from_rotation_x(0.4));
    let on = |threads| {
        let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap();
        pool.install(|| run(&mesh, &OrientOptions::default()))
    };
    assert_eq!(on(1), on(8));
}

#[test]
fn degenerate_meshes_are_left_alone() {
    let flat = Mesh::from_soup(&[[Vec3::ZERO, Vec3::X * 10.0, Vec3::Y * 10.0]]);
    for mesh in [Some(Mesh::default()), flat.ok()].into_iter().flatten() {
        let result = run(&mesh, &OrientOptions::default());
        assert!(result.rotation.is_finite() && result.rating.cost.is_finite());
    }
}

#[test]
fn reports_progress_and_stops() {
    let done = AtomicBool::new(false);
    let progress = |f: f32| {
        if f >= 1.0 {
            done.store(true, Ordering::Relaxed);
        }
    };
    let monitor = Monitor { progress: Some(&progress), ..Monitor::NONE };
    orient(&mushroom(), None, &OrientOptions::default(), monitor).unwrap();
    assert!(done.load(Ordering::Relaxed));
    let cancelled = || true;
    let monitor = Monitor { cancelled: Some(&cancelled), ..Monitor::NONE };
    assert_eq!(orient(&mushroom(), None, &OrientOptions::default(), monitor), Err(Cancelled));
}
