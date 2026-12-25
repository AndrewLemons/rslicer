use std::collections::{HashMap, HashSet};

use rayon::prelude::*;
use rslicer_geometry::{
    AreaOps, Join, Keep, MultiPolygon, Point, Polygon, Polyline, Rect, glam::DVec2, mm_to_units_f64,
    units_to_mm,
};
use rslicer_print::SliceError;

use super::obstacles::{BLOCK, Obstacles, Pace};
use super::reach::Element;
use super::{Organic, TINY};
use crate::overhang::Overhangs;
use crate::stack::Kind;
use crate::util::add;

/// Interfaces smaller than this, in square units, are left to the tips.
// Orca: TreeSupportCommon.hpp minimum_roof_area
const LEAST_ROOF: f64 = 1e10;
/// Floating parts stand on slightly more than their own area, by this in mm.
const TIP_MARGIN: f64 = 0.2;
/// Radius in mm around points on painted vertical faces.
const POINT_RADIUS: f64 = 0.5;
/// Obstacles count as this much wider, in mm, so that points on the edge of an area are not inside of them.
const SLACK: f64 = 0.005;
const CUT: Join = Join::Miter { limit: 2.0 };

/// Where a branch can go from a point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// To the bed, and whether that is without passing narrow holes.
    Bed { safe: bool },
    /// To where it can stand on the object.
    Ledge { safe: bool },
    /// Somewhere on the object.
    Anywhere,
}

/// Where a branch ends.
#[derive(Clone, Debug)]
pub struct Tip {
    pub level: usize,
    pub point: Point,
    pub route: Route,
    /// Levels over which it should go straight down, as it carries interface or is part of it.
    pub hold: usize,
    /// How many dense layers are above it.
    pub under_roof: usize,
}

/// Dense areas on branches, by level and how many dense layers are above.
#[derive(Debug)]
pub struct Roofs(Vec<Vec<(usize, MultiPolygon)>>);

impl Roofs {
    pub fn new(levels: usize) -> Self {
        Self(vec![Vec::new(); levels])
    }

    pub fn push(&mut self, level: usize, depth: usize, area: MultiPolygon) {
        if !area.is_empty() {
            self.0[level].push((depth, area));
        }
    }

    pub fn at(&self, level: usize) -> &[(usize, MultiPolygon)] {
        &self.0[level]
    }
}

/// Tips and dense layers under the overhangs of one level.
#[derive(Default)]
struct Found {
    roofs: Vec<(usize, usize, MultiPolygon)>,
    tips: Vec<Tip>,
}

