//! Meshes of shapes whose size is known, and the test files of the reference.

use std::f64::consts::{PI, SQRT_2, TAU};

use rslicer_geometry::glam::{DAffine3, DVec3};
use rslicer_mesh::{Mesh, Monitor};
use rslicer_step::{Model, Node, Problem, Quality, Step, StepError, What};

use crate::writer;
use writer::{O, Writer, X, Y, Z, refs};

fn read(text: &str) -> Model {
    let step = Step::open(text.as_bytes(), Monitor::NONE).unwrap();
    step.mesh(&Quality::default(), Monitor::NONE).unwrap()
}

/// The only body of a file, which has to be closed and without problems.
fn solid(text: &str) -> std::sync::Arc<Mesh> {
    let model = read(text);
    assert_eq!(model.problems, []);
    let [part] = &model.parts[..] else { panic!("{:?}", model.parts) };
    let [body] = &part.bodies[..] else { panic!("{:?}", part.bodies) };
    assert!(body.is_solid && body.mesh.stats().is_manifold(), "{:?}", body.mesh.stats());
    body.mesh.clone()
}

fn check(mesh: &Mesh, volume: f64, area: f64) {
    let stats = mesh.stats();
    // As far as the deflection allows.
    assert!((stats.volume - volume).abs() < 0.003 * area, "volume {} instead of {volume}", stats.volume);
    assert!((stats.area / area - 1.0).abs() < 2e-3, "area {} instead of {area}", stats.area);
}

#[test]
fn blocks_have_twelve_triangles_in_any_unit() {
    let mut w = Writer::default();
    w.block([1.0, 2.0, 3.0], [1.0, 2.0, 4.0]);
    let mesh = solid(&w.whole());
    assert_eq!((mesh.triangles().len(), mesh.volume()), (12, 8.0));

    for (unit, size) in [("INCH", 25.4), (".CENTI.", 10.0), ("$", 1000.0), (".MICRO.", 1e-3)] {
        let mut w = Writer::default();
        let solid_id = w.block(O, [1.0, 2.0, 4.0]);
        let context = w.context(Some(unit));
        w.product("part", &[solid_id], context);
        let bounds = solid(&w.file()).bounds();
        assert!(
            (bounds.max.as_dvec3() / size - DVec3::new(1.0, 2.0, 4.0)).length() < 1e-6,
            "{unit}: {bounds:?}"
        );
    }
}

/// A cylinder from z = 0 to 5 with or without an edge along it.
fn cylinder(has_seam: bool) -> Writer {
    let mut w = Writer::default();
    let (a, b) = ([2.0, 0.0, 0.0], [2.0, 0.0, 5.0]);
    let ends = [w.vertex(a), w.vertex(b)];
    let low = w.circle([ends[0]; 2], O, Z, X, 2.0);
    let high = w.circle([ends[1]; 2], [0.0, 0.0, 5.0], Z, X, 2.0);
    let frame = w.frame(O, Z, X);
    let side = w.surface("CYLINDRICAL_SURFACE", frame, ",2.");
    if has_seam {
        let seam = w.line(ends, a, b);
        w.face(side, true, &[&[(low, true), (seam, true), (high, false), (seam, false)]]);
    } else {
        w.face(side, true, &[&[(low, true)], &[(high, false)]]);
    }
    let plane = w.surface("PLANE", frame, "");
    w.face(plane, false, &[&[(low, false)]]);
    let frame = w.frame([0.0, 0.0, 5.0], Z, X);
    let plane = w.surface("PLANE", frame, "");
    w.face(plane, true, &[&[(high, true)]]);
    w.solid();
    w
}

#[test]
fn cylinders_need_no_seam() {
    for has_seam in [true, false] {
        let mesh = solid(&cylinder(has_seam).whole());
        check(&mesh, 20.0 * PI, 28.0 * PI);
        // No points but those on the circles.
        let on_rim = |p: &rslicer_geometry::glam::Vec3| p.z == 0.0 || p.z == 5.0;
        assert!(mesh.vertices().iter().all(on_rim) && mesh.vertices().len() < 140, "{mesh:?}");
    }
}

