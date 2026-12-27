use crate::common;

use std::f64::consts::PI;
use std::sync::Arc;

use common::*;
use rslicer_emboss::{
    Emboss, EmbossError, Relief, SURFACE_OVERLAP, Surface, TextStyle, emboss, lay_out, place,
};
use rslicer_geometry::glam::{DAffine3, DMat3, DVec3};
use rslicer_mesh::{Mesh, MeshError, Monitor, shapes};

const RAISED: Emboss =
    Emboss { depth: 1.0, relief: Relief::Raised, on_surface: true, per_glyph: false, distance: 0.0 };

/// Thickening along Z keeps the volume whatever the slope.
fn assert_covers(mesh: &Mesh, area: f64, depth: f64) {
    assert_closed(mesh);
    let expected = area * (depth + SURFACE_OVERLAP);
    assert!((mesh.volume() - expected).abs() < 1e-3 * expected, "{} instead of {expected}", mesh.volume());
}

#[test]
fn flat_text_is_a_closed_prism() {
    let text = lay_out(&font(), "Bagel &\n8%", &TextStyle::default(), 0.01).unwrap().drawing;
    for relief in [Relief::Raised, Relief::Sunk] {
        let how = Emboss { depth: 2.0, relief, on_surface: false, ..RAISED };
        let mesh = emboss(&text, &how, None, Monitor::NONE).unwrap();
        assert_closed(&mesh);
        assert!((mesh.volume() - 2.0 * mm2(&text.merged())).abs() < 1e-2);
        let (low, high) = (mesh.bounds().min.z, mesh.bounds().max.z);
        let expected = if relief == Relief::Raised { [-0.015, 1.985] } else { [-1.985, 0.015] };
        assert!((low - expected[0]).abs() < 1e-5 && (high - expected[1]).abs() < 1e-5, "{low} {high}");
    }
}

#[test]
fn projects_onto_a_flat_top() {
    let block = surface(shapes::cuboid(40.0, 40.0, 10.0));
    let bounds = block.hit(DVec3::new(20.0, 20.0, 50.0), -DVec3::Z).unwrap();
    assert!((bounds.point.z - 10.0).abs() < 1e-9 && bounds.normal == DVec3::Z);
    let text =
        lay_out(&font(), "Rslicer", &TextStyle { size: 8.0, ..TextStyle::default() }, 0.01).unwrap().drawing;
    let placement = DAffine3::from_translation(DVec3::new(20.0, 20.0, 9.0));
    let mesh = emboss(&text, &RAISED, Some((&block, &placement)), Monitor::NONE).unwrap();
    assert_covers(&mesh, mm2(&text.merged()), 1.0);
    // The surface is 1 mm above the origin of the text.
    assert!((mesh.bounds().min.z - 0.985).abs() < 1e-5 && (mesh.bounds().max.z - 2.0).abs() < 1e-5);
    let sunk = Emboss { relief: Relief::Sunk, ..RAISED };
    let mesh = emboss(&text, &sunk, Some((&block, &placement)), Monitor::NONE).unwrap();
    assert_covers(&mesh, mm2(&text.merged()), 1.0);
    assert!(mesh.bounds().min.z.abs() < 1e-5 && (mesh.bounds().max.z - 1.015).abs() < 1e-5);
}

#[test]
fn follows_curves_also_mirrored_and_scaled() {
    let ball = surface(shapes::sphere(20.0, 96));
    let text =
        lay_out(&font(), "Größe", &TextStyle { size: 7.0, ..TextStyle::default() }, 0.01).unwrap().drawing;
    let area = mm2(&text.merged());
    let at = ball.hit(DVec3::new(50.0, 10.0, 8.0), DVec3::new(-5.0, -1.0, -0.6)).unwrap();
    let upright = place::on_surface(&at);
    for placement in [
        upright,
        place::mirrored(&upright, false),
        place::mirrored(&upright, true),
        place::turned(&upright, 1.0),
        upright * DAffine3::from_scale(DVec3::new(0.7, 1.4, 2.0)),
    ] {
        let mesh = emboss(&text, &RAISED, Some((&ball, &placement)), Monitor::NONE).unwrap();
        assert_covers(&mesh, area, 1.0);
        // The front is the surface moved along the text.
        let out = placement.matrix3.z_axis.normalize();
        for v in mesh.vertices() {
            let p = placement.transform_point3(v.as_dvec3());
            let depth = placement.matrix3.z_axis.length();
            let on = [1.0, -SURFACE_OVERLAP].map(|d| ((p - out * d * depth).length() - 20.0).abs());
            assert!(on[0].min(on[1]) < 0.05, "{on:?}");
        }
    }
}

