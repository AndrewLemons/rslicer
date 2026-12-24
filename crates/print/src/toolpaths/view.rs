use std::collections::BTreeMap;

use rslicer_geometry::{
    AreaOps, Cap, Join, MultiPolygon, Path, PathEnds, Point, Segment, UNITS_PER_MM, stroke,
};

use super::{
    ChainInfo, GroupInfo, Lift, NO_ISLAND, PathRecord, PathStyle, Toolpaths, chain_flags, path_flags,
};
use crate::{IslandId, RegionId, Role, Roles};

/// A group of [`Toolpaths`].
#[derive(Clone, Copy, Debug)]
pub struct GroupRef<'a> {
    pub(super) toolpaths: &'a Toolpaths,
    pub(super) index: usize,
}

impl<'a> GroupRef<'a> {
    pub fn info(self) -> GroupInfo {
        let group = &self.toolpaths.groups[self.index];
        GroupInfo {
            region: RegionId(group.region),
            island: (group.island != NO_ISLAND).then_some(IslandId(group.island)),
            order: group.order,
            follows: group.follows,
        }
    }

    /// Indices for [`Toolpaths::chain_at`].
    pub fn chain_range(self) -> std::ops::Range<usize> {
        let groups = &self.toolpaths.groups;
        let end = groups.get(self.index + 1).map_or(self.toolpaths.chains.len(), |g| g.first_chain as usize);
        groups[self.index].first_chain as usize..end
    }

    pub fn chains(self) -> impl ExactSizeIterator<Item = ChainRef<'a>> + DoubleEndedIterator + Clone {
        self.chain_range().map(move |i| self.toolpaths.chain_at(i))
    }

    pub fn roles(self) -> Roles {
        self.chains().fold(Roles::NONE, |set, c| set.union(c.roles()))
    }

    /// Whether all chains are [inner walls](ChainRef::is_inner_wall).
    pub fn is_inner_wall(self) -> bool {
        self.chains().all(ChainRef::is_inner_wall)
    }

    /// Where the group starts and ends, to order it as a whole. Only groups in [`Order::Any`](crate::Order::Any) have parts that can be
    /// placed on their own.
    pub fn ends(self) -> PathEnds {
        let mut chains = self.chains();
        let first = chains.next().expect("groups are never empty").ends();
        let last = chains.next_back().map_or(first, ChainRef::ends);
        PathEnds { first: first.first, last: last.last, reversible: false }
    }
}

/// A chain in [`Toolpaths`] or in a [`ChainBuf`](super::ChainBuf).
#[derive(Clone, Copy, Debug)]
pub struct ChainRef<'a> {
    pub(super) points: &'a [Point],
    pub(super) paths: &'a [PathRecord],
    /// One per point, or empty.
    pub(super) widths: &'a [f32],
    /// One per point, or empty.
    pub(super) lifts: &'a [Lift],
    /// What the `first_point` of the paths counts from.
    pub(super) base: u32,
    pub(super) inset: u8,
    pub(super) flags: u8,
}

impl<'a> ChainRef<'a> {
    fn has(self, flag: u8) -> bool {
        self.flags & flag != 0
    }

    pub fn info(self) -> ChainInfo {
        ChainInfo {
            closed: self.is_closed(),
            hole: self.has(chain_flags::HOLE),
            one_way: self.has(chain_flags::ONE_WAY),
            after_infill: self.has(chain_flags::AFTER_INFILL),
            inset: self.inset,
        }
    }

    /// A loop. Its last point repeats the first one.
    pub fn is_closed(self) -> bool {
        self.has(chain_flags::CLOSED)
    }

    /// All points, each shared one once.
    pub fn points(self) -> &'a [Point] {
        self.points
    }

    pub fn path_count(self) -> usize {
        self.paths.len()
    }

    /// Panics if there is no such path.
    pub fn path_at(self, index: usize) -> PathRef<'a> {
        let record = &self.paths[index];
        let start = (record.first_point - self.base) as usize;
        let end =
            self.paths.get(index + 1).map_or(self.points.len(), |n| (n.first_point - self.base) as usize + 1);
        let variable = record.has(path_flags::VARIABLE_WIDTH);
        PathRef {
            points: &self.points[start..end],
            widths: if variable { &self.widths[start..end] } else { &[] },
            lifts: if self.lifts.is_empty() { &[] } else { &self.lifts[start..end] },
            record,
        }
    }

    pub fn paths(self) -> impl ExactSizeIterator<Item = PathRef<'a>> + DoubleEndedIterator + Clone {
        (0..self.paths.len()).map(move |i| self.path_at(i))
    }

    pub fn roles(self) -> Roles {
        self.paths.iter().map(|p| p.role).collect()
    }

    /// Whether this is a wall behind the outer one. If all of it hangs over, only its [depth](ChainInfo::inset) tells.
    // Orca: ExtrusionEntity.hpp::is_inner_wall
    pub fn is_inner_wall(self) -> bool {
        let roles = self.roles();
        roles.contains(Role::InnerWall) || roles.contains(Role::OverhangWall) && self.inset > 0
    }

    /// Length in units.
    pub fn length(self) -> f64 {
        Path::new(self.points).length()
    }

    /// Extruded volume in mm³.
    pub fn volume(self) -> f64 {
        self.paths().map(|p| p.volume()).sum()
    }

    /// End points for [`order_paths`](rslicer_geometry::order_paths).
    pub fn ends(self) -> PathEnds {
        PathEnds {
            first: self.points[0],
            last: self.points[self.points.len() - 1],
            reversible: !self.has(chain_flags::ONE_WAY),
        }
    }

    /// Whether some path is [lifted](Lift) out of the layer's plane.
    pub fn is_lifted(self) -> bool {
        !self.lifts.is_empty()
    }
}

