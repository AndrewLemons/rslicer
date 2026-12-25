//! Prints groups of lines: finds a short way through them, and starts and ends loops at their seams.

use std::cell::OnceCell;
use std::f64::consts::{PI, TAU};
use std::ops::Range;

use rslicer_config::enums::{ScarfSeam, SupportType, WallDirection, WallSequence};
use rslicer_geometry::{
    AreaOps, Path, PathEnds, Point, Ring, Rotation, SegmentTree, UNITS_PER_MM, order_paths,
};
use rslicer_print::{ChainBuf, ChainRef, Order, Role, ScarfParams, SliceError, Toolpaths};

use super::schedule::Unit;
use super::writer::{Site, Writer};
use crate::tools::Source;

/// The nozzle has left the end of a support line when it is this far away, in mm.
const LEFT_END: f64 = 0.2;
/// A scarf joint must not start at the full height.
const MAX_START_RATIO: f64 = 0.99;
/// Radians. Corners closer to straight than this have no inside to move to.
const FLAT: f64 = 0.01;

/// The angle from `a` to `b` around `center`, counterclockwise, in (0, τ].
fn turn(center: Point, a: Point, b: Point) -> f64 {
    let angle = (b - center).angle() - (a - center).angle();
    if angle <= 0.0 { angle + TAU } else { angle }
}

/// The point `distance` units along a chain, or its end.
fn along(buf: &ChainBuf, distance: f64, backwards: bool) -> Point {
    let chain = buf.chain();
    let points = chain.points();
    let at = if backwards { chain.length() - distance } else { distance };
    let otherwise = if backwards { points[0] } else { points[points.len() - 1] };
    buf.at_length(at).map_or(otherwise, |p| p.point)
}

/// A place inside of the wall near its seam, where the nozzle leaves no mark when it is pulled away.
// Orca: WipePathHelpers.cpp::wipe_on_loops_destination
fn inside_seam(buf: &ChainBuf, nozzle: f64, hole: bool, ccw: bool) -> Option<Point> {
    let reach = nozzle.min(buf.chain().length() * 0.25);
    let (mut a, mut b) = (along(buf, reach, false), along(buf, reach, true));
    let start = buf.chain().points()[0];
    if a == b || a == start || b == start {
        return None;
    }
    let mirrored = hole == ccw;
    if mirrored {
        std::mem::swap(&mut a, &mut b);
    }
    let angle = turn(start, a, b) / 3.0;
    if !(FLAT..=TAU / 3.0 - FLAT).contains(&angle) {
        return None;
    }
    let angle = if mirrored { -angle } else { angle };
    Some(along(buf, reach.min(0.2 * nozzle), false).rotated_around(Rotation::new(angle), start))
}

/// The walls of the same region and island.
pub struct Neighbours<'a> {
    walls: Vec<ChainRef<'a>>,
    /// Their lines, made when first needed. An island can have a wall around each of thousands of holes.
    lines: OnceCell<SegmentTree>,
}

impl<'a> Neighbours<'a> {
    pub fn new(walls: Vec<ChainRef<'a>>) -> Self {
        Self { walls, lines: OnceCell::new() }
    }

    fn lines(&self) -> &SegmentTree {
        self.lines.get_or_init(|| SegmentTree::from_paths(self.walls.iter().map(|w| Path::new(w.points()))))
    }

    /// The nearest wall that `accept` allows and how far it is, if that is no more than `reach`.
    fn nearest(&self, p: Point, reach: f64, accept: impl Fn(usize) -> bool) -> Option<(usize, f64)> {
        let lines = self.lines();
        let near = lines.nearest_where(p, reach + 1.0, |segment| accept(lines.locate(segment).0))?;
        let distance = near.point.distance(p);
        (distance <= reach).then(|| (lines.locate(near.segment).0, distance))
    }
}

