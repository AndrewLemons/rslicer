//! Lets top surfaces, ironing and walls follow the height of the model between two layers.
// Orca: ContourZ.cpp

use rslicer_geometry::{
    EPSILON_MM, Mesh, Point, TriangleTree, UNITS_PER_MM,
    glam::{DVec2, DVec3},
};
use rslicer_print::{
    Job, LayerId, LayerSpan, Layered, Lift, ObjectContext, PathRef, RegionId, Role, SliceError, Toolpaths,
};

/// Distance between places where the height is measured, in mm.
const STEP: f64 = 0.1;
/// How much higher than allowed the model may be before a place counts as covered, in mm.
const NEARLY_COVERED: f64 = 0.03;
/// How much farther than a layer ironing reaches down, in mm.
const IRONING_REACH: f64 = 0.1;

/// Moves lines up or down to the surface of the model, in regions with `z_contouring.enabled`. The first layer stays
/// flat.
///
/// `mesh` is the model as it stands on the bed, with the origin of the layers.
pub fn contour(
    job: &Job,
    step: rslicer_config::Step,
    object: &ObjectContext,
    paths: &Layered<Toolpaths>,
    mesh: Mesh<'_>,
) -> Result<Layered<Toolpaths>, SliceError> {
    let surface = Surface { mesh, tree: TriangleTree::new(mesh) };
    let applies = |region: RegionId| object.region(region).z_contouring.enabled;
    let raft = object.slicing.object_bottom();
    job.par_layers_with(step, paths.len(), Shape::default, |shape, layer| {
        let own = &paths[layer];
        if layer == LayerId::FIRST {
            return Ok(own.clone());
        }
        let span = object.plan[layer];
        let span = LayerSpan { print_z: span.print_z - raft, ..span };
        let mut out = Toolpaths::new();
        for group in own.groups() {
            let info = group.info();
            let options = &object.region(info.region).z_contouring;
            let limits = Limits {
                span,
                min_height: options.min_height,
                steep: Some(options.wall_height_angle.to_radians()).filter(|&a| a > 0.0),
            };
            let mut writer = out.group(info);
            for chain in group.chains() {
                if !applies(info.region) || !chain.paths().any(|path| follows(path.role())) {
                    writer.push(chain);
                    continue;
                }
                let mut to = writer.chain(chain.info());
                for path in chain.paths() {
                    if follows(path.role()) && shape.follow(path, &surface, &limits) {
                        let widths = path.widths().map(|_| &shape.widths[..]);
                        to.shaped(&path.style(), &shape.points, widths, Some(&shape.lifts));
                    } else {
                        to.shaped(&path.style(), path.points(), path.widths(), path.lifts());
                    }
                }
            }
        }
        out.shrink_to_fit();
        Ok(out)
    })
}

fn follows(role: Role) -> bool {
    matches!(role, Role::TopSurface | Role::Ironing | Role::OuterWall | Role::InnerWall)
}

struct Surface<'a> {
    mesh: Mesh<'a>,
    tree: TriangleTree,
}

impl Surface<'_> {
    /// How far the model goes on above a place, and how steep its surface is there, in radians.
    fn above(&self, p: DVec3) -> Option<(f64, f64)> {
        let hit = self.tree.cast_ray(self.mesh, p, DVec3::Z)?;
        let [a, b, c] = self.mesh.corners(hit.triangle);
        let normal = (b - a).cross(c - a).normalize_or(DVec3::Z);
        Some((hit.t, normal.z.abs().min(1.0).acos()))
    }
}

struct Limits {
    span: LayerSpan,
    /// The least height of a line, in mm.
    min_height: f64,
    /// Walls below steeper surfaces are lowered to their edge.
    steep: Option<f64>,
}

impl Limits {
    /// How far to move a line of some width, in mm.
    fn lift(&self, surface: &Surface<'_>, at: DVec2, role: Role, width: f64) -> f64 {
        let LayerSpan { print_z, height, slice_z } = self.span;
        let Some((above, slope)) = surface.above(at.extend(slice_z)) else { return 0.0 };
        let (lowest, highest) = if role == Role::Ironing {
            (-height - IRONING_REACH, height)
        } else {
            (self.min_height - height, self.min_height)
        };
        let is_wall = role != Role::Ironing && role != Role::TopSurface;
        let mut lift = above - (print_z - slice_z);
        if is_wall && lift > lowest && self.steep.is_some_and(|steep| slope > steep) {
            lift = (lift - 0.5 * width * slope.sin()).max(lowest);
        }
        // Too far from the surface, so this is not a top.
        if lift < -height || lift > highest + NEARLY_COVERED {
            return 0.0;
        }
        // Raised walls would look like a seam.
        lift.clamp(lowest, if is_wall { 0.0 } else { highest })
    }
}

/// A path with heights.
#[derive(Default)]
struct Shape {
    points: Vec<Point>,
    lifts: Vec<Lift>,
    widths: Vec<f32>,
    /// Position and lift of each point in mm.
    places: Vec<DVec3>,
}

