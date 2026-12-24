use rslicer_geometry::{Point, Ring};

use super::{
    ChainBuf, ChainRecord, ChainRef, GroupRecord, Lift, NO_ISLAND, PathStyle, Toolpaths, chain_flags,
};
use crate::{IslandId, Order, RegionId};

/// What a group is and how it may be printed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GroupInfo {
    pub region: RegionId,
    /// The island the lines lie in, so that a printer can finish one island before it goes to the next. `None` for
    /// lines outside of the object, such as support.
    pub island: Option<IslandId>,
    pub order: Order,
    /// Print right after the previous group. This is how a sequence of groups with different orders is written: the
    /// outline of a support area `Fixed`, then its filling as `Together` with `follows`.
    pub follows: bool,
}

impl GroupInfo {
    pub const fn new(region: RegionId, island: IslandId, order: Order) -> Self {
        Self { region, island: Some(island), order, follows: false }
    }

    /// For lines that are not part of an island of the object.
    pub const fn without_island(region: RegionId, order: Order) -> Self {
        Self { region, island: None, order, follows: false }
    }

    pub const fn after_previous(self) -> Self {
        Self { follows: true, ..self }
    }
}

/// Properties of a whole chain. The default is an open line that can be printed from either end.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChainInfo {
    /// A loop, which can start anywhere. If its ends turn out not to meet, it becomes an open chain.
    pub closed: bool,
    /// A loop around a hole.
    pub hole: bool,
    /// Never reverse it.
    pub one_way: bool,
    /// A wall that has to wait until the infill supports it.
    pub after_infill: bool,
    /// For walls, the number of walls between this one and the surface.
    pub inset: u8,
}

impl ChainInfo {
    pub const LOOP: Self = Self { closed: true, hole: false, one_way: false, after_infill: false, inset: 0 };

    pub const fn with_inset(self, inset: u8) -> Self {
        Self { inset, ..self }
    }

    pub(super) fn flags(self) -> u8 {
        let mut flags = 0;
        for (set, flag) in [
            (self.closed, chain_flags::CLOSED),
            (self.hole, chain_flags::HOLE),
            (self.one_way, chain_flags::ONE_WAY),
            (self.after_infill, chain_flags::AFTER_INFILL),
        ] {
            if set {
                flags |= flag;
            }
        }
        flags
    }
}

/// Writes the chains of a group. The group ends when this is dropped.
#[derive(Debug)]
pub struct GroupWriter<'a> {
    toolpaths: &'a mut Toolpaths,
    info: GroupInfo,
    started: bool,
    scratch: ChainBuf,
}

impl<'a> GroupWriter<'a> {
    pub(super) fn new(toolpaths: &'a mut Toolpaths, info: GroupInfo) -> Self {
        Self { toolpaths, info, started: false, scratch: ChainBuf::default() }
    }

    /// Starts a chain, to be made of one or more paths.
    pub fn chain(&mut self, info: ChainInfo) -> ChainWriter<'_, 'a> {
        self.scratch.clear();
        ChainWriter { group: self, info }
    }

    /// Adds an open line in one style.
    pub fn line(&mut self, style: &PathStyle, points: &[Point]) {
        self.chain(ChainInfo::default()).path(style, points);
    }

    /// Adds a loop in one style.
    pub fn ring(&mut self, style: &PathStyle, ring: &Ring, info: ChainInfo) {
        let Some(&first) = ring.first() else { return };
        self.chain(ChainInfo { closed: true, ..info })
            .path(style, ring)
            .path(style, &[ring[ring.len() - 1], first]);
    }

    /// Adds a copy of a chain. Chains without length are left out.
    pub fn push(&mut self, chain: ChainRef<'_>) {
        if chain.paths.is_empty() {
            return;
        }
        let to = &mut *self.toolpaths;
        if !self.started {
            self.started = true;
            to.groups.push(GroupRecord {
                first_chain: index(to.chains.len()),
                island: self.info.island.map_or(NO_ISLAND, |i| i.0),
                region: self.info.region.0,
                order: self.info.order,
                follows: self.info.follows,
            });
        }
        let first_point = index(to.points.len());
        to.chains.push(ChainRecord {
            first_point,
            first_path: index(to.paths.len()),
            first_width: index(to.widths.len()),
            first_lift: index(to.lifts.len()),
            inset: chain.inset,
            flags: chain.flags,
        });
        to.points.extend_from_slice(chain.points);
        to.widths.extend_from_slice(chain.widths);
        to.lifts.extend_from_slice(chain.lifts);
        to.paths.extend(
            chain
                .paths
                .iter()
                .map(|p| super::PathRecord { first_point: p.first_point - chain.base + first_point, ..*p }),
        );
    }
}

/// Buffers of one layer. A layer with 4 billion vertices does not fit into memory either.
fn index(len: usize) -> u32 {
    u32::try_from(len).expect("too many toolpaths in a layer")
}

/// Writes the paths of a chain. The chain ends when this is dropped.
///
/// Each path has to start where the one before ended. If it does not, a new chain starts there, and neither is closed.
#[derive(Debug)]
pub struct ChainWriter<'w, 'a> {
    group: &'w mut GroupWriter<'a>,
    info: ChainInfo,
}

impl ChainWriter<'_, '_> {
    pub fn path(&mut self, style: &PathStyle, points: &[Point]) -> &mut Self {
        self.shaped(style, points, None, None)
    }

    /// A path with a width in mm at every point. The volume follows the width, starting from `style`, which describes
    /// the line at `style.width`.
    pub fn variable(&mut self, style: &PathStyle, points: &[Point], widths: &[f32]) -> &mut Self {
        self.shaped(style, points, Some(widths), None)
    }

    /// A path that leaves the plane of the layer.
    pub fn lifted(&mut self, style: &PathStyle, points: &[Point], lifts: &[Lift]) -> &mut Self {
        self.shaped(style, points, None, Some(lifts))
    }

    /// The general form. Panics if `widths` or `lifts` differ in length from `points`.
    pub fn shaped(
        &mut self,
        style: &PathStyle,
        points: &[Point],
        widths: Option<&[f32]>,
        lifts: Option<&[Lift]>,
    ) -> &mut Self {
        if !self.group.scratch.push_path(style, points, widths, lifts) {
            self.info.closed = false;
            self.flush();
            let joined = self.group.scratch.push_path(style, points, widths, lifts);
            debug_assert!(joined, "anything joins an empty chain");
        }
        self
    }

    fn flush(&mut self) {
        let mut scratch = std::mem::take(&mut self.group.scratch);
        scratch.set_info(self.info);
        self.group.push(scratch.chain());
        scratch.clear();
        self.group.scratch = scratch;
    }
}

impl Drop for ChainWriter<'_, '_> {
    fn drop(&mut self) {
        self.flush();
    }
}
