#![allow(dead_code)]

use rslicer_geometry::glam::{DAffine3, DVec3, Vec3};
use rslicer_mesh::{Mesh, shapes};
use rslicer_model::*;
use rslicer_presets::PresetKey;

pub fn cube(x: f64, y: f64, z: f64) -> Mesh {
    shapes::cuboid(x, y, z)
}

pub fn cube_at(size: [f64; 3], at: [f64; 3]) -> Mesh {
    shapes::cuboid(size[0], size[1], size[2]).translated(DVec3::from(at)).unwrap()
}

/// A flat triangle, then a 10 mm cube for each offset along X.
pub fn triangle_then_cubes(offsets: &[f64]) -> Mesh {
    let flat = [[-20.0, 0.0], [-10.0, 0.0], [-15.0, 5.0]].map(|[x, y]| Vec3::new(x, y, 0.0));
    let mut meshes = vec![Mesh::new(flat.to_vec(), vec![[0, 1, 2]]).unwrap()];
    meshes.extend(offsets.iter().map(|x| cube_at([10.0; 3], [*x, 0.0, 0.0])));
    Mesh::merged(&meshes).unwrap()
}

pub fn preset(key: &str) -> PresetKey {
    let (library, id) = key.split_once(':').unwrap();
    PresetKey { library: library.parse().unwrap(), id: id.parse().unwrap() }
}

/// A project with a cube of 20 mm at (100, 100) and some filaments.
pub fn project(filaments: usize) -> (Document, PlateId, ObjectId) {
    let mut document = Document::default();
    document.set_setup(Setup::new(preset("my:printer"), preset("my:process"), [preset("my:pla-0")]));
    for i in 1..filaments {
        document.add_choice(preset(&format!("my:pla-{i}")), Color::rgb(i as u8, 0, 0)).unwrap();
    }
    let plate = document.plates[0].id;
    let object =
        document.insert(standing("Cube", [Part::new("Cube", cube(20.0, 20.0, 20.0))], plate, [100.0, 100.0]));
    (document, plate, object)
}

pub fn standing(name: &str, parts: impl IntoIterator<Item = Part>, plate: PlateId, at: [f64; 2]) -> Object {
    let mut object = Object::new(name, parts);
    object.instances.push(Instance::new(plate, DAffine3::from_translation(DVec3::new(at[0], at[1], 0.0))));
    object
}

#[track_caller]
pub fn assert_near(a: DVec3, b: impl Into<DVec3>, tolerance: f64) {
    let b = b.into();
    assert!(a.distance(b) < tolerance, "{a} is not {b}");
}
