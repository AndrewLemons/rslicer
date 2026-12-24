//! Cubes standing on a corner, which are small near the surface of a model and large deep inside.
// Orca: FillAdaptive.cpp

use std::f64::consts::{FRAC_PI_6, PI, SQRT_2, TAU};

use rslicer_geometry::{
    EPSILON_MM, Mesh, Point, Rect, Segment, UNITS_PER_MM,
    glam::{DMat3, DQuat, DVec2, DVec3},
};

const NONE: u32 = u32::MAX;
const LEAF: u32 = u32::MAX - 1;
/// Ends of lines in neighbouring cubes that are the same, in units.
const SAME: i32 = 100;

/// Sizes of the cubes of one level, in mm.
#[derive(Clone, Copy, Debug)]
struct Level {
    edge: f64,
}

impl Level {
    /// From the lowest to the highest corner.
    fn height(self) -> f64 {
        self.edge * 3_f64.sqrt()
    }

    /// How far above and below the center there are lines.
    fn reach(self) -> f64 {
        self.edge / 3_f64.sqrt()
    }
}

/// The inner cubes of an octree over the surface of a mesh.
#[derive(Clone, Debug)]
pub(crate) struct Octree {
    /// From the smallest to that of the root.
    levels: Vec<Level>,
    /// Where the root is, in the layers' coordinates.
    center: DVec3,
    /// The children of each cube: another cube, a [`LEAF`] or [`NONE`]. The root comes first.
    cubes: Vec<[u32; 8]>,
}

/// Turns coordinates of the octree, where cubes are upright, to those of the layers.
// Orca: FillAdaptive.cpp::transform_to_world
fn to_layers() -> DMat3 {
    let turn = DQuat::from_rotation_z(FRAC_PI_6)
        * DQuat::from_rotation_y(215.264_f64.to_radians())
        * DQuat::from_rotation_x(1.25 * PI);
    DMat3::from_quat(turn)
}

fn child_direction(child: usize) -> DVec3 {
    let sign = |bit: usize| if child & bit == 0 { -1.0 } else { 1.0 };
    DVec3::new(sign(1), sign(2), sign(4))
}

impl Octree {
    /// `line_spacing` is that near the surface, in mm. The smallest cubes also surround all of `overhangs`, triangles
    /// from bridges that rest on the infill. With `overhangs_only`, sides and bottom of the mesh do not count.
    // Orca: FillAdaptive.cpp::build_octree
    pub fn new(mesh: Mesh<'_>, overhangs: &[[DVec3; 3]], line_spacing: f64, overhangs_only: bool) -> Self {
        let to_layers = to_layers();
        let to_octree = to_layers.transpose();
        let vertices: Vec<DVec3> = mesh.vertices.iter().map(|v| to_octree * v.as_dvec3()).collect();
        let min = vertices.iter().copied().reduce(DVec3::min).unwrap_or_default();
        let max = vertices.iter().copied().reduce(DVec3::max).unwrap_or_default();
        let center = 0.5 * (min + max);
        let size = (max - min).max_element() + EPSILON_MM;

        // Below a root there has to be at least one level, or nothing would ever be small.
        let mut levels = vec![Level { edge: 2.0 * line_spacing }];
        while levels.len() < 2 || levels[levels.len() - 1].edge <= size {
            levels.push(Level { edge: 2.0 * levels[levels.len() - 1].edge });
        }
        let mut out = Self { levels, center: to_layers * center, cubes: vec![[NONE; 8]] };
        let half = DVec3::splat(0.5 * out.levels[out.levels.len() - 1].edge);
        let depth = out.levels.len() - 1;
        let mut insert = |triangle: [DVec3; 3]| {
            out.insert(&triangle, 0, center, [center - half, center + half], depth);
        };
        let up = to_octree * DVec3::Z;
        for corners in mesh.triangles {
            let triangle @ [a, b, c] = corners.map(|i| vertices[i as usize]);
            let normal = (b - a).cross(c - b);
            if !overhangs_only || normal.dot(up) > 0.707 * normal.length() {
                insert(triangle);
            }
        }
        overhangs.iter().for_each(|triangle| insert(triangle.map(|p| to_octree * p)));
        out.cubes.shrink_to_fit();
        out
    }