#[test]
fn takes_the_near_layer_and_falls_to_the_next() {
    // A table with a shelf over its right half.
    let table = Arc::new(shapes::cuboid(40.0, 40.0, 5.0));
    let shelf = Arc::new(shapes::cuboid(20.0, 40.0, 2.0));
    let parts =
        [(table, DAffine3::IDENTITY), (shelf, DAffine3::from_translation(DVec3::new(20.0, 0.0, 15.0)))];
    let model = Surface::new(parts, Monitor::NONE).unwrap();
    let shape = drawing(&[&square(0.0, 0.0, 5.0)]);
    let on = |x: f64, z: f64| {
        let placement = DAffine3::from_translation(DVec3::new(x, 20.0, z));
        emboss(&shape, &RAISED, Some((&model, &placement)), Monitor::NONE).unwrap()
    };
    let height =
        |mesh: &Mesh, z: f64| (f64::from(mesh.bounds().min.z) + z, f64::from(mesh.bounds().max.z) + z);
    // Wholly under the shelf, and wholly on it.
    for (z, top) in [(6.0, 5.0), (16.0, 17.0)] {
        let mesh = on(30.0, z);
        assert_covers(&mesh, 100.0, 1.0);
        let (low, high) = height(&mesh, z);
        assert!((low - top + SURFACE_OVERLAP).abs() < 1e-4 && (high - top - 1.0).abs() < 1e-4);
    }
    // Over the edge: half on the shelf, half on the table.
    let mesh = on(20.0, 17.0);
    assert_covers(&mesh, 100.0, 1.0);
    let (low, high) = height(&mesh, 17.0);
    assert!((low - 4.985).abs() < 1e-4 && (high - 18.0).abs() < 1e-4, "{low} {high}");
    // Over the edge of the table only what lies on it.
    assert_covers(&on(0.0, 5.0), 50.0, 1.0);
    let beside = DAffine3::from_translation(DVec3::new(-20.0, 20.0, 5.0));
    let error = emboss(&shape, &RAISED, Some((&model, &beside)), Monitor::NONE).unwrap_err();
    assert!(matches!(error, EmbossError::BesideSurface));
}

#[test]
fn ignores_faces_inside_other_parts() {
    let block = Arc::new(shapes::cuboid(20.0, 20.0, 10.0));
    let inner = Arc::new(shapes::cuboid(10.0, 10.0, 10.0));
    let parts =
        [(block, DAffine3::IDENTITY), (inner, DAffine3::from_translation(DVec3::new(5.0, 5.0, -5.0)))];
    let model = Surface::new(parts, Monitor::NONE).unwrap();
    // The text is right at the hidden top of the inner part.
    let placement = DAffine3::from_translation(DVec3::new(10.0, 10.0, 5.0));
    let mesh =
        emboss(&drawing(&[&square(0.0, 0.0, 2.0)]), &RAISED, Some((&model, &placement)), Monitor::NONE)
            .unwrap();
    assert!((mesh.bounds().max.z - 6.0).abs() < 1e-4);
}

#[test]
fn letters_walk_around_a_cylinder() {
    let radius = 15.0;
    let post = surface(shapes::cylinder(radius, 40.0, 180));
    let text = lay_out(
        &font(),
        "Around the post\nand below",
        &TextStyle { size: 6.0, ..TextStyle::default() },
        0.01,
    )
    .unwrap();
    let front = post.hit(DVec3::new(0.0, -50.0, 20.0), DVec3::Y).unwrap();
    let placement = place::on_surface(&front);
    for on_surface in [false, true] {
        let how = Emboss { per_glyph: true, on_surface, ..RAISED };
        let mesh = emboss(&text.drawing, &how, Some((&post, &placement)), Monitor::NONE).unwrap();
        let area = mm2(&text.drawing.merged());
        assert_closed(&mesh);
        let depth = if on_surface { 1.0 + SURFACE_OVERLAP } else { 1.0 };
        assert!((mesh.volume() - area * depth).abs() < 0.01 * area, "{} {area}", mesh.volume());
        let mut widest = 0.0f64;
        for v in mesh.vertices() {
            let p = placement.transform_point3(v.as_dvec3());
            let r = p.truncate().length();
            // A flat letter 5 mm wide leaves a circle by 0.2 mm in the middle.
            assert!(r > radius - 0.05 && r < radius + 1.4, "{r}");
            widest = widest.max(p.x.atan2(-p.y).abs());
        }
        // The line is longer than the post is wide.
        assert!(widest > 0.4 * PI, "{widest}");
    }
}

