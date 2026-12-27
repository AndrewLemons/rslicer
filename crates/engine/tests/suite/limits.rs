//! Small files must not ask for endless work by what they combine.

use std::sync::Arc;
use std::time::Instant;

use rslicer_config::{DynamicConfig, Step, keys};
use rslicer_engine::{Failure, Keep, Object, Part, PartKind, Session, Slicing, Snapshot};
use rslicer_geometry::glam::{DAffine3, DVec3};
use rslicer_mesh::shapes;

fn slice(parts: Vec<Part>) -> Result<Slicing, Failure> {
    let place = DAffine3::from_translation(DVec3::new(60.0, 60.0, 0.0));
    let object = Object { parts: parts.into(), instances: vec![place], ..Object::default() };
    let snapshot = Snapshot { objects: vec![object], ..Snapshot::default() };
    Session::new(Keep::Nothing).start(snapshot, Step::Slice, Arc::new(())).wait()
}

/// Each modifies the cube and all modifiers before it.
fn with_modifiers(count: i32) -> Vec<Part> {
    let modifier = |i: i32| {
        let mut config = DynamicConfig::default();
        config.set(keys::WALL_LOOPS, 4 + i);
        let size = 10.0 + f64::from(i) * 0.1;
        let mesh = shapes::cuboid(size, size, 2.0);
        Part { kind: PartKind::Modifier, config: config.into(), ..Part::new(mesh) }
    };
    std::iter::once(Part::new(shapes::cuboid(20.0, 20.0, 2.0))).chain((0..count).map(modifier)).collect()
}

#[test]
fn modifiers_of_modifiers_have_an_end() {
    slice(with_modifiers(6)).unwrap();
    let start = Instant::now();
    let Err(Failure::Problems(problems)) = slice(with_modifiers(20)) else { panic!("this is too much") };
    assert!(problems[0].reason.to_string().contains("too many modifiers"), "{problems:?}");
    assert!(start.elapsed().as_secs() < 5);
}

#[test]
fn parts_are_only_on_their_own_layers() {
    let cube = Arc::new(shapes::cuboid(1.0, 1.0, 0.5));
    // A stair of 2000 small steps, each on a few of 500 layers.
    let step = |i: i32| Part {
        transform: DAffine3::from_translation(DVec3::new(f64::from(i % 50), 0.0, f64::from(i) * 0.045)),
        ..Part::new(cube.clone())
    };
    let start = Instant::now();
    slice((0..2000).map(step).collect()).unwrap();
    assert!(start.elapsed().as_secs() < 20);
}