/// A place next to the start of an outer wall, over the wall inside of it, where a blob does not show.
// Orca: GCode.cpp::GCode::extrude_loop
fn beside_start(buf: &ChainBuf, nozzle: f64, walls: &Neighbours<'_>, hole: bool, ccw: bool) -> Option<Point> {
    let chain = buf.chain();
    let points = chain.points();
    let width = f64::from(chain.path_at(0).style().width) * UNITS_PER_MM;
    let (start, mut b) = (points[0], points[1]);
    let last = points[points.len() - 1];
    let end = if last == start { points[points.len() - 2] } else { last };
    let mut a = end;
    let outside_right = hole != ccw;
    if outside_right {
        std::mem::swap(&mut a, &mut b);
    }
    let angle = turn(start, a, b) / 3.0;
    let angle = if outside_right { -angle } else { angle };
    let way = end - start;
    let to = start + way.with_length(nozzle.min(width));
    let to = to.rotated_around(Rotation::new(angle), start);
    // The wall itself, and at least one more.
    let (first, _) = walls.nearest(to, nozzle, |_| true)?;
    walls.nearest(to, nozzle, |wall| wall != first).map(|_| to)
}

/// A way for wiping that follows an outer wall `offset` units inside of it, in the direction of the loop. `None` where no
/// inner wall lies next to the end of the loop, as then there is nothing hot to wipe over.
// Orca: WipePathHelpers.cpp::offset_wipe_path_toward_support
fn inward_wipe(
    buf: &ChainBuf,
    walls: &Neighbours<'_>,
    offset: f64,
    reach: f64,
    hole: bool,
    ccw: bool,
) -> Option<Vec<Point>> {
    let points = buf.chain().points();
    let end = points[points.len() - 1];
    let mut ring: Vec<Point> = points.to_vec();
    if !ccw {
        ring.reverse();
    }
    let is_inner = |wall: usize| walls.walls[wall].path_at(0).role() == Role::InnerWall;
    let nearest = |p: Point, reach: f64| walls.nearest(p, reach, is_inner).map(|(_, distance)| distance);
    // A wall farther away than all this would not be next to the start of the way either.
    let offset = offset.min(nearest(end, reach + 4.0 * offset)?);
    if offset <= rslicer_geometry::EPSILON as f64 {
        return None;
    }
    let area = Ring::new(&ring).offset(if hole { offset } else { -offset });
    let closest = area.rings().filter_map(|r| {
        let (i, _, p) = r
            .segments()
            .enumerate()
            .map(|(i, s)| (i, s, s.closest_point(end)))
            .min_by(|(_, _, a), (_, _, b)| a.distance(end).total_cmp(&b.distance(end)))?;
        Some((r, i, p))
    });
    let (ring, i, start) =
        closest.min_by(|(_, _, a), (_, _, b)| a.distance(end).total_cmp(&b.distance(end)))?;
    // At sharp corners the way inside is longer, but not by much, and it leads towards the inner wall.
    if start.distance(end) > 3.0 * offset || nearest(start, reach).is_none() {
        return None;
    }
    let count = ring.len();
    let corner =
        |step: usize| if ccw { ring[(i + 1 + step) % count] } else { ring[(i + count - step) % count] };
    let mut way = vec![end, start];
    way.extend((0..count).map(corner));
    way.push(start);
    way.dedup();
    Some(way)
}

/// How to print a loop.
#[derive(Clone, Copy, Default)]
pub(super) struct RingPlan<'a> {
    /// Its index among the walls of the layer, if it is one.
    pub wall: Option<usize>,
    /// Lies fully on the layer below.
    pub supported: bool,
    /// All walls of the region and island.
    pub walls: Option<&'a Neighbours<'a>>,
    /// mm/s, instead of that of the settings.
    pub speed: Option<f64>,
    /// Near which it starts, if that is not up to the nozzle or a seam.
    pub start: Option<Point>,
}

/// Something that is placed as a whole.
enum Item {
    Chain(usize),
    Groups(Range<usize>),
}