impl Organic<'_> {
    /// What is to be supported at each level.
    pub fn overhangs(&self, found: Vec<Overhangs>) -> Vec<MultiPolygon> {
        let mut out = vec![MultiPolygon::new(); self.raft];
        out.extend(found.into_iter().enumerate().map(|(layer, overhangs)| {
            let mut area = overhangs.areas;
            add(&mut area, overhangs.enforced);
            if !overhangs.under_tips.is_empty() {
                add(&mut area, overhangs.under_tips.offset(mm_to_units_f64(TIP_MARGIN)));
            }
            let points = self.input.enforced_points.get(layer).map_or(&[][..], Vec::as_slice);
            let circles: Vec<Polygon> = points.iter().map(|p| circle(p.0, POINT_RADIUS)).collect();
            if !circles.is_empty() && layer > 0 {
                area = area.union(&circles);
            }
            area
        }));
        out
    }

    /// How a dense layer is printed that has this many others above.
    // Orca: TreeSupportCommon.hpp::InterfacePlacer::add_roof_unguarded
    pub fn roof_kind(&self, depth: usize) -> Kind {
        let top = &self.params.top;
        // There is at least one layer of the interface's filament below the contact layer.
        let dense =
            (top.layers - top.base_layers.min(top.layers)).saturating_sub(usize::from(top.base_layers > 0));
        match depth {
            0 => Kind::TopContact,
            d if d <= dense => Kind::TopInterface,
            _ => Kind::BaseInterface,
        }
    }

    /// The raft's highest layer, which carries all of the object.
    // Orca: TreeSupport3D.cpp::generate_raft_contact
    pub fn add_raft_contact(&self, roofs: &mut Roofs) {
        let Some(raft) = self.object.slicing.raft else { return };
        let level = self.levels[..self.raft]
            .iter()
            .rposition(|l| l.print_z <= raft.contact_top + rslicer_geometry::EPSILON_MM)
            .unwrap_or(0);
        let island = self.input.island(0);
        let expansion = self.object.config.support.raft_expansion;
        let area = if expansion > 0.0 { island.offset(mm_to_units_f64(expansion)) } else { island.clone() };
        roofs.push(level, 0, area);
    }

    /// Adds tips at the levels of a block, and the dense layers on them.
    // Orca: TreeSupport3D.cpp::generate_initial_areas
    pub fn tips(
        &self,
        block: usize,
        obstacles: &Obstacles,
        overhangs: &[MultiPolygon],
        roofs: &mut Roofs,
        branches: &mut [Vec<Element>],
    ) -> Result<(), SliceError> {
        let gap = self.levels_above + 1;
        let lowest = self.object.slicing.raft.map_or(1, |r| r.layers() as usize).saturating_sub(1).max(1);
        let raft_contact = roofs.0[..self.raft].iter().flatten().next().map(|r| r.1.clone());
        let levels = (block * BLOCK + 1).max(lowest)..((block + 1) * BLOCK + 1).min(branches.len());
        let found: Vec<Found> = levels
            .into_par_iter()
            .filter(|level| overhangs.get(level + gap).is_some_and(|o| !o.is_empty()))
            .map(|level| {
                self.job.check()?;
                Ok(self.under(&overhangs[level + gap], level, obstacles))
            })
            .collect::<Result<_, SliceError>>()?;
        // Tips this close to each other would be the same branch.
        let cell = mm_to_units_f64(self.tip_radius / 10.0).max(1.0) as i32;
        let mut taken = HashSet::new();
        for found in found {
            for (level, depth, area) in found.roofs {
                roofs.push(level, depth, area);
            }
            for tip in found.tips {
                let on_raft =
                    tip.level == lowest && raft_contact.as_ref().is_some_and(|r| r.contains(tip.point));
                if tip.level >= lowest
                    && !on_raft
                    && taken.insert((tip.level, tip.point.x / cell, tip.point.y / cell))
                {
                    branches[tip.level].push(Element::tip(self, &tip));
                }
            }
        }
        Ok(())
    }

    /// Places tips and dense layers for one overhang, beginning at `level`.
    fn under(&self, overhang: &MultiPolygon, level: usize, obstacles: &Obstacles) -> Found {
        let line = self.params.line_width;
        let mut found = Found::default();
        // What is too close to the object for a tip is held by the edge of one next to it.
        let reach = (self.tip_radius - line / 2.0).max(0.0) + line / 2.0;
        let forbidden = self.forbidden(obstacles, level, overhang.bounds().inflated(mm_to_units_f64(reach)));
        let mut regular = overhang.difference(&forbidden);
        let mut rest =
            overhang.difference(&regular.offset(mm_to_units_f64(line / 2.0))).intersection(&forbidden);
        let steps = (reach / (line / 4.0)).ceil().max(1.0);
        for i in 1..=steps as usize {
            if rest.is_empty() {
                break;
            }
            let by = mm_to_units_f64(reach * i as f64 / steps);
            rest = rest.difference(&regular.offset(1.5 * by));
            regular = regular.union(&rest.offset(by).difference(&forbidden));
        }
        let layers = self.params.top.layers;
        if layers > 0 {
            let roofs = overhang.difference(&forbidden);
            regular = regular.difference(&roofs.snug());
            for part in roofs.iter().filter(|p| p.area() > TINY) {
                self.cover(part.merged(), level, true, obstacles, &mut found);
            }
        }
        for part in regular.iter().filter(|p| p.area() > TINY) {
            self.cover(part.merged(), level, false, obstacles, &mut found);
        }
        found
    }

    /// Where tips cannot be. Only right in one place.
    fn forbidden(&self, obstacles: &Obstacles, level: usize, place: Rect) -> MultiPolygon {
        let area = if self.on_bed_only {
            obstacles.avoid(self.tip_radius, level, Pace::Fast, true, true)
        } else {
            obstacles.collision(self.tip_radius, level, true)
        };
        area.near(place, mm_to_units_f64(2.0 * SLACK)).offset_with(mm_to_units_f64(SLACK), CUT)
    }

    // Orca: TreeSupport3D.cpp::sample_overhang_area
    fn cover(&self, area: MultiPolygon, top: usize, roofed: bool, obstacles: &Obstacles, out: &mut Found) {
        let layers = self.params.top.layers;
        let line = self.params.line_width;
        let mut area = area;
        let mut depth = 0;
        while roofed && depth < layers && top > depth {
            let next = area.difference(&self.forbidden(obstacles, top - depth - 1, area.bounds()));
            if next.area() < LEAST_ROOF {
                break;
            }
            out.roofs.push((top - depth, depth, std::mem::replace(&mut area, next)));
            depth += 1;
        }
        if roofed && depth >= top {
            out.roofs.push((0, depth.min(layers), area));
            return;
        }
        let level = top - depth;

        let rate = self.object.config.support.tree_support_top_rate.0.max(1.0) / 100.0;
        let apart = line / rate + (2.0 * self.tip_radius - line).max(0.0);
        let interface = self.params.interface_flow.spacing() / self.params.top.density;
        let turn = if level % 2 == 1 { -1.0 } else { 1.0 } * std::f64::consts::FRAC_PI_4;
        let (spacing, angle) = if depth > 0 {
            // Every line of the interface has to lie on a tip.
            (interface.max(2.0 * self.tip_radius), self.params.interface_angle + turn)
        } else {
            let distance = self.object.config.support.tree_support_branch_distance_organic;
            (self.params.base_flow.spacing() + distance, self.params.base_angle)
        };
        // Without a roof the tips have to be one.
        let along = match (roofed, depth) {
            (true, 0) => self.tip_radius / 2.0,
            (true, _) => apart,
            // There is no interface to spread the load.
            (false, _) => 0.9 * apart,
        };
        let mut points = spread(&hatch(&area, mm_to_units_f64(spacing), angle), mm_to_units_f64(along));
        let outline: f64 = area.rings().map(|r| units_to_mm(r.length())).sum();
        let least = ((outline / apart) as usize).clamp(1, 3);
        if points.len() <= least {
            points.clear();
            let inner = area.offset_with(-mm_to_units_f64(line / 2.2), CUT);
            let lost = || area.difference(&inner.offset(mm_to_units_f64(line.max(apart))));
            let edge = if inner.is_empty() || lost().area() > TINY { &area } else { &inner };
            for ring in edge.rings() {
                sample(&ring.open_at(0), mm_to_units_f64(apart), least, &mut points);
            }
        }
        let mut points: Vec<(Point, Route)> =
            points.into_iter().filter_map(|p| Some((p, self.route(obstacles, p, level)?))).collect();

        let widened = if self.widens_tips() { layers - depth } else { 0 };
        let mut under_roof = depth;
        let tip = |(point, route): (Point, Route), under_roof: usize, hold: usize| Tip {
            level: top - under_roof,
            point,
            route,
            hold,
            under_roof,
        };
        for _ in 0..widened {
            let level = top - under_roof;
            if level < 1 || points.is_empty() {
                break;
            }
            let (kept, stuck): (Vec<_>, Vec<_>) = points
                .into_iter()
                .partition(|p| self.route(obstacles, p.0, level - 1).is_some_and(|r| r.is_as_good(p.1)));
            out.tips.extend(stuck.into_iter().map(|p| tip(p, under_roof, layers - under_roof)));
            let circles: Vec<Polygon> = kept.iter().map(|p| circle(p.0, self.tip_radius)).collect();
            if level == 1 {
                out.roofs.push((level, under_roof, circles.merged()));
                points = Vec::new();
                break;
            }
            out.roofs.push((level, under_roof, circles.merged()));
            points = kept;
            under_roof += 1;
        }
        out.tips.extend(points.into_iter().map(|p| tip(p, under_roof, layers.saturating_sub(under_roof))));
    }

    /// The best way down.
    // Orca: TreeSupport3D.cpp::get_avoidance_status
    fn route(&self, obstacles: &Obstacles, p: Point, level: usize) -> Option<Route> {
        let radius = self.tip_radius;
        let free = |pace, to_bed| !obstacles.avoid(radius, level, pace, to_bed, true).contains(p);
        if free(Pace::Safe, true) {
            Some(Route::Bed { safe: true })
        } else if free(Pace::Fast, true) {
            Some(Route::Bed { safe: false })
        } else if self.on_bed_only {
            None
        } else if free(Pace::Safe, false) {
            Some(Route::Ledge { safe: true })
        } else if free(Pace::Fast, false) {
            Some(Route::Ledge { safe: false })
        } else {
            (!obstacles.collision(radius, level, true).contains(p)).then_some(Route::Anywhere)
        }
    }
}