#[test]
fn letters_stay_flat_without_an_outline() {
    let post = surface(shapes::cylinder(5.0, 5.0, 32));
    let text = lay_out(&font(), "abc", &TextStyle::default(), 0.01).unwrap().drawing;
    let far = DAffine3::from_translation(DVec3::new(0.0, 100.0, 0.0));
    let how = Emboss { per_glyph: true, on_surface: false, ..RAISED };
    let letters = emboss(&text, &how, Some((&post, &far)), Monitor::NONE).unwrap();
    let whole = emboss(&text, &Emboss { per_glyph: false, ..how }, None, Monitor::NONE).unwrap();
    assert!((letters.volume() - whole.volume()).abs() < 1e-3);
    assert!((letters.bounds().max - whole.bounds().max).length() < 1e-3);
}

/// Shapes and triangles that share corners, edges and lines are the hard case for clipping.
#[test]
fn coinciding_edges_leave_no_gaps() {
    let mut random = 12345u64;
    let mut next = |n: u64| {
        random = random.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (random >> 33) % n
    };
    for round in 0..300 {
        let heights: Vec<f32> = (0..121).map(|_| next(4) as f32 * 0.5).collect();
        // Cells of 1 mm with corners on whole millimetres.
        let ground = terrain(5.0, 10, -3.0, |x, y| heights[((y + 5.0) * 11.0 + x + 5.0).round() as usize]);
        let model = surface(ground);
        let mut rings: Vec<Vec<(f64, f64)>> = Vec::new();
        for _ in 0..1 + next(4) {
            let mut corner = || (next(17) as f64 * 0.5 - 4.0, next(17) as f64 * 0.5 - 4.0);
            rings.push((0..3 + round % 4).map(|_| corner()).collect());
        }
        let rings: Vec<&[(f64, f64)]> = rings.iter().map(Vec::as_slice).collect();
        let mut shape = drawing(&rings);
        shape.pieces.iter_mut().for_each(|p| {
            p.area = {
                use rslicer_geometry::AreaOps;
                p.area.merged()
            }
        });
        if shape.is_empty() {
            continue;
        }
        let mesh = emboss(&shape, &RAISED, Some((&model, &DAffine3::IDENTITY)), Monitor::NONE).unwrap();
        assert_covers(&mesh, mm2(&shape.merged()), 1.0);
    }
}

#[test]
fn turns_down_impossible_requests() {
    let block = surface(shapes::cuboid(10.0, 10.0, 10.0));
    let shape = drawing(&[&square(0.0, 0.0, 1.0)]);
    let flat = DAffine3 { matrix3: DMat3::from_diagonal(DVec3::new(1.0, 1.0, 0.0)), ..DAffine3::IDENTITY };
    let run = |how: &Emboss, at: &DAffine3| emboss(&shape, how, Some((&block, at)), Monitor::NONE);
    assert!(matches!(run(&RAISED, &flat), Err(EmbossError::Placement)));
    for depth in [0.0, -1.0, f64::NAN] {
        assert!(matches!(run(&Emboss { depth, ..RAISED }, &DAffine3::IDENTITY), Err(EmbossError::Depth)));
    }
    let empty = emboss(&drawing(&[]), &RAISED, None, Monitor::NONE);
    assert!(matches!(empty, Err(EmbossError::Empty)));
    let stop = || true;
    let canceled = Monitor { canceled: Some(&stop), ..Monitor::NONE };
    let result = emboss(&shape, &RAISED, Some((&block, &DAffine3::IDENTITY)), canceled);
    assert!(matches!(result, Err(EmbossError::Mesh(MeshError::Canceled))));
    assert!(result.unwrap_err().is_canceled());
}

#[test]
fn open_and_empty_models_do_no_harm() {
    let mesh = shapes::cuboid(10.0, 10.0, 10.0);
    let open = Mesh::new(mesh.vertices().to_vec(), mesh.triangles()[1..].to_vec()).unwrap();
    let parts = [
        (Arc::new(open), DAffine3::IDENTITY),
        (Arc::new(mesh), DAffine3::from_translation(DVec3::splat(3.0))),
    ];
    let model = Surface::new(parts, Monitor::NONE).unwrap();
    let at = DAffine3::from_translation(DVec3::new(8.0, 8.0, 13.0));
    let shape = drawing(&[&square(0.0, 0.0, 1.0)]);
    assert_covers(&emboss(&shape, &RAISED, Some((&model, &at)), Monitor::NONE).unwrap(), 4.0, 1.0);
    let nothing = Surface::new([], Monitor::NONE).unwrap();
    assert!(nothing.hit(DVec3::ZERO, DVec3::Z).is_none());
    assert!(emboss(&shape, &RAISED, Some((&nothing, &at)), Monitor::NONE).is_err());
}