    // Orca: FillAdaptive.cpp::Octree::insert_triangle
    fn insert(
        &mut self,
        triangle: &[DVec3; 3],
        cube: usize,
        center: DVec3,
        bounds: [DVec3; 2],
        depth: usize,
    ) {
        let depth = depth - 1;
        for child in 0..8 {
            let direction = child_direction(child);
            // A bit larger, so that triangles in a wall between two cubes are not lost.
            let is_low = direction.cmplt(DVec3::ZERO);
            let min = DVec3::select(is_low, bounds[0], center - EPSILON_MM);
            let max = DVec3::select(is_low, center + EPSILON_MM, bounds[1]);
            if self.cubes[cube][child] == LEAF || !meets_box(triangle, min, max) {
                continue;
            }
            if depth == 0 {
                self.cubes[cube][child] = LEAF;
                continue;
            }
            if self.cubes[cube][child] == NONE {
                self.cubes[cube][child] = self.cubes.len() as u32;
                self.cubes.push([NONE; 8]);
            }
            let next = self.cubes[cube][child] as usize;
            let center = center + 0.5 * self.levels[depth].edge * direction;
            self.insert(triangle, next, center, [min, max], depth);
        }
    }

    /// The lines at height `z` in mm within `bounds`, and a bit around them.
    // Orca: FillAdaptive.cpp::generate_infill_lines_recursive
    pub fn lines(&self, z: f64, bounds: Rect, out: &mut Vec<Segment>) {
        let to_layers = to_layers();
        let children: [DVec3; 8] = std::array::from_fn(|child| 0.5 * (to_layers * child_direction(child)));
        for (order, turn) in ORDERS.iter().zip([0.0, TAU / 3.0, -TAU / 3.0]) {
            let mut walk = Walk {
                tree: self,
                z,
                bounds: [bounds.min, bounds.max].map(|p| p.as_f64() / UNITS_PER_MM),
                children: order.map(|child| (child, children[child])),
                turn: DVec2::from_angle(turn),
                open: vec![None; (1 << self.levels.len()) - 1],
                out,
            };
            walk.cube(0, self.center, 0, self.levels.len() - 1);
            let Walk { open, out, .. } = walk;
            out.extend(open.into_iter().flatten());
        }
    }
}

/// The children in the order in which lines of each of the three directions pass through them.
const ORDERS: [[usize; 8]; 3] =
    [[2, 3, 0, 1, 6, 7, 4, 5], [4, 0, 6, 2, 5, 1, 7, 3], [1, 5, 0, 4, 3, 7, 2, 6]];

struct Walk<'a> {
    tree: &'a Octree,
    z: f64,
    bounds: [DVec2; 2],
    /// Each child, and where it is for an edge of one.
    children: [(usize, DVec3); 8],
    turn: DVec2,
    /// For each wall through the root cube, the line that could go on in the next cube.
    ///
    /// Walls form a binary tree. A cube passes one to the first four of its children and another to the rest.
    open: Vec<Option<Segment>>,
    out: &'a mut Vec<Segment>,
}