impl Route {
    /// Whether a branch loses nothing by going this way instead.
    fn is_as_good(self, other: Self) -> bool {
        let rank = |route: Self| match route {
            Self::Bed { .. } => 2,
            Self::Ledge { .. } => 1,
            Self::Anywhere => 0,
        };
        rank(self) >= rank(other)
    }
}

/// A circle of `radius` mm.
pub fn circle(center: Point, radius: f64) -> Polygon {
    let shift = center - Point::ZERO;
    Polygon::regular(mm_to_units_f64(radius), 25).iter().map(|&p| p + shift).collect()
}

/// Parallel lines through an area, connected into long ones where they follow each other.
fn hatch(area: &MultiPolygon, spacing: f64, angle: f64) -> Vec<Polyline> {
    let bounds = area.bounds();
    let (along, across) = (DVec2::from_angle(angle), DVec2::from_angle(angle).perp());
    let reach = bounds.corners().map(|p| (p.as_f64().dot(along), p.as_f64().dot(across)));
    let range = |values: [f64; 4]| {
        values.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), &v| (a.min(v), b.max(v)))
    };
    let (from, to) = range(reach.map(|r| r.0));
    let (low, high) = range(reach.map(|r| r.1));
    let rows = (low / spacing).ceil() as i64..=(high / spacing).floor() as i64;
    let lines: Vec<Polyline> = rows
        .map(|row| {
            let base = across * (row as f64 * spacing);
            [base + along * from, base + along * to].map(Point::from_f64).into_iter().collect()
        })
        .collect();
    let mut out: Vec<Vec<Point>> = Vec::new();
    for piece in area.clip_paths(lines.iter().map(|l| &**l), Keep::Inside) {
        let (Some(&first), Some(&last)) = (piece.first(), piece.last()) else { continue };
        match out.last_mut() {
            Some(open) => {
                let end = open[open.len() - 1];
                let (near, far) =
                    if end.distance(first) < end.distance(last) { (first, last) } else { (last, first) };
                if end.distance(near) < 2.0 * spacing {
                    open.extend([near, far]);
                } else {
                    out.push(vec![first, last]);
                }
            }
            None => out.push(vec![first, last]),
        }
    }
    out.into_iter().map(Polyline::from).collect()
}