#[test]
fn quality_sets_the_number_of_triangles() {
    let text = cylinder(true).whole();
    let step = Step::open(text.as_bytes(), Monitor::NONE).unwrap();
    let count = |deflection: f64, angle: f64| {
        let model = step.mesh(&Quality { deflection, angle }, Monitor::NONE).unwrap();
        model.parts[0].bodies[0].mesh.triangles().len()
    };
    let (fine, middle, coarse, angular) =
        (count(1e-4, 0.5), count(0.003, 0.5), count(0.1, 1.0), count(0.1, 0.05));
    assert!(
        fine > 4 * middle && middle > 3 * coarse && angular > 4 * coarse,
        "{fine} {middle} {coarse} {angular}"
    );
    for (deflection, angle) in [(0.0, 0.5), (f64::NAN, 0.5), (0.1, -1.0), (f64::INFINITY, 1.0)] {
        assert!(matches!(
            step.mesh(&Quality { deflection, angle }, Monitor::NONE),
            Err(StepError::BadQuality)
        ));
    }
    let monitor = Monitor { canceled: Some(&|| true), ..Monitor::NONE };
    assert!(matches!(step.mesh(&Quality::default(), monitor), Err(StepError::Canceled)));
}

#[test]
fn spheres_and_rings_have_no_edges_at_all() {
    let mut w = Writer::default();
    let frame = w.frame([1.0, 2.0, 3.0], Y, Z);
    let sphere = w.surface("SPHERICAL_SURFACE", frame, ",5.");
    w.face(sphere, true, &[]);
    w.solid();
    check(&solid(&w.whole()), 500.0 / 3.0 * PI, 100.0 * PI);

    // The normal does not matter, as solids have to be the right way around.
    let mut w = Writer::default();
    let frame = w.frame(O, X, Z);
    let ring = w.surface("TOROIDAL_SURFACE", frame, ",5.,2.");
    w.face(ring, false, &[]);
    w.solid();
    check(&solid(&w.whole()), 2.0 * PI * PI * 5.0 * 4.0, 4.0 * PI * PI * 10.0);
}

#[test]
fn faces_go_around_poles() {
    // Half a sphere, with the outline on either side of it.
    for z in [1.0, -1.0] {
        let mut w = Writer::default();
        let vertex = w.vertex([3.0, 0.0, 0.0]);
        let rim = w.circle([vertex; 2], O, Z, X, 3.0);
        let frame = w.frame(O, Z, X);
        let sphere = w.surface("SPHERICAL_SURFACE", frame, ",3.");
        w.face(sphere, true, &[&[(rim, z > 0.0)]]);
        let plane = w.surface("PLANE", frame, "");
        w.face(plane, z < 0.0, &[&[(rim, z < 0.0)]]);
        w.solid();
        let mesh = solid(&w.whole());
        check(&mesh, 18.0 * PI, 27.0 * PI);
        let far = if z > 0.0 { mesh.bounds().max.z } else { -mesh.bounds().min.z };
        assert!((far - 3.0).abs() < 1e-6);
    }

    // A cone up to its tip, with a seam.
    let mut w = Writer::default();
    let (low, tip) = ([2.0, 0.0, 0.0], [0.0, 0.0, 2.0]);
    let ends = [w.vertex(low), w.vertex(tip)];
    let rim = w.circle([ends[0]; 2], O, Z, X, 2.0);
    let seam = w.line(ends, low, tip);
    let frame = w.frame(O, [0.0, 0.0, -1.0], X);
    let cone = w.surface("CONICAL_SURFACE", frame, &format!(",2.,{:?}", PI / 4.0));
    w.face(cone, true, &[&[(rim, true), (seam, true), (seam, false)]]);
    let plane = w.surface("PLANE", frame, "");
    w.face(plane, true, &[&[(rim, false)]]);
    w.solid();
    check(&solid(&w.whole()), 8.0 / 3.0 * PI, 4.0 * PI * (1.0 + SQRT_2));
}

