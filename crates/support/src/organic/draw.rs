use std::f64::consts::PI;

use rayon::prelude::*;
use rslicer_config::Step;
use rslicer_geometry::{
    AreaOps, Cap, Join, MultiPolygon, Path, Point, Polygon, Rect, Ring, SegmentTree, glam::DVec2,
    mm_to_units_f64, stroke, units_to_mm,
};
use rslicer_print::SliceError;

use super::reach::Element;
use super::tips::Roofs;
use super::{Level, Organic, TINY};
use crate::stack::{Kind, Slab, Stack};
use crate::util::{cut, cut_locally, smooth_outward};

/// Outlines of branches may be off by this much, in mm.
const ERROR: f64 = 0.015;
/// A branch that ends in the air is led down by up to this many times its radius.
const LONGEST_REACH: f64 = 5.0;

/// Branches are linked if no more than this is between them, in mm. Right below interface there are many tips next to each
/// other, and the nozzle would retract on the way to each.
const LONGEST_LINK: f64 = 1.0;

/// What branches and the object are at one level.
#[derive(Default)]
struct Cut {
    branches: MultiPolygon,
    /// Branches that are printed as interface, by how many dense layers are above.
    roofs: Vec<(usize, MultiPolygon)>,
}

/// The end of a branch on the object.
struct Foot {
    level: usize,
    /// Where the lowest part stands. Interface goes on top.
    contact: MultiPolygon,
    /// More of the branch, from the level below down.
    more: Vec<MultiPolygon>,
}