/// Points on the paths that are `distance` units from each other, as many as fit. Every path gets one.
// Orca: TreeSupport3D.cpp::ensure_maximum_distance_polyline
fn spread(paths: &[Polyline], distance: f64) -> Vec<Point> {
    let distance = distance.max(1.0);
    let cell =
        |p: Point| ((f64::from(p.x) / distance).floor() as i32, (f64::from(p.y) / distance).floor() as i32);
    let mut taken: HashMap<(i32, i32), Vec<Point>> = HashMap::new();
    let mut out = Vec::new();
    for path in paths {
        let length: f64 = path.windows(2).map(|w| w[0].distance(w[1])).sum();
        if length < 2.0 * distance {
            sample(path, distance, 1, &mut out);
            continue;
        }
        for edge in path.windows(2) {
            let steps = (edge[0].distance(edge[1]) / (distance / 8.0)).ceil().max(1.0);
            for i in 0..=steps as usize {
                let p = edge[0].lerp(edge[1], i as f64 / steps);
                let (x, y) = cell(p);
                let near = (x - 1..=x + 1).flat_map(|x| (y - 1..=y + 1).map(move |y| (x, y)));
                let mut near = near.filter_map(|c| taken.get(&c)).flatten();
                if near.all(|q| q.distance(p) >= distance) {
                    taken.entry((x, y)).or_default().push(p);
                    out.push(p);
                }
            }
        }
    }
    out
}

/// Points along a path, both ends included and `distance` units apart or slightly more. Short paths get one in the middle,
/// or at least `least` ones, closer to each other.
fn sample(path: &[Point], distance: f64, least: usize, out: &mut Vec<Point>) {
    let Some(&first) = path.first() else { return };
    let length: f64 = path.windows(2).map(|w| w[0].distance(w[1])).sum();
    let closed = path.last() == Some(&first);
    let count = if length < 2.0 * distance && least <= 1 {
        1
    } else {
        (length / distance) as usize + usize::from(!closed)
    };
    let count = count.max(least).max(1);
    let (step, mut next) = match count {
        1 => (length, length / 2.0),
        _ if closed => (length / count as f64, 0.0),
        _ => (length / (count - 1) as f64, 0.0),
    };
    let mut left = count;
    let mut done = 0.0;
    for edge in path.windows(2) {
        let size = edge[0].distance(edge[1]);
        while left > 0 && next <= done + size && size > 0.0 {
            out.push(edge[0].lerp(edge[1], (next - done) / size));
            next += step;
            left -= 1;
        }
        done += size;
    }
    if left > 0 {
        out.push(path[path.len() - 1]);
    }
}
