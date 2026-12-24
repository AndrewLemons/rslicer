use std::collections::HashSet;
use std::f64::consts::{FRAC_PI_4, TAU};
use std::sync::Arc;

use rslicer_config::Step;
use rslicer_geometry::{
    Area, AreaOps, MultiPolygon, Point, Ring, Rotation, SegmentTree, Vector, glam::DVec2, mm_to_units_f64,
    units_to_mm,
};
use rslicer_print::SliceError;

use super::node::{Forest, Node, NodeId, NodeKind};
use super::{MIN_RADIUS, Tree};
use crate::overhang::Overhangs;

/// Overhangs smaller than this, in square mm, get no interface.
const LEAST_INTERFACE: f64 = 1.0;
/// Hybrid trees support overhangs larger than this, in square mm, with columns.
const LARGE_OVERHANG: f64 = 100.0;
/// With more tips on each layer, branches become squares, which take less time to make.
const MANY_TIPS: usize = 200;

/// Cross section of all branches.
#[derive(Clone, Copy, Debug)]
pub enum Shape {
    Circle,
    /// Turned by an angle in radians that suits the direction the tips are lined up in.
    Square(f64),
}

impl Shape {
    // Orca: end of TreeSupport.cpp::TreeSupport::generate_contact_points
    pub fn of(nodes: &[Vec<NodeId>], forest: &Forest) -> Self {
        let layers = nodes.iter().filter(|n| !n.is_empty()).count();
        let points = || nodes.iter().flatten().map(|&n| forest[n].position.to_mm());
        let count = points().count();
        if count <= MANY_TIPS * layers {
            return Self::Circle;
        }
        let sum: DVec2 = points().sum();
        let (xy, xx) = points().fold((0.0, 0.0), |(xy, xx), p| (xy + p.x * p.y, xx + p.x * p.x));
        let n = count as f64;
        Self::Square((n * xy - sum.x * sum.y).atan2(n * xx - sum.x * sum.x))
    }

    /// Outline with a radius of 1.
    pub fn corners(self) -> Vec<DVec2> {
        let (count, turn) = match self {
            Self::Circle => (100, 0.0),
            Self::Square(angle) => (4, FRAC_PI_4 + angle),
        };
        (0..count).map(|i| DVec2::from_angle(f64::from(i) / f64::from(count) * TAU + turn)).collect()
    }
}

/// Collects the tips under the overhangs of one layer.
struct Tips<'a> {
    tree: &'a Tree<'a>,
    print_z: f64,
    taken: HashSet<(i32, i32)>,
    nodes: Vec<Node>,
}

impl Tips<'_> {
    /// Adds a tip unless there is one close by.
    fn add(
        &mut self,
        position: Point,
        overhang: &Arc<MultiPolygon>,
        radius: f64,
        under_tip: bool,
        dense: bool,
    ) {
        let cell = position.to_mm() / self.tree.radius;
        if self.taken.insert((cell.x as i32, cell.y as i32)) {
            self.push(position, overhang, radius, under_tip, dense);
        }
    }

    fn push(
        &mut self,
        position: Point,
        overhang: &Arc<MultiPolygon>,
        radius: f64,
        under_tip: bool,
        dense: bool,
    ) -> &mut Node {
        let gap = self.tree.gap;
        let interface = if dense { self.tree.object.config.support.support_interface_top_layers } else { 0 };
        self.nodes.push(Node {
            position,
            radius,
            under_tip,
            // The first node stands for the gap.
            level: -i32::from(gap > 0.0),
            interface,
            to_bed: true,
            height: gap,
            print_z: self.print_z,
            overhang: overhang.clone(),
            ..Node::default()
        });
        self.nodes.last_mut().expect("just added")
    }

    /// Tips at corners, along the outlines, and inside on a grid.
    fn cover(&mut self, overhang: MultiPolygon, grid: &[Point], under_tip: bool) {
        let Some(area) = overhang.iter().next() else { return };
        let dense = !under_tip && units_to_mm(units_to_mm(area.area())) > LEAST_INTERFACE;
        let bounds = area.bounds();
        let radius = (bounds.size().length_mm() / 2.0).clamp(MIN_RADIUS, self.tree.radius);
        let spread = mm_to_units_f64(self.tree.object.config.support.tree_support_branch_distance);
        let shared = Arc::new(overhang.clone());
        let contour = area.contour();
        for i in 0..contour.len() {
            let (before, corner, after) = (
                contour[(i + contour.len() - 1) % contour.len()],
                contour[i],
                contour[(i + 1) % contour.len()],
            );
            let (a, b) = ((corner - before).normalized(), (corner - after).normalized());
            if a.dot(b) > -0.7 {
                self.add(corner, &shared, radius, under_tip, dense);
            }
        }
        for ring in area.outlines() {
            walk(ring, spread, |p| self.add(p, &shared, radius, under_tip, dense));
        }
        if under_tip {
            return;
        }
        let inner = overhang.offset(-mm_to_units_f64(self.tree.radius));
        if inner.is_empty() {
            return;
        }
        let edges = SegmentTree::from(&inner);
        for &p in grid.iter().filter(|&&p| bounds.contains(p)) {
            if edges.contains(p) {
                self.add(p, &shared, radius, false, dense);
            }
        }
    }
}