/// A stretch of a chain with one style.
#[derive(Clone, Copy, Debug)]
pub struct PathRef<'a> {
    points: &'a [Point],
    widths: &'a [f32],
    lifts: &'a [Lift],
    record: &'a PathRecord,
}

impl<'a> PathRef<'a> {
    pub fn style(self) -> PathStyle {
        self.record.style()
    }

    pub fn role(self) -> Role {
        self.record.role
    }

    pub fn points(self) -> &'a [Point] {
        self.points
    }

    /// Line width in mm at each point, if it varies.
    pub fn widths(self) -> Option<&'a [f32]> {
        (!self.widths.is_empty()).then_some(self.widths)
    }

    /// The [`Lift`] of each point, if the chain leaves the layer's plane.
    pub fn lifts(self) -> Option<&'a [Lift]> {
        (!self.lifts.is_empty()).then_some(self.lifts)
    }

    /// Part of a [`scarf`](super::ChainBuf::scarf) joint, on either end.
    pub fn is_scarf(self) -> bool {
        self.record.has(path_flags::RAMP | path_flags::FADE)
    }

    /// Length in units.
    pub fn length(self) -> f64 {
        Path::new(self.points).length()
    }

    /// Extruded volume in mm³.
    pub fn volume(self) -> f64 {
        if self.record.has(path_flags::DRY) {
            return 0.0;
        }
        if self.widths.is_empty() && self.lifts.is_empty() {
            return self.length() / UNITS_PER_MM * f64::from(self.record.flow);
        }
        self.lines().map(|l| l.segment.length() / UNITS_PER_MM * l.flow).sum()
    }

    /// The straight lines of the path with their flow. Skips segments without length, which mark a sudden change of
    /// width or lift.
    pub fn lines(self) -> impl Iterator<Item = Line> + 'a {
        let style = self.style();
        let nominal = if style.dry { 0.0 } else { f64::from(style.flow) };
        (1..self.points.len()).filter(move |&i| self.points[i - 1] != self.points[i]).map(move |i| {
            let mut line = Line {
                segment: Segment::new(self.points[i - 1], self.points[i]),
                width: style.width,
                flow: nominal,
                z: [0.0; 2],
            };
            if let Some(widths) = self.widths() {
                line.width = 0.5 * (widths[i - 1] + widths[i]);
                line.flow = if style.dry { 0.0 } else { style.flow_at(line.width) };
            }
            if let Some(lifts) = self.lifts() {
                line.z = [lifts[i - 1].z, lifts[i].z];
                line.flow *= 0.5 * f64::from(lifts[i - 1].flow + lifts[i].flow);
            }
            line
        })
    }

    /// The area the path covers, as strokes. [`coverage`] merges them.
    // Orca: ExtrusionEntity.cpp::ExtrusionPath::polygons_covered_by_width, polygons_covered_by_spacing
    pub fn strokes(self, kind: StrokeWidth) -> impl Iterator<Item = Stroke<'a>> {
        let style = self.style();
        let radius = move |width: f32| {
            let width = f64::from(width);
            let covered = match kind {
                StrokeWidth::Line => width,
                StrokeWidth::Spacing if style.role.is_bridge() || style.bridging => {
                    width + crate::flow::BRIDGE_GAP
                }
                StrokeWidth::Spacing => width - f64::from(style.height) * crate::flow::ROUNDING,
            };
            0.5 * covered.max(0.0) * UNITS_PER_MM
        };
        let varies = !self.widths.is_empty();
        let count = if varies { self.points.len() - 1 } else { 1 };
        (0..count).map(move |i| {
            if varies {
                let width = 0.5 * (self.widths[i] + self.widths[i + 1]);
                Stroke { points: &self.points[i..i + 2], radius: radius(width) }
            } else {
                Stroke { points: self.points, radius: radius(style.width) }
            }
        })
    }
}

/// What a [`Stroke`] stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StrokeWidth {
    /// The line itself.
    Line,
    /// The room the line takes among its neighbours. A bit less than the line, or more for bridges.
    Spacing,
}

/// A line drawn with a flat brush of `radius` units: butt ends and square joins.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stroke<'a> {
    pub points: &'a [Point],
    pub radius: f64,
}

/// The area that strokes cover together, for example `coverage(toolpaths.paths().flat_map(|p| p.strokes(kind)))`.
pub fn coverage<'a>(strokes: impl IntoIterator<Item = Stroke<'a>>) -> MultiPolygon {
    // By radius, because one pass of the clipper has one. Radii are positive, so their bits are in order.
    let mut by_radius = BTreeMap::<u64, Vec<&Path>>::new();
    for s in strokes.into_iter().filter(|s| s.radius > 0.0) {
        by_radius.entry(s.radius.to_bits()).or_default().push(Path::new(s.points));
    }
    let mut parts = by_radius
        .into_iter()
        .map(|(radius, paths)| stroke(paths, f64::from_bits(radius), Join::Square, Cap::Butt));
    let first = parts.next().unwrap_or_default();
    match parts.collect::<Vec<_>>() {
        rest if rest.is_empty() => first,
        rest => first.union(&rest),
    }
}

/// A straight line of a path.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Line {
    pub segment: Segment,
    /// Mean width in mm.
    pub width: f32,
    /// Volume in mm³ per mm.
    pub flow: f64,
    /// Offset in mm from the layer's print height at both ends.
    pub z: [f32; 2],
}
