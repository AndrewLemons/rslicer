//! Helpers for tests.

use rslicer_config::{DynamicConfig, keys};
use rslicer_geometry::glam::{DVec3, Vec3};
use rslicer_mesh::Mesh;

pub fn cuboid(min: DVec3, max: DVec3) -> Mesh {
    let corner = |i: usize| {
        let pick = |axis: usize, bit: usize| if i >> bit & 1 == 1 { max[axis] } else { min[axis] };
        Vec3::new(pick(0, 0) as f32, pick(1, 1) as f32, pick(2, 2) as f32)
    };
    let quads = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
    let triangles: Vec<[Vec3; 3]> = quads
        .iter()
        .flat_map(|[a, b, c, d]| [[*a, *b, *c], [*a, *c, *d]])
        .map(|t: [usize; 3]| t.map(corner))
        .collect();
    Mesh::from_soup(&triangles).unwrap()
}

/// Settings without anything to complain about.
pub fn settings() -> DynamicConfig {
    let mut config = DynamicConfig::defaults();
    config.set(keys::GCODE_BEFORE_LAYER_CHANGE, "G92 E0".into());
    config
}