impl Organic<'_> {
    /// Cuts the branches at all levels.
    // Orca: TreeSupport3D.cpp::organic_draw_branches
    pub fn draw(&self, branches: &[Vec<Element>], roofs: Roofs) -> Result<Stack, SliceError> {
        let feet = self.feet(branches)?;
        let mut extra: Vec<Vec<&MultiPolygon>> = vec![Vec::new(); branches.len()];
        let mut stands: Vec<Vec<&MultiPolygon>> = vec![Vec::new(); branches.len()];
        for foot in &feet {
            for (i, area) in foot.more.iter().enumerate() {
                extra[foot.level - 1 - i].push(area);
            }
            if !foot.contact.is_empty() {
                // It is what the branch stands on, so interface starts with the lowest layer of the branch.
                stands[foot.level - foot.more.len() - 1].push(&foot.contact);
            }
        }
        let layers = self.job.par_layers(Step::Support, self.levels.len(), |id| {
            let index = id.index();
            let level = self.levels[index];
            let mut shapes = if index < branches.len() { self.cut(branches, index) } else { Cut::default() };
            if index < branches.len() && !extra[index].is_empty() {
                shapes.branches = shapes.branches.union(&extra[index]);
            }
            let mut dense: [Vec<&MultiPolygon>; 3] = Default::default();
            for (depth, area) in roofs.at(index).iter().chain(&shapes.roofs) {
                let i = match self.roof_kind(*depth) {
                    Kind::TopContact => 0,
                    Kind::TopInterface => 1,
                    _ => 2,
                };
                dense[i].push(area);
            }
            let slab = |kind: Kind, area: MultiPolygon| Slab {
                area,
                ..Slab::new(kind, level.bottom_z, level.print_z)
            };
            let mut base = MultiPolygon::new();
            if !shapes.branches.is_empty() {
                base = smooth_outward(&shapes.branches, mm_to_units_f64(self.params.line_width));
                base = base.simplify(mm_to_units_f64(ERROR));
            }
            let contact = dense[0].merged();
            let mut stand = stands.get(index).map_or_else(MultiPolygon::new, |s| s.merged());
            cut(&mut base, &contact);
            cut(&mut stand, &contact);
            Ok([
                slab(Kind::Branch, base),
                slab(Kind::BottomContact, stand),
                slab(Kind::TopContact, contact),
                slab(Kind::TopInterface, dense[1].merged()),
                slab(Kind::BaseInterface, dense[2].merged()),
            ])
        })?;
        let mut stack = Stack::default();
        for slabs in layers.into_vec() {
            for slab in slabs {
                if slab.area.is_empty() {
                    continue;
                }
                match slab.kind {
                    Kind::BottomContact => stack.bottom_contacts.push(slab),
                    Kind::TopContact => {
                        stack.overhangs.push(slab.area.clone());
                        stack.top_contacts.push(slab);
                    }
                    Kind::TopInterface => stack.interfaces.push(slab),
                    Kind::BaseInterface => stack.base_interfaces.push(slab),
                    _ => stack.base.push(slab),
                }
            }
        }
        Ok(stack)
    }

    /// The branches at one level, without the object.
    fn cut(&self, branches: &[Vec<Element>], index: usize) -> Cut {
        let mut shapes: Vec<Polygon> = Vec::new();
        let mut roofs: Vec<(usize, Vec<Polygon>)> = Vec::new();
        for element in &branches[index] {
            let Some(shape) = self.section(branches, index, element) else { continue };
            let state = &element.state;
            if state.is_roof() && state.roof_depth <= self.params.top.layers {
                match roofs.iter_mut().find(|r| r.0 == state.roof_depth) {
                    Some(roof) => roof.1.push(shape),
                    None => roofs.push((state.roof_depth, vec![shape])),
                }
            } else {
                shapes.push(shape);
            }
        }
        // Where branches meet, they are filled up like by a sphere.
        let middle = middle(self.levels[index]);
        for level in (0..index).rev() {
            let up = middle - self.levels[level].print_z;
            let mut reaches = false;
            for element in &branches[level] {
                let radius = self.drawn_radius(&element.state);
                reaches |= radius > up;
                if let Some(point) =
                    element.point.filter(|_| element.parents.len() > 1 && radius > up + ERROR)
                {
                    shapes.push(circle(point, (radius * radius - up * up).sqrt()));
                }
            }
            if !reaches {
                break;
            }
        }
        let object = self.collision(0.0, index, true);
        let trim = |shapes: &[Polygon]| {
            let mut area = shapes.merged();
            if area.is_empty() {
                return area;
            }
            let links = links(&area, mm_to_units_f64(LONGEST_LINK));
            if !links.is_empty() {
                let paths = links.iter().map(|l| &l[..]);
                // Wide enough for a line there and one back.
                let radius = mm_to_units_f64(self.params.line_width);
                let links = stroke(paths.map(Path::new), radius, Join::Square, Cap::Square);
                area = area.union(&links);
            }
            self.on_bed(cut_locally(&area, &object)).without_small(TINY)
        };
        let roofs = roofs.into_iter().map(|(depth, shapes)| (depth, trim(&shapes))).collect();
        Cut { branches: trim(&shapes), roofs }
    }

    /// A branch at one level: a slanted cylinder, cut flat.
    // Orca: TreeSupport3D.cpp::extrude_branch
    fn section(&self, branches: &[Vec<Element>], index: usize, element: &Element) -> Option<Polygon> {
        let point = element.point?;
        let radius = self.drawn_radius(&element.state);
        let below = element.child.and_then(|c| {
            let below = &branches[index - 1][c as usize];
            Some((below.point?, self.drawn_radius(&below.state)))
        });
        let Some((lower, lower_radius)) = below else {
            // Feet on the bed are flat, others round.
            let half = if index == 0 { 0.0 } else { self.levels[index].height() / 2.0 };
            return (radius > half).then(|| circle(point, (radius * radius - half * half).sqrt()));
        };
        let lean = (point - lower).to_mm() / self.levels[index].height();
        let center = point.midpoint(lower).as_f64();
        let radius = mm_to_units_f64(f64::midpoint(radius, lower_radius));
        let sides = sides(units_to_mm(radius));
        if lean.length_squared() < 1e-4 {
            return Some(circle(point.midpoint(lower), units_to_mm(radius)));
        }
        // Where a branch joins a much thicker one it can be almost level.
        let shift = (point - lower).length() / 2.0;
        let long = lean.normalize() * (1.0 + lean.length_squared()).sqrt().min(1.0 + shift / radius);
        let wide = lean.normalize().perp();
        let corner = |i: usize| {
            let turn = DVec2::from_angle(i as f64 / sides as f64 * 2.0 * PI);
            Point::from_f64(center + (long * turn.x + wide * turn.y) * radius)
        };
        Some((0..sides).map(corner).collect())
    }

    /// Lets branches on the object stand on something.
    fn feet(&self, branches: &[Vec<Element>]) -> Result<Vec<Foot>, SliceError> {
        let ends: Vec<(usize, &Element)> = branches
            .iter()
            .enumerate()
            .skip(1)
            .flat_map(|(level, elements)| elements.iter().map(move |e| (level, e)))
            .filter(|(level, e)| {
                e.point.is_some() && e.child.is_none_or(|c| branches[level - 1][c as usize].point.is_none())
            })
            .collect();
        let interface = self.params.bottom.layers > 0;
        let foot = |(level, element): (usize, &Element)| {
            self.job.check()?;
            let Some(shape) = self.section(branches, level, element) else {
                return Ok(Foot { level, contact: MultiPolygon::new(), more: Vec::new() });
            };
            let place = shape.bounds();
            let mut area = cut_locally(&shape.merged(), &self.collision_near(0.0, level, true, place));
            let mut more = Vec::new();
            let mut lowest = level;
            if !element.state.to_ledge {
                // It has no good place. Lead it down until most of it stands on something.
                let radius = self.drawn_radius(&element.state);
                let least = (0.2 * radius * radius).max(0.5 * self.branch_radius * self.branch_radius);
                let least = PI * mm_to_units_f64(mm_to_units_f64(least));
                let count = (LONGEST_REACH * radius / self.object.slicing.layer_height) as usize;
                let mut rest = area.clone();
                for below in (level.saturating_sub(count)..level).rev() {
                    rest = cut_locally(&rest, &self.collision_near(0.0, below, true, place));
                    if rest.area() < least {
                        break;
                    }
                    more.push(rest.clone());
                    lowest = below;
                }
                area = rest;
                if let Some(last) = more.last() {
                    area.clone_from(last);
                }
            }
            let contact = if interface && lowest > 0 {
                if self.levels_below > 0 {
                    area
                } else {
                    area.intersection(&self.standing_near(0.0, level, place))
                }
            } else {
                MultiPolygon::new()
            };
            Ok(Foot { level, contact, more })
        };
        ends.into_par_iter().map(foot).collect()
    }
}