/// A block with a hole through it, whose surface points at its axis.
#[test]
fn holes_are_cut_out() {
    let mut w = Writer::default();
    let (low, high) = ([3.0, 2.0, 0.0], [3.0, 2.0, 1.0]);
    let ends = [w.vertex(low), w.vertex(high)];
    let rims = [
        w.circle([ends[0]; 2], [2.0, 2.0, 0.0], Z, X, 1.0),
        w.circle([ends[1]; 2], [2.0, 2.0, 1.0], Z, X, 1.0),
    ];
    let corners = [[0.0, 0.0], [4.0, 0.0], [4.0, 4.0], [0.0, 4.0]];
    let at = |i: usize, z: f64| [corners[i % 4][0], corners[i % 4][1], z];
    let vertices: Vec<[usize; 2]> = (0..4).map(|i| [w.vertex(at(i, 0.0)), w.vertex(at(i, 1.0))]).collect();
    let sides: Vec<[usize; 2]> = (0..4)
        .map(|i| {
            [0, 1].map(|k| {
                w.line([vertices[i][k], vertices[(i + 1) % 4][k]], at(i, k as f64), at(i + 1, k as f64))
            })
        })
        .collect();
    let posts: Vec<usize> = (0..4).map(|i| w.line(vertices[i], at(i, 0.0), at(i, 1.0))).collect();
    for i in 0..4 {
        let normal = [[0.0, -1.0, 0.0], X, Y, [-1.0, 0.0, 0.0]][i];
        let frame = w.frame(at(i, 0.0), normal, Z);
        let plane = w.surface("PLANE", frame, "");
        let next = posts[(i + 1) % 4];
        w.face(plane, true, &[&[(sides[i][0], true), (next, true), (sides[i][1], false), (posts[i], false)]]);
    }
    for k in 0..2 {
        let is_top = k == 1;
        let frame = w.frame([0.0, 0.0, k as f64], Z, X);
        let plane = w.surface("PLANE", frame, "");
        let mut outer: Vec<(usize, bool)> = sides.iter().map(|side| (side[k], is_top)).collect();
        if !is_top {
            outer.reverse();
        }
        w.face(plane, is_top, &[&outer, &[(rims[k], !is_top)]]);
    }
    let frame = w.frame([2.0, 2.0, 0.0], Z, X);
    let hole = w.surface("CYLINDRICAL_SURFACE", frame, ",1.");
    w.face(hole, false, &[&[(rims[0], false)], &[(rims[1], true)]]);
    w.solid();
    check(&solid(&w.whole()), 16.0 - PI, 2.0 * (16.0 - PI) + 16.0 + TAU);
}

/// Walks through all bodies with their places.
fn places(nodes: &[Node], by: DAffine3, out: &mut Vec<(String, u32, DVec3)>) {
    for node in nodes {
        let by = by * node.transform;
        out.extend(node.part.map(|part| (node.name.clone(), part, by.transform_point3(DVec3::ZERO))));
        places(&node.nodes, by, out);
    }
}

#[test]
fn assemblies_place_parts_that_they_share() {
    let mut w = Writer::default();
    let block = w.block(O, [1.0; 3]);
    let inch = w.context(Some("INCH"));
    let mm = w.context(None);
    let part = w.product("Geh\\X2\\00E4\\X0\\use", &[block], inch);
    let group = w.product("group", &[], mm);
    let whole = w.product("whole", &[], mm);
    let zero = w.frame(O, Z, X);
    // In the units of the part.
    let corner = w.frame([1.0, 0.0, 0.0], Z, X);
    let to =
        [w.frame([100.0, 0.0, 0.0], Z, X), w.frame([0.0, 50.0, 0.0], X, Y), w.frame([0.0, 0.0, 7.0], Z, X)];
    w.place(part, group, corner, to[0], false);
    w.place(part, group, zero, to[1], true);
    w.place(group, whole, zero, to[2], false);
    w.place(group, whole, zero, zero, false);
    let model = read(&w.file());
    assert_eq!(model.problems, []);
    assert_eq!((model.parts.len(), model.roots.len(), model.roots[0].nodes.len()), (1, 1, 2));
    let mut found = Vec::new();
    places(&model.roots, DAffine3::IDENTITY, &mut found);
    let expected = [[74.6, 0.0, 7.0], [0.0, 50.0, 7.0], [74.6, 0.0, 0.0], [0.0, 50.0, 0.0]];
    assert_eq!(found.len(), 4);
    for ((name, _, at), expected) in found.iter().zip(expected) {
        assert_eq!(name, "Gehäuse");
        assert!((*at - DVec3::from_array(expected)).length() < 1e-9, "{at}");
    }
}

