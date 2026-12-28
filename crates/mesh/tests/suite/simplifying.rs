//! Ported from the reference's test_indexed_triangle_set.cpp, plus invariants.

use std::sync::atomic::{AtomicUsize, Ordering};

use crate::common;

use common::assert_near;
use rslicer_geometry::TriangleTree;
use rslicer_geometry::glam::{DVec3, Vec3};
use rslicer_mesh::*;

/// Largest and average distance of the vertices and triangle centers of `to` from the surface of `from`.
fn distances(from: &Mesh, to: &Mesh) -> (f64, f64) {
    let tree = TriangleTree::new(from.view());
    let centers = (0..to.triangles().len()).map(|t| to.corners(t).iter().sum::<Vec3>() / 3.0);
    let points: Vec<DVec3> = to.vertices().iter().copied().chain(centers).map(Vec3::as_dvec3).collect();
    let far = points.iter().map(|&p| tree.nearest(from.view(), p).unwrap().distance);
    let (max, sum) = far.fold((0f64, 0.0), |(max, sum), d| (max.max(d), sum + d));
    (max, sum / points.len() as f64)
}

fn to_count(mesh: &Mesh, triangles: usize) -> Mesh {
    simplify(mesh, Simplify { triangles, ..Default::default() }, Monitor::NONE).unwrap().0
}

#[test]
fn collapses_the_best_edge() {
    let vertices = [[-1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.9, 0.1, -0.1]];
    let mesh = Mesh::new(
        vertices.map(Vec3::from_array).to_vec(),
        vec![[1, 0, 3], [2, 1, 3], [0, 2, 3], [0, 1, 4], [1, 2, 4], [2, 0, 4]],
    )
    .unwrap();
    let out = to_count(&mesh, 5);
    assert_eq!((out.triangles().len(), out.vertices().len()), (4, 4));
    assert_eq!(out.triangles()[..3], mesh.triangles()[..3]);
    for i in [0, 1, 3] {
        assert!(out.vertices()[i].distance(mesh.vertices()[i]) < 1e-6);
    }
    let (new, moved, gone) = (out.vertices()[2], mesh.vertices()[2], mesh.vertices()[4]);
    for i in 0..3 {
        assert!(new[i] > moved[i].min(gone[i]) && new[i] < moved[i].max(gone[i]));
    }
    for (max, average) in [distances(&out, &mesh), distances(&mesh, &out)] {
        assert!(max < 0.75 && average < 0.014);
    }
}

#[test]
fn stays_closed_and_close() {
    for mesh in [shapes::sphere(10.0, 100), shapes::torus(10.0, 3.0, 96, 48)] {
        let out = to_count(&mesh, mesh.triangles().len() / 20);
        assert!(Topology::new(&out).is_manifold());
        assert!(out.triangles().len() <= mesh.triangles().len() / 20);
        assert_near(out.volume(), mesh.volume(), 0.02 * mesh.volume());
        assert!(distances(&mesh, &out).0 < 0.4);
    }
}

#[test]
fn flat_faces_cost_nothing() {
    let mut fine = shapes::cuboid(10.0, 10.0, 10.0);
    for z in 1..10 {
        for normal in [DVec3::X, DVec3::Y, DVec3::Z] {
            let parts = cut(&fine, Plane { normal, offset: z as f64 });
            fine = parts.upper.mesh;
            let _ = parts.lower;
            fine = boolean(BooleanOp::Union, &fine, &parts.lower.mesh, Monitor::NONE).unwrap();
        }
    }
    let limits = Simplify { max_error: 1e-6, ..Default::default() };
    let sphere = shapes::sphere(10.0, 40);
    let (out, error) = simplify(&sphere, limits, Monitor::NONE).unwrap();
    assert!(error <= 1e-6 && distances(&sphere, &out).0 < 1e-3);
    let (out, _) = simplify(&fine, limits, Monitor::NONE).unwrap();
    assert_near(out.volume(), 1000.0, 1e-3);
}

#[test]
fn never_vanishes() {
    let out = to_count(&shapes::cuboid(1.0, 2.0, 3.0), 0);
    assert!(!out.is_empty() && Topology::new(&out).is_manifold());
    let sheet = shapes::disc(5.0, 30);
    assert_eq!(to_count(&sheet, 0).triangles().len(), sheet.triangles().len());
}

#[test]
fn short_edges_and_samples_are_repeatable() {
    let sphere = shapes::sphere(10.0, 200);
    let small = collapse_short_edges(&sphere, 4000, Monitor::NONE).unwrap();
    assert!(small.triangles().len() <= 4000);
    assert_eq!(small, collapse_short_edges(&sphere, 4000, Monitor::NONE).unwrap());
    assert!(distances(&sphere, &small).0 < 0.5);
    let samples = sample_surface(&sphere, 20_000);
    let octant = samples.positions.iter().filter(|p| p.cmpgt(Vec3::ZERO).all()).count();
    assert!((2300..2700).contains(&octant), "{octant}");
    assert!(samples.positions.iter().all(|p| (p.length() - 10.0).abs() < 0.02));
}

#[test]
fn collapsing_can_be_canceled_at_any_time() {
    let sphere = shapes::sphere(10.0, 200);
    let asked = AtomicUsize::new(0);
    let count = {
        let canceled = || asked.fetch_add(1, Ordering::Relaxed) == usize::MAX;
        let monitor = Monitor { canceled: Some(&canceled), progress: None };
        collapse_short_edges(&sphere, 4000, monitor).unwrap();
        asked.swap(0, Ordering::Relaxed)
    };
    assert!(count > 3, "{count}");
    for last in 0..count {
        let canceled = || asked.fetch_add(1, Ordering::Relaxed) >= last;
        let monitor = Monitor { canceled: Some(&canceled), progress: None };
        assert!(matches!(collapse_short_edges(&sphere, 4000, monitor), Err(MeshError::Canceled)));
        assert_eq!(asked.swap(0, Ordering::Relaxed), last + 1, "goes on after it was canceled");
    }
}

#[test]
#[ignore = "needs the reference's models"]
fn reduces_the_reference_models() {
    let legs = common::model("frog_legs.obj");
    let out = to_count(&legs, legs.triangles().len() / 20);
    assert!(out.triangles().len() <= legs.triangles().len() / 20);
    assert_near(out.volume(), legs.volume(), 36.0);
    for (max, average) in [distances(&legs, &out), distances(&out, &legs)] {
        println!("largest distance {max}, average {average}");
        assert!(max < 0.4 && average < 0.043);
    }
    let out = to_count(&common::model("simplification.obj"), 0);
    assert!(out.triangles().iter().all(|&[a, b, c]| a != b && b != c && c != a));
}