impl Writer<'_> {
    /// Prints lines in the order that needs the least travel, as far as they leave a choice.
    // Orca: GCode.cpp::GCode::extrude_infill, extrude_support
    pub fn lines_by_distance<'s>(
        &mut self,
        toolpaths: impl Fn(Source) -> &'s Toolpaths,
        units: &[&Unit],
        site: impl Fn(&Unit) -> Site<'s>,
    ) -> Result<(), SliceError> {
        let mut items = vec![];
        for (i, unit) in units.iter().enumerate() {
            let toolpaths = toolpaths(unit.source);
            let first = toolpaths.group_at(unit.groups.start);
            if unit.groups.len() == 1 && first.info().order == Order::Any {
                items.extend(first.chain_range().map(|c| (i, Item::Chain(c))));
            } else {
                items.push((i, Item::Groups(unit.groups.clone())));
            }
        }
        let ends: Vec<_> = items
            .iter()
            .map(|(unit, item)| {
                let toolpaths = toolpaths(units[*unit].source);
                match item {
                    Item::Chain(c) => toolpaths.chain_at(*c).ends(),
                    Item::Groups(groups) => {
                        let last = toolpaths.group_at(groups.end - 1).ends().last;
                        PathEnds { last, ..toolpaths.group_at(groups.start).ends() }
                    }
                }
            })
            .collect();
        let Some(&(first, _)) = items.first() else { return Ok(()) };
        let from = self.position_in(&site(units[first]));
        for step in order_paths(&ends, Some(from)) {
            let (unit, item) = &items[step.index];
            let unit = units[*unit];
            let (toolpaths, site) = (toolpaths(unit.source), site(unit));
            match item {
                Item::Chain(c) => self.chain(toolpaths, *c, step.reversed, unit.source, None, &site)?,
                Item::Groups(groups) => {
                    for group in groups.clone() {
                        self.group(toolpaths, group, unit.source, &site)?;
                    }
                }
            }
        }
        Ok(())
    }

    /// Where the nozzle is, relative to the toolpaths.
    fn position_in(&self, site: &Site<'_>) -> Point {
        let p = self.nozzle.last_position();
        Point::new(p.x - site.shift.x as i32, p.y - site.shift.y as i32)
    }

    fn group(
        &mut self,
        toolpaths: &Toolpaths,
        group: usize,
        source: Source,
        site: &Site<'_>,
    ) -> Result<(), SliceError> {
        let group = toolpaths.group_at(group);
        let chains = group.chain_range();
        if group.info().order == Order::Fixed {
            for chain in chains {
                self.chain(toolpaths, chain, false, source, None, site)?;
            }
            return Ok(());
        }
        let ends: Vec<_> = group.chains().map(ChainRef::ends).collect();
        for step in order_paths(&ends, Some(self.position_in(site))) {
            self.chain(toolpaths, chains.start + step.index, step.reversed, source, None, site)?;
        }
        Ok(())
    }

    /// Prints a chain. `walls` are those of the same region and island, if it is one of them.
    pub fn chain(
        &mut self,
        toolpaths: &Toolpaths,
        index: usize,
        reversed: bool,
        source: Source,
        walls: Option<&Neighbours<'_>>,
        site: &Site<'_>,
    ) -> Result<(), SliceError> {
        let chain = toolpaths.chain_at(index);
        let supported = site.object.is_none_or(|(_, around)| around.is_supported(source, index));
        let mut buf = std::mem::take(&mut self.buf);
        buf.load(chain);
        let speed = Self::support_speed(chain, site);
        let result = if chain.is_closed() {
            let wall = (source == Source::Walls).then_some(index);
            self.ring(&mut buf, &RingPlan { wall, supported, walls, speed, start: None }, site)
        } else {
            if reversed {
                buf.reverse();
            }
            self.line(&buf, speed, supported, site)
        };
        self.buf = buf;
        result
    }

    /// Speed of short lines of supports, which would rock a thin tower if they were printed fast.
    fn support_speed(chain: ChainRef<'_>, site: &Site<'_>) -> Option<f64> {
        let role = chain.path_at(0).role();
        let settings = &site.settings;
        let speeds = &settings.region.speed;
        let is_short =
            chain.length() <= speeds.small_support_perimeter_threshold.at(settings.tool) * TAU * UNITS_PER_MM;
        if !role.is_support() || !is_short {
            return None;
        }
        let support = &settings.object.support;
        let base = match role {
            Role::SupportInterface => support.support_interface_speed.at(settings.tool),
            _ => support.support_speed.at(settings.tool),
        };
        let speed = speeds.small_support_perimeter_speed.at(settings.tool);
        let speed = if speed.number() == 0.0 { base * 0.5 } else { speed.over(base) };
        (speed > 0.0).then_some(speed)
    }

    // Orca: GCode.cpp::GCode::extrude_path, extrude_multi_path
    pub fn line(
        &mut self,
        buf: &ChainBuf,
        speed: Option<f64>,
        supported: bool,
        site: &Site<'_>,
    ) -> Result<(), SliceError> {
        let chain = buf.chain();
        for path in chain.paths() {
            self.path(path, speed, supported, site)?;
        }
        let points = chain.points();
        let (first, last) = (points[0], points[points.len() - 1]);
        let is_tree = matches!(
            site.settings.object.support.support_type,
            SupportType::TreeAuto | SupportType::TreeManual
        );
        let far = LEFT_END * UNITS_PER_MM;
        if chain.path_count() == 1 && is_tree && chain.path_at(0).role().is_support() {
            if first.distance(last) <= far {
                self.wipe_over(points.iter().copied(), site);
                return Ok(());
            }
            // Where the line passes its own end, a wipe can go on in the same direction.
            let mut nearest = far;
            let passed = points.iter().position(|p| {
                let distance = p.distance(last);
                nearest = nearest.min(distance);
                nearest < far && distance > nearest
            });
            let from = passed.unwrap_or(points.len()).saturating_sub(1);
            self.wipe_over(points[from..].iter().copied(), site);
        } else {
            self.wipe_over(points.iter().rev().copied(), site);
        }
        Ok(())
    }

    fn wipe_over(&mut self, points: impl Iterator<Item = Point>, site: &Site<'_>) {
        self.nozzle.set_wipe(points.map(|p| p + site.shift));
    }

    /// Prints a loop.
    // Orca: GCode.cpp::GCode::extrude_loop
    pub fn ring(
        &mut self,
        buf: &mut ChainBuf,
        plan: &RingPlan<'_>,
        site: &Site<'_>,
    ) -> Result<(), SliceError> {
        let &RingPlan { wall, supported, walls, speed, start } = plan;
        let settings = site.settings;
        let (region, n) = (settings.region, settings.tool);
        let seam = &region.seam;
        let hole = buf.chain().info().hole;
        let is_spiral = settings.print.spiral.spiral_mode;
        let nozzle_mm = settings.nozzle_diameter;
        let nozzle = nozzle_mm * UNITS_PER_MM;

        let is_ccw = |buf: &ChainBuf| {
            let points = buf.chain().points();
            Ring::new(&points[..points.len() - 1]).is_ccw()
        };
        if is_spiral && !hole {
            let wants_ccw = region.walls.wall_direction == WallDirection::CounterClockwise;
            if is_ccw(buf) != wants_ccw {
                buf.reverse();
            }
        }
        let ccw = is_ccw(buf);

        let from = start.unwrap_or_else(|| self.position_in(site));
        let mut overhang = f64::NEG_INFINITY;
        let mut at = buf.nearest(from, true);
        if let Some(index) = wall.filter(|_| !is_spiral)
            && let Some(seams) = site.object.and_then(|(object, _)| object.seams.as_ref())
            && let Some(place) = site.layer.and_then(|layer| seams.place(layer, index, buf, from))
        {
            (at, overhang) = (Some(place.at), place.overhang);
        }
        if let Some(at) = at {
            buf.start_at(at, rslicer_geometry::EPSILON as f64);
        }

        let role = buf.chain().path_at(0).role();
        let length = buf.chain().length();
        let gap = seam.seam_gap.over(nozzle_mm) * UNITS_PER_MM;
        let in_scope = match seam.seam_slope_type {
            ScarfSeam::None => false,
            ScarfSeam::External => !hole,
            ScarfSeam::All => true,
        };
        let is_wall = role == Role::OuterWall || role == Role::InnerWall && seam.seam_slope_inner_walls;
        let is_first = settings.layer == 0 && !settings.over_raft;
        let mut scarfs = in_scope && is_wall && !is_spiral && !settings.print.belt.belt_printer && !is_first;
        if scarfs && seam.seam_slope_conditional {
            let angle = f64::from(seam.scarf_angle_threshold) / 180.0 * PI;
            scarfs = buf.is_smooth(angle, nozzle);
            let threshold = seam.scarf_overhang_threshold.fraction();
            if threshold > 0.0 {
                let width = match role {
                    Role::OuterWall => region.walls.outer_wall_line_width.over(nozzle_mm),
                    _ => region.walls.inner_wall_line_width.over(nozzle_mm),
                };
                scarfs &= overhang < threshold * width;
            }
        }

        if self.clips_loops && !scarfs {
            buf.clip_end(gap);
            if buf.is_empty() {
                return Ok(());
            }
        }

        let small = region.speed.small_perimeter_threshold.at(n) * TAU * UNITS_PER_MM;
        let mut wall_speed = speed;
        if speed.is_none() && length <= small {
            let outer = region.speed.outer_wall_speed.at(n);
            let own = region.speed.small_perimeter_speed.at(n);
            let own = if own.number() == 0.0 { outer * 0.5 } else { own.over(outer) };
            wall_speed = (own > 0.0).then_some(own);
        }

        let beside = walls.filter(|walls| {
            role == Role::OuterWall && walls.walls.len() > 1 && buf.chain().points().len() > 2
        });
        if seam.wipe_before_external_loop
            && let Some(walls) = beside
            && let Some(beside) = beside_start(buf, nozzle, walls, hole, ccw)
        {
            self.enter_beside(beside, buf, site)?;
        }

        let mut wipe_from = 0;
        if scarfs {
            let height = f64::from(buf.chain().path_at(0).style().height);
            let start = seam.seam_slope_start_height;
            let ratio = if start.is_percent() { start.over(1.0) } else { start.number() / height };
            let full =
                if seam.seam_slope_entire_loop { length } else { seam.seam_slope_min_length * UNITS_PER_MM };
            let ramp = full.min(length);
            let params = ScarfParams {
                length: ramp,
                max_segment: ramp / f64::from(seam.seam_slope_steps.max(1)),
                start_ratio: if ratio >= 1.0 { MAX_START_RATIO } else { ratio },
                gap,
            };
            wipe_from = buf.scarf(&params).map_or(0, |s| s.start);
        }
        for path in buf.chain().paths() {
            let is_plain_wall = path.role().is_wall() && !path.role().is_bridge();
            self.path(path, if is_plain_wall { wall_speed } else { speed }, supported, site)?;
        }

        // The nozzle goes on along the start of the loop while it wipes, but not over the ramp of a scarf joint,
        // which the end of the loop has covered.
        let chain = buf.chain();
        let skipped: usize = chain.paths().take(wipe_from).map(|p| p.points().len() - 1).sum();
        let outer = chain.paths().find(|p| p.role() == Role::OuterWall);
        let inward = outer.filter(|_| seam.wipe_inward && self.nozzle.motion().wipe_distance > 0.0);
        let inward = inward.and_then(|path| {
            let width = f64::from(path.style().width);
            // Unless inner walls come first, only the inner half of this one is there to wipe over.
            let sequence = region.walls.wall_sequence;
            let most = if sequence == WallSequence::InnerOuter { width } else { 0.5 * width };
            let offset = seam.wipe_inward_distance.over(width).min(most) * UNITS_PER_MM;
            inward_wipe(buf, walls?, offset, nozzle.max(width * UNITS_PER_MM), hole, ccw)
        });
        match inward {
            Some(way) => self.wipe_over(way.into_iter(), site),
            None => self.wipe_over(chain.points()[skipped..].iter().copied(), site),
        }

        let ends_outside = chain.path_at(chain.path_count() - 1).role() == Role::OuterWall;
        if seam.wipe_on_loops
            && ends_outside
            && region.walls.wall_loops > 1
            && site.layer.is_some()
            && let Some(inside) = inside_seam(buf, nozzle, hole, ccw)
        {
            self.nozzle.move_dry(inside + site.shift, self.nozzle.z());
        }
        Ok(())
    }

    /// Goes to a place beside the start of a loop, gets the filament ready there and moves to the start.
    fn enter_beside(&mut self, beside: Point, buf: &ChainBuf, site: &Site<'_>) -> Result<(), SliceError> {
        let mut style = buf.chain().path_at(0).style();
        style.dry = true;
        style.flow = 0.0;
        let mut dry = ChainBuf::default();
        if dry.push_path(&style, &[beside, buf.chain().points()[0]], None, None) && !dry.is_empty() {
            self.path(dry.chain().path_at(0), None, true, site)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use rslicer_print::{ChainInfo, Flow, GroupInfo, IslandId, PathStyle, RegionId};

    use super::*;

    fn walls(rings: &[(Role, f64)]) -> Toolpaths {
        let mut out = Toolpaths::new();
        for &(role, half) in rings {
            let style = PathStyle::new(role, &Flow::new(0.45, 0.2, 0.4).unwrap());
            let mut group = out.group(GroupInfo::new(RegionId(0), IslandId(0), Order::Fixed));
            let corners = [(-half, -half), (half, -half), (half, half), (-half, half)];
            let ring: Vec<_> = corners.into_iter().map(|c| Point::from_mm(c.into())).collect();
            group.ring(&style, Ring::new(&ring), ChainInfo::LOOP);
        }
        out
    }

    fn way(rings: &[(Role, f64)], hole: bool, reversed: bool) -> Option<Vec<Point>> {
        let toolpaths = walls(rings);
        let chains: Vec<_> = toolpaths.chains().collect();
        let mut buf = ChainBuf::default();
        buf.load(chains[0]);
        if reversed {
            buf.reverse();
        }
        buf.start_at(buf.nearest(Point::from_mm((0.0, -10.0).into()), true).unwrap(), 10.0);
        buf.clip_end(0.05 * UNITS_PER_MM);
        inward_wipe(&buf, &Neighbours::new(chains), 0.2 * UNITS_PER_MM, 0.45 * UNITS_PER_MM, hole, !reversed)
    }

    #[test]
    fn wipes_inside_of_the_wall_in_its_direction() {
        for reversed in [false, true] {
            let way = way(&[(Role::OuterWall, 10.0), (Role::InnerWall, 9.6)], false, reversed).unwrap();
            let sign = if reversed { -1.0 } else { 1.0 };
            let at = way.iter().map(|p| p.to_mm()).collect::<Vec<_>>();
            assert!((at[1].y + 9.8).abs() < 1e-3 && at[1].x.abs() < 0.1, "{at:?}");
            assert!((at[2].x - sign * 9.8).abs() < 1e-3 && (at[2].y + 9.8).abs() < 1e-3, "{at:?}");
        }
        // The wall around a hole has its neighbor outside.
        let way = way(&[(Role::OuterWall, 10.0), (Role::InnerWall, 10.4)], true, true).unwrap();
        assert!((way[1].to_mm().y + 10.2).abs() < 1e-3);
    }

    #[test]
    fn needs_an_inner_wall_nearby() {
        assert_eq!(way(&[(Role::OuterWall, 10.0)], false, false), None);
        assert_eq!(way(&[(Role::OuterWall, 10.0), (Role::InnerWall, 8.0)], false, false), None);
    }
}