#[test]
fn products_that_contain_each_other_end() {
    let mut w = Writer::default();
    let block = w.block(O, [1.0; 3]);
    let mm = w.context(None);
    let zero = w.frame(O, Z, X);
    let all: Vec<_> = (0..30).map(|i| w.product(&format!("{i}"), &[block], mm)).collect();
    for i in 0..30 {
        for _ in 0..4 {
            w.place(all[(i + 1) % 30], all[i], zero, zero, false);
        }
    }
    let text = w.file();
    assert!(matches!(Step::open(text.as_bytes(), Monitor::NONE), Err(StepError::TooLarge(_))));
}

#[test]
fn faces_can_have_other_colors_than_their_solid() {
    let mut w = Writer::default();
    let block = w.block(O, [1.0; 3]);
    let text = w.file();
    let face = text.lines().find(|line| line.contains("ADVANCED_FACE")).unwrap();
    let face: usize = face[1..face.find('=').unwrap()].parse().unwrap();
    let mut w = Writer::default();
    w.block(O, [1.0; 3]);
    w.color(block, [1.0, 0.5, 0.0]);
    w.color(face, [0.0, 0.0, 1.0]);
    let model = read(&w.whole());
    let body = &model.parts[0].bodies[0];
    let colors: Vec<_> = body.color_of.iter().map(|i| body.colors[*i as usize].unwrap()).collect();
    assert_eq!(colors.iter().filter(|c| **c == [0, 0, 255]).count(), 2);
    assert_eq!(colors.iter().filter(|c| **c == [255, 128, 0]).count(), 10);
}

/// The same edges again for each face, as some programs write them.
#[test]
fn faces_that_do_not_share_edges_are_sewn() {
    let mut w = Writer::default();
    let at = [O, [3.0, 0.0, 0.0], [0.0, 3.0, 0.0], [0.0, 0.0, 3.0]];
    for (face, normal) in [
        ([0, 2, 1], [0.0, 0.0, -1.0]),
        ([0, 1, 3], [0.0, -1.0, 0.0]),
        ([0, 3, 2], [-1.0, 0.0, 0.0]),
        ([1, 2, 3], [1.0, 1.0, 1.0]),
    ] {
        // Not quite at the same place either.
        let off = 1e-4 * face[1] as f64;
        let place = |i: usize| at[face[i % 3]].map(|c| c + off);
        let vertices: Vec<usize> = (0..3).map(|i| w.vertex(place(i))).collect();
        let around: Vec<(usize, bool)> = (0..3)
            .map(|i| (w.line([vertices[i], vertices[(i + 1) % 3]], place(i), place(i + 1)), true))
            .collect();
        let frame = w.frame(place(0), normal, [1.0, -1.0, 0.0]);
        let plane = w.surface("PLANE", frame, "");
        w.face(plane, true, &[&around]);
    }
    w.solid();
    let mesh = solid(&w.whole());
    assert_eq!(mesh.triangles().len(), 4);
    assert!((mesh.volume() - 4.5).abs() < 1e-2);
}

#[test]
fn missing_faces_are_reported() {
    let mut w = Writer::default();
    w.block(O, [1.0; 3]);
    let text = w.whole();
    let plane = text.lines().find(|line| line.contains("=PLANE")).unwrap();
    let id = &plane[1..plane.find('=').unwrap()];
    let model = read(&text.replace(plane, &format!("#{id}=BLOB_SURFACE('',1.);")));
    let mut found = model.problems.iter().map(|problem| (problem.id.0.to_string(), &problem.what));
    assert_eq!(found.next(), Some((id.to_owned(), &What::Unsupported("BLOB_SURFACE".into()))));
    assert!(matches!(found.next(), Some((_, What::Closed))));
    // The hole can still be closed here.
    assert_eq!(model.parts[0].bodies[0].mesh.volume(), 1.0);
}