impl Walk<'_> {
    fn cube(&mut self, cube: u32, center: DVec3, wall: usize, depth: usize) {
        let level = self.tree.levels[depth];
        let (above, radius) = (self.z - center.z, 0.5 * level.height());
        let flat = center.truncate();
        if above.abs() > radius
            || (flat + radius).cmplt(self.bounds[0]).any()
            || (flat - radius).cmpgt(self.bounds[1]).any()
        {
            return;
        }
        let reach = level.reach();
        if above.abs() < reach {
            let half = 0.5 * level.edge * SQRT_2 * (1.0 - above.abs() / reach);
            let y = level.edge / 6_f64.sqrt() - (reach + above) / SQRT_2;
            let place = |x: f64| Point::from_f64((flat + self.turn.rotate(DVec2::new(x, y))) * UNITS_PER_MM);
            let line = Segment::new(place(half), place(-half));
            let last = &mut self.open[wall];
            *last = match *last {
                Some(last) if (line.a - last.b).x.abs().max((line.a - last.b).y.abs()) <= SAME.into() => {
                    Some(Segment::new(last.a, line.b))
                }
                last => {
                    self.out.extend(last);
                    Some(line)
                }
            };
        }
        if cube == LEAF {
            return;
        }
        for (i, (child, direction)) in self.children.into_iter().enumerate() {
            let next = self.tree.cubes[cube as usize][child];
            if next != NONE {
                let center = center + self.tree.levels[depth - 1].edge * direction;
                self.cube(next, center, 2 * wall + 1 + i / 4, depth - 1);
            }
        }
    }
}

/// Whether a triangle reaches into a box, by separating axes.
// Orca: FillAdaptive.cpp::triangle_AABB_intersects
fn meets_box(triangle: &[DVec3; 3], min: DVec3, max: DVec3) -> bool {
    let [a, b, c] = *triangle;
    if a.min(b).min(c).cmpge(max).any() || a.max(b).max(c).cmple(min).any() {
        return false;
    }
    let center = 0.5 * (min + max);
    let half = max - center;
    let [a, b, c] = [a - center, b - center, c - center];
    let normal = (b - a).cross(c - a);
    if normal.dot(a).abs() >= half.dot(normal.abs()) {
        return false;
    }
    [b - a, c - a, c - b].into_iter().all(|edge| {
        DMat3::IDENTITY.to_cols_array_2d().map(DVec3::from_array).into_iter().all(|side| {
            let axis = side.cross(edge);
            let [a, b, c] = [a, b, c].map(|p| axis.dot(p));
            let reach = half.dot(axis.abs());
            a.min(b).min(c) <= reach && a.max(b).max(c) >= -reach
        })
    })
}

#[cfg(test)]
mod tests {
    use rslicer_geometry::glam::Vec3;

    use super::*;

    #[test]
    fn boxes_and_triangles() {
        let triangle = [DVec3::ZERO, DVec3::new(4.0, 0.0, 0.0), DVec3::new(0.0, 4.0, 0.0)];
        let at = |x: f64, y: f64, z: f64| {
            let p = DVec3::new(x, y, z);
            meets_box(&triangle, p, p + 1.0)
        };
        assert!(at(1.0, 1.0, -0.5));
        assert!(!at(1.0, 1.0, 0.1));
        assert!(!at(3.0, 3.0, -0.5), "beside the long edge, but within the bounds");
        assert!(at(1.4, 1.4, -0.5));
        assert!(meets_box(&triangle, DVec3::splat(-9.0), DVec3::splat(9.0)));
    }

    #[test]
    fn lines_are_dense_only_near_the_surface() {
        // A flat square at height zero.
        let corner = |x: f32, y: f32| Vec3::new(x, y, 0.0);
        let vertices = [corner(-50.0, -50.0), corner(50.0, -50.0), corner(50.0, 50.0), corner(-50.0, 50.0)];
        let mesh = Mesh { vertices: &vertices, triangles: &[[0, 1, 2], [0, 2, 3]] };
        let tree = Octree::new(mesh, &[], 2.0, false);
        let bounds = Rect::new(Point::ZERO, Point::ZERO).inflated(5e6);
        let length = |z: f64| {
            let mut lines = Vec::new();
            tree.lines(z, bounds, &mut lines);
            lines.iter().map(|l| l.length() / UNITS_PER_MM).sum::<f64>()
        };
        let (near, far) = (length(0.3), length(-25.0));
        assert!(near > 4.0 * far && far > 0.0, "{near} {far}");
    }
}