impl Shape {
    /// Measures the way along a path. Returns false if the path can stay flat.
    fn follow(&mut self, path: PathRef<'_>, surface: &Surface<'_>, limits: &Limits) -> bool {
        self.places.clear();
        self.widths.clear();
        let style = path.style();
        let points = path.points();
        let width_at = |i: usize| path.widths().map_or(style.width, |widths| widths[i]);
        let mut is_flat = true;
        for (i, ends) in points.windows(2).enumerate() {
            let [a, b] = [ends[0], ends[1]].map(|p| p.as_f64() / UNITS_PER_MM);
            let count = (a.distance(b) / STEP).ceil() as u32;
            for n in u32::from(i > 0)..=count {
                let t = f64::from(n) / f64::from(count.max(1));
                let at = a.lerp(b, t);
                let lift = limits.lift(surface, at, style.role, style.width.into());
                is_flat &= lift.abs() <= EPSILON_MM;
                let place = at.extend(lift);
                // Points of the path stay, those between them only where the height changes.
                if n > 1
                    && let [.., before, last] = self.places[..]
                    && is_on_line(place, before, last)
                {
                    self.places.pop();
                    self.widths.pop();
                }
                self.places.push(place);
                let width = f64::from(width_at(i)) * (1.0 - t) + f64::from(width_at(i + 1)) * t;
                self.widths.push(width as f32);
            }
        }
        if is_flat {
            return false;
        }
        let height = limits.span.height;
        let flow = |lift: f64| if style.role == Role::Ironing { 1.0 } else { (height + lift) / height };
        self.points.clear();
        self.points.extend(self.places.iter().map(|p| Point::from_f64(p.truncate() * UNITS_PER_MM)));
        self.lifts.clear();
        self.lifts.extend(self.places.iter().map(|p| Lift { z: p.z as f32, flow: flow(p.z) as f32 }));
        true
    }
}

fn is_on_line(p: DVec3, a: DVec3, b: DVec3) -> bool {
    let along = b - a;
    along.cross(p - a).length_squared() < EPSILON_MM * EPSILON_MM * along.length_squared()
}

#[cfg(test)]
mod tests {
    use rslicer_geometry::glam::Vec3;
    use rslicer_print::{Flow, PathStyle};

    use super::*;

    /// A slope along x, from 0 at x = 0.
    fn slope(rise: f32) -> ([Vec3; 4], [[u32; 3]; 2]) {
        let at = |x: f32, y: f32| Vec3::new(x, y, x * rise);
        ([at(-20.0, -20.0), at(20.0, -20.0), at(20.0, 20.0), at(-20.0, 20.0)], [[0, 1, 2], [0, 2, 3]])
    }

    /// The lifted points of a line along x through the slope.
    fn lifts(role: Role, rise: f32, from: f64, to: f64) -> Option<Vec<(f64, Lift)>> {
        let (vertices, triangles) = slope(rise);
        let mesh = Mesh { vertices: &vertices, triangles: &triangles };
        let surface = Surface { mesh, tree: TriangleTree::new(mesh) };
        let limits = Limits {
            span: LayerSpan { print_z: 0.4, height: 0.2, slice_z: 0.25 },
            min_height: 0.05,
            steep: Some(35_f64.to_radians()),
        };
        let mut toolpaths = Toolpaths::new();
        let style = PathStyle::new(role, &Flow::new(0.4, 0.2, 0.4).unwrap());
        let info = rslicer_print::GroupInfo::without_island(RegionId(0), rslicer_print::Order::Any);
        let ends = [from, to].map(|x| Point::from_f64(DVec2::new(x, 1.0) * UNITS_PER_MM));
        toolpaths.group(info).line(&style, &ends);
        let mut shape = Shape::default();
        let path = toolpaths.paths().next().unwrap();
        shape.follow(path, &surface, &limits).then(|| {
            let x = shape.points.iter().map(|p| f64::from(p.x) / UNITS_PER_MM);
            x.zip(shape.lifts.iter().copied()).collect()
        })
    }

    #[test]
    fn tops_follow_a_slope() {
        // The surface leaves the cut at x = 2.5 and the layer at x = 4.
        let found = lifts(Role::TopSurface, 0.1, 2.6, 4.0).unwrap();
        assert_eq!(found.len(), 2, "one straight line is enough: {found:?}");
        let (first, last) = (found[0].1, found[1].1);
        assert!((first.z + 0.14).abs() < 1e-3 && (first.flow - 0.3).abs() < 1e-2, "{first:?}");
        assert!(last.z.abs() < 1e-3, "{last:?}");
    }

    #[test]
    fn covered_lines_stay_flat() {
        assert!(lifts(Role::TopSurface, 0.1, 6.0, 9.0).is_none());
        assert!(lifts(Role::SolidInfill, 0.1, 6.0, 9.0).is_none());
    }

    #[test]
    fn walls_only_go_down() {
        // Where the surface is a bit above the layer, tops rise and walls do not.
        let highest = |role| {
            let found = lifts(role, 0.1, 3.0, 4.5).unwrap();
            found.iter().map(|l| l.1.z).fold(f32::MIN, f32::max)
        };
        assert!(highest(Role::TopSurface) > 0.04);
        assert_eq!(highest(Role::OuterWall), 0.0);
    }

    #[test]
    fn walls_go_down_to_the_edge_of_steep_surfaces() {
        let at_layer = |role| lifts(role, 1.0, 0.36, 0.38).map_or(0.0, |found| found[0].1.z);
        assert!((at_layer(Role::TopSurface) + 0.04).abs() < 1e-3);
        assert!((at_layer(Role::OuterWall) + 0.15).abs() < 1e-3, "at the limit");
    }

    #[test]
    fn ironing_keeps_its_flow() {
        let found = lifts(Role::Ironing, 0.1, 2.6, 4.0).unwrap();
        assert!(found.iter().all(|l| l.1.flow == 1.0));
    }
}