#[test]
fn triangles_are_read_as_they_are() {
    let mut w = Writer::default();
    let points = w.add("COORDINATES_LIST('',5,((9.,9.,9.),(0.,0.,0.),(1.,0.,0.),(0.,1.,0.),(0.,0.,1.)))");
    // A strip of two triangles and two on their own, with a list of the points that are used.
    let strip = w.add(format!("COMPLEX_TRIANGULATED_FACE('',#{points},4,(),$,(2,3,4,5),((1,3,2,4)),())"));
    let face = w.add(format!("TRIANGULATED_FACE('',#{points},5,(),$,(),((2,4,5),(2,5,3)))"));
    let solid_id = w.add(format!("TESSELLATED_SOLID('',({}),$)", refs(&[strip, face])));
    let context = w.context(None);
    w.product("part", &[solid_id], context);
    let model = read(&w.file());
    let mesh = &model.parts[0].bodies[0].mesh;
    assert_eq!(mesh.triangles().len(), 4);

    let mut w = Writer::default();
    let points = w.add("COORDINATES_LIST('',2,((9.,9.,9.),(0.,0.,0.)))");
    let face = w.add(format!("TRIANGULATED_FACE('',#{points},2,(),$,(),((1,2,3)))"));
    let solid_id = w.add(format!("TESSELLATED_SOLID('',(#{face}),$)"));
    let context = w.context(None);
    w.product("part", &[solid_id], context);
    let model = read(&w.file());
    assert!(matches!(model.problems[0].what, What::Invalid(_)) && model.parts[0].bodies.is_empty());
}

#[test]
fn parts_in_other_files_are_named() {
    let text = "ISO-10303-21;HEADER;ENDSEC;DATA;#1=DOCUMENT_FILE('wheel.stp','','',#7,'',$);ENDSEC;END-ISO-10303-21;";
    let Err(error) = Step::open(text.as_bytes(), Monitor::NONE) else { panic!() };
    assert_eq!(error.to_string(), "the parts are in other files: wheel.stp");
}

fn fixture(name: &str) -> Model {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data").join(name);
    let data = std::fs::read(path).unwrap();
    let model = Step::open(&data, Monitor::NONE).unwrap().mesh(&Quality::default(), Monitor::NONE).unwrap();
    assert_eq!(model.problems, [], "{name}");
    model
}

// Orca: test_step.cpp
#[test]
fn files_of_the_reference_are_read() {
    let names = |model: &Model| model.parts.iter().map(|part| part.name.clone()).collect::<Vec<_>>();
    assert_eq!(names(&fixture("utf8_part_names.step")), ["pièce", "Gehäuse", "bracket"]);

    let tetrahedron = fixture("security_classification.step");
    assert_eq!(tetrahedron.parts[0].bodies[0].mesh.triangles().len(), 4);

    let cone = fixture("cone_tilted_seam_pcurve.step");
    assert!(cone.parts[0].bodies[0].mesh.stats().is_manifold());

    let band = fixture("cone_band_seam_overshoot.step");
    let area = band.parts[0].bodies[0].mesh.stats().area;
    assert!((area / 313.77 - 1.0).abs() < 0.01, "{area}");

    let sheets = fixture("surface_model_geometric_set.step");
    assert_eq!(sheets.parts[0].bodies[0].mesh.triangles().len(), 4);
}

#[test]
fn solids_of_triangles_next_to_exact_ones_are_copies_or_reported() {
    let problems = |faces: usize| {
        let mut w = Writer::default();
        let block = w.block(O, [1.0; 3]);
        let face = w.add("COMPLEX_TRIANGULATED_FACE('',$,0,(),$,(),(),())");
        let faces = refs(&vec![face; faces]);
        let triangles = w.add(format!("TESSELLATED_SOLID('',({faces}),$)"));
        let mm = w.context(None);
        w.product("a", &[block, triangles], mm);
        read(&w.file()).problems
    };
    assert_eq!(problems(6), []);
    assert!(matches!(problems(4)[..], [Problem { what: What::Unsupported(_), .. }]));
}

#[test]
fn faces_outside_of_solids_are_reported() {
    let mut w = Writer::default();
    let block = w.block(O, [1.0; 3]);
    let mm = w.context(None);
    w.product("a", &[block], mm);
    w.add("ADVANCED_FACE('',(),$,.T.)");
    assert!(matches!(read(&w.file()).problems[..], [Problem { what: What::Unread(1), part: None, .. }]));
}