/// The shortest lines that link areas which are at most `longest` units apart, without closing a circle: the outline of all
/// then still runs around each branch.
fn links(areas: &MultiPolygon, longest: f64) -> Vec<[Point; 2]> {
    let parts: Vec<(Rect, SegmentTree)> =
        areas.iter().map(|a| (a.bounds(), SegmentTree::from_rings([a.contour()]))).collect();
    let contours: Vec<&Ring> = areas.iter().map(|a| a.contour()).collect();
    let mut by_x: Vec<usize> = (0..parts.len()).collect();
    by_x.sort_by_key(|&i| (parts[i].0.min.x, i));
    let mut found: Vec<(f64, usize, usize, [Point; 2])> = Vec::new();
    for (n, &i) in by_x.iter().enumerate() {
        let near = parts[i].0.inflated(longest);
        for &j in by_x[n + 1..].iter().take_while(|&&j| parts[j].0.min.x <= near.max.x) {
            if !near.intersects(parts[j].0) {
                continue;
            }
            let nearest = |from: usize, to: usize| {
                let points = contours[from].iter();
                let ways = points.filter_map(|&p| {
                    let near = parts[to].1.nearest_within(p, longest)?;
                    Some((near.distance, [p, near.point]))
                });
                ways.min_by(|a, b| a.0.total_cmp(&b.0))
            };
            let ways = [nearest(i, j), nearest(j, i)];
            if let Some((distance, way)) = ways.into_iter().flatten().min_by(|a, b| a.0.total_cmp(&b.0)) {
                found.push((distance, i, j, way));
            }
        }
    }
    found.sort_by(|a, b| a.0.total_cmp(&b.0).then((a.1, a.2).cmp(&(b.1, b.2))));
    // Each part names another of its group, or itself.
    let mut group: Vec<usize> = (0..parts.len()).collect();
    let head = |group: &mut Vec<usize>, mut part: usize| {
        while group[part] != part {
            group[part] = group[group[part]];
            part = group[part];
        }
        part
    };
    let mut joined = |i: usize, j: usize| {
        let (a, b) = (head(&mut group, i), head(&mut group, j));
        std::mem::replace(&mut group[b], a) != a
    };
    found.into_iter().filter(|&(_, i, j, _)| joined(i, j)).map(|(.., way)| way).collect()
}

fn middle(level: Level) -> f64 {
    f64::midpoint(level.bottom_z, level.print_z)
}

/// Corners of a circle with a radius in mm.
fn sides(radius: f64) -> usize {
    ((PI / (1.0 - (ERROR / radius).min(1.0)).acos()).ceil() as usize).max(8)
}

fn circle(center: Point, radius: f64) -> Polygon {
    let shift = center - Point::ZERO;
    Polygon::regular(mm_to_units_f64(radius), sides(radius)).iter().map(|&p| p + shift).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A closed circle of branches would be printed as its outline alone, and lose the ones inside.
    #[test]
    fn links_close_no_circle() {
        let spots = [(0, 0), (1500, 0), (1500, 1500), (0, 1500), (4000, 0)];
        let areas = spots.map(|(x, y)| Rect::new(Point::new(x, y), Point::new(x + 1000, y + 1000)).into());
        let areas = <[Polygon; 5]>::merged(&areas);
        let found = links(&areas, 600.0);
        assert_eq!(found.len(), 3, "the last one is too far away: {found:?}");
        assert!(found.iter().all(|[a, b]| a.distance(*b) == 500.0));
        assert_eq!(links(&areas, 400.0).len(), 0);
    }
}