/// Visits points along a closed outline, `spacing` apart, beginning after its lowest point.
///
/// Where to begin does not matter, but this is where outlines happen to begin in the reference.
fn walk(ring: &Ring, spacing: f64, mut visit: impl FnMut(Point)) {
    let lowest = (0..ring.len()).max_by_key(|&i| {
        let after = ring[(i + 1) % ring.len()];
        (std::cmp::Reverse(ring[i].y), after.y > ring[i].y)
    });
    let first = lowest.map_or(0, |i| i + 1);
    let mut next = 0.0;
    let mut start = 0.0;
    for edge in ring.segments().cycle().skip(first).take(ring.len()) {
        let length = (edge.b - edge.a).length();
        while next < start + length {
            visit(edge.a.lerp(edge.b, (next - start) / length));
            next += spacing.max(1.0);
        }
        start += length;
    }
}

impl Tree<'_> {
    /// Tips of all branches, by the object layer below the overhang.
    // Orca: TreeSupport.cpp::TreeSupport::generate_contact_points
    pub fn tips(
        &self,
        overhangs: &[Overhangs],
        below: &[MultiPolygon],
        forest: &mut Forest,
    ) -> Result<Vec<Vec<NodeId>>, SliceError> {
        let layers = self.object.plan.layers();
        let skipped = (self.gap / self.object.slicing.layer_height - 1e-6).ceil() as usize + 1;
        if layers.len() <= skipped + 1 {
            return Ok(vec![Vec::new(); layers.len()]);
        }
        let grid = &self.grid();
        let found = self.job.par_layers(Step::Support, layers.len(), |id| {
            let layer = id.index();
            let enforced = self.input.enforced_points.get(layer).map_or(&[][..], Vec::as_slice);
            let overhangs = &overhangs[layer];
            let mut tips = Tips {
                tree: self,
                print_z: layers[layer].bottom_z(),
                taken: HashSet::new(),
                nodes: Vec::new(),
            };
            if layer == 0 {
                return Ok(tips.nodes);
            }
            for area in overhangs.areas.iter().chain(overhangs.enforced.iter()) {
                let area: MultiPolygon = area.merged();
                if self.hybrid && area.area() > mm_to_units_f64(mm_to_units_f64(LARGE_OVERHANG)) {
                    // Branches grow from the object, up to where columns can stand.
                    let branches = area.intersection(&below[layer - 1]).offset(mm_to_units_f64(self.radius));
                    let columns = area.difference(&branches);
                    if columns.area() > mm_to_units_f64(mm_to_units_f64(LARGE_OVERHANG)) {
                        for column in columns.iter() {
                            let bounds = column.bounds();
                            let radius = bounds.size().length_mm() / 2.0;
                            let overhang = Arc::new(column.merged());
                            tips.push(bounds.center(), &overhang, radius, false, true).kind =
                                NodeKind::Column;
                        }
                        for part in branches.iter() {
                            tips.cover(part.merged(), grid, false);
                        }
                        continue;
                    }
                }
                tips.cover(area, grid, false);
            }
            for area in overhangs.under_tips.iter() {
                tips.cover(area.merged(), grid, true);
            }
            let nothing = Arc::new(MultiPolygon::new());
            for &(point, direction) in enforced {
                let count = tips.nodes.len();
                tips.add(point, &nothing, 0.0, true, true);
                if tips.nodes.len() > count {
                    tips.nodes[count].direction = direction;
                }
            }
            Ok(tips.nodes)
        })?;
        let mut out: Vec<Vec<NodeId>> = found
            .into_vec()
            .into_iter()
            .skip(1)
            .map(|nodes| nodes.into_iter().map(|n| forest.add(n)).collect())
            .collect();
        out.push(Vec::new());
        Ok(out)
    }

    /// Points for tips inside of overhangs, turned so that they do not line up with the object.
    fn grid(&self) -> Vec<Point> {
        let support = &self.object.config.support;
        let step = mm_to_units_f64(support.tree_support_branch_distance.max(support.max_bridge_length / 2.0))
            .max(1.0);
        let turn = Rotation::new(22.0_f64.to_radians());
        // The center of the model, not that of its layers.
        let bounds = self.object.bounds;
        if bounds.is_empty() {
            return Vec::new();
        }
        let size = bounds.max.as_f64().abs().max(bounds.min.as_f64().abs()) * 2.0;
        let unit = turn.apply(DVec2::X);
        let half = DVec2::new(size.x * unit.x + size.y * unit.y, size.x * unit.y + size.y * unit.x) / 2.0;
        let mut out = Vec::new();
        let mut x = -half.x;
        while x < half.x {
            let mut y = -half.y;
            while y < half.y {
                let p = Point::from_f64(turn.apply(DVec2::new(x, y)));
                if bounds.contains(p) {
                    out.push(p);
                }
                y += step;
            }
            x += step;
        }
        out
    }
}

/// `v` made `length` mm long, or as it is if that is not possible.
// Orca: TreeSupport.cpp::normal
pub fn with_length(v: DVec2, length: f64) -> Vector {
    let now = v.length();
    if now < 10.0 { Vector::from_f64(v) } else { Vector::from_f64(v * (mm_to_units_f64(length) / now)) }
}
