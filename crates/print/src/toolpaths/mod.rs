//! Extruded lines of a layer in flat storage. See [`Toolpaths`].

mod buffer;
mod scarf;
mod view;
mod write;

use rslicer_geometry::{Point, Rect, Rotation, Vector};

pub use buffer::{ChainBuf, ChainPoint};
pub use scarf::{Scarf, ScarfParams};
pub use view::{ChainRef, GroupRef, Line, PathRef, Stroke, StrokeWidth, coverage};
pub use write::{ChainInfo, ChainWriter, GroupInfo, GroupWriter};

use crate::flow::cross_section;
use crate::{Flow, Role, Roles};

/// How a path is extruded.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PathStyle {
    pub role: Role,
    /// Line width in mm. For a path whose width varies, the width that `flow` belongs to.
    pub width: f32,
    /// Line height in mm.
    pub height: f32,
    /// Volume in mm³ per mm of path.
    pub flow: f32,
    /// A thread hanging in the air, with a round cross-section.
    pub bridging: bool,
    /// The nozzle follows the path without extruding, as in the gaps of a gapped support interface.
    pub dry: bool,
}

impl PathStyle {
    pub fn new(role: Role, flow: &Flow) -> Self {
        Self {
            role,
            width: flow.width() as f32,
            height: flow.height() as f32,
            flow: flow.area() as f32,
            bridging: flow.is_bridging(),
            dry: false,
        }
    }

    pub const fn with_role(self, role: Role) -> Self {
        Self { role, ..self }
    }

    /// Scales the volume and nothing else, as flow ratio settings do.
    pub fn with_flow_ratio(self, ratio: f64) -> Self {
        Self { flow: (f64::from(self.flow) * ratio) as f32, ..self }
    }

    /// Volume per mm where the line is `width` mm wide.
    pub fn flow_at(&self, width: f32) -> f64 {
        if width == self.width {
            return self.flow.into();
        }
        let area = |width: f32| cross_section(width.into(), self.height.into(), self.bridging);
        f64::from(self.flow) * area(width) / area(self.width)
    }
}

/// A change to a vertex of a path that leaves the layer's plane: a scarf joint, or a surface contoured in Z.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lift {
    /// Height in mm above (or, if negative, below) the layer's print height.
    pub z: f32,
    /// Factor on the volume per mm.
    pub flow: f32,
}

impl Lift {
    pub const NONE: Self = Self { z: 0.0, flow: 1.0 };

    /// Two changes applied together.
    pub fn and(self, other: Self) -> Self {
        Self { z: self.z + other.z, flow: self.flow * other.flow }
    }

    fn lerp(self, other: Self, t: f64) -> Self {
        Self { z: lerp(self.z, other.z, t), flow: lerp(self.flow, other.flow, t) }
    }
}

fn lerp(a: f32, b: f32, t: f64) -> f32 {
    (f64::from(a) + (f64::from(b) - f64::from(a)) * t) as f32
}

/// How a printer may arrange the chains of a group.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Order {
    /// Any order, mixed with the chains of other `Any` groups of the same island and region. Sparse infill lines.
    Any,
    /// Any order, but nothing else comes in between. The outline and the lines of one support area.
    Together,
    /// The stored order and directions, with nothing in between. Walls, concentric and monotonic fills.
    Fixed,
}

mod path_flags {
    pub const VARIABLE_WIDTH: u8 = 1;
    pub const BRIDGING: u8 = 2;
    pub const DRY: u8 = 4;
    /// Up at the start of a scarf joint.
    pub const RAMP: u8 = 8;
    /// Fading over that ramp at the end.
    pub const FADE: u8 = 16;
}

mod chain_flags {
    pub const CLOSED: u8 = 1;
    pub const HOLE: u8 = 2;
    pub const ONE_WAY: u8 = 4;
    pub const AFTER_INFILL: u8 = 8;
    pub const WIDTHS: u8 = 16;
    pub const LIFTS: u8 = 32;
}

/// A stretch of a chain with one style. It ends where the next one starts, or with the chain.
#[derive(Clone, Copy, Debug, PartialEq)]
struct PathRecord {
    first_point: u32,
    width: f32,
    height: f32,
    flow: f32,
    role: Role,
    flags: u8,
}

impl PathRecord {
    fn new(style: &PathStyle, first_point: u32, extra_flags: u8) -> Self {
        let mut flags = extra_flags;
        if style.bridging {
            flags |= path_flags::BRIDGING;
        }
        if style.dry {
            flags |= path_flags::DRY;
        }
        let PathStyle { role, width, height, flow, .. } = *style;
        Self { first_point, width, height, flow, role, flags }
    }

    fn style(&self) -> PathStyle {
        PathStyle {
            role: self.role,
            width: self.width,
            height: self.height,
            flow: self.flow,
            bridging: self.has(path_flags::BRIDGING),
            dry: self.has(path_flags::DRY),
        }
    }

    fn has(&self, flag: u8) -> bool {
        self.flags & flag != 0
    }

    /// Whether the two could be one path.
    fn same_style(&self, other: &Self) -> bool {
        Self { first_point: 0, ..*self } == Self { first_point: 0, ..*other }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct ChainRecord {
    first_point: u32,
    first_path: u32,
    /// Start of the chain's widths, one per point, if it has them.
    first_width: u32,
    /// Start of the chain's lifts, one per point, if it has them.
    first_lift: u32,
    inset: u8,
    flags: u8,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct GroupRecord {
    first_chain: u32,
    island: u32,
    region: u16,
    order: Order,
    follows: bool,
}

const NO_ISLAND: u32 = u32::MAX;

/// The extruded lines of a layer.
///
/// Three levels share flat buffers:
/// - A **path** is a stretch of line with one [`PathStyle`].
/// - A **chain** is one or more paths extruded without lifting the nozzle: a wall loop with overhanging parts, a line
///   that changes width, a zigzag of infill. Its paths share end points, so it cannot come apart.
/// - A **group** holds chains and says how they may be ordered, and which region and island they belong to.
///
/// Positions are in the object's coordinates. Write with [`group`](Self::group), read with [`groups`](Self::groups),
/// and copy a chain into a [`ChainBuf`] to cut or reshape it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Toolpaths {
    points: Vec<Point>,
    widths: Vec<f32>,
    lifts: Vec<Lift>,
    paths: Vec<PathRecord>,
    chains: Vec<ChainRecord>,
    groups: Vec<GroupRecord>,
}

impl Toolpaths {
    pub const fn new() -> Self {
        Self {
            points: Vec::new(),
            widths: Vec::new(),
            lifts: Vec::new(),
            paths: Vec::new(),
            chains: Vec::new(),
            groups: Vec::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.chains.is_empty()
    }

    pub fn clear(&mut self) {
        let Self { points, widths, lifts, paths, chains, groups } = self;
        points.clear();
        widths.clear();
        lifts.clear();
        paths.clear();
        chains.clear();
        groups.clear();
    }

    /// Starts a group. If nothing is written to it, it leaves no trace.
    pub fn group(&mut self, info: GroupInfo) -> GroupWriter<'_> {
        GroupWriter::new(self, info)
    }

    pub fn group_count(&self) -> usize {
        self.groups.len()
    }

    pub fn chain_count(&self) -> usize {
        self.chains.len()
    }

    pub fn path_count(&self) -> usize {
        self.paths.len()
    }

    /// All vertices, chain after chain.
    pub fn points(&self) -> &[Point] {
        &self.points
    }

    pub fn groups(&self) -> impl ExactSizeIterator<Item = GroupRef<'_>> + DoubleEndedIterator + Clone {
        (0..self.groups.len()).map(|i| self.group_at(i))
    }

    /// Panics if there is no such group.
    pub fn group_at(&self, index: usize) -> GroupRef<'_> {
        GroupRef { toolpaths: self, index }
    }

    pub fn chains(&self) -> impl ExactSizeIterator<Item = ChainRef<'_>> + DoubleEndedIterator + Clone {
        (0..self.chains.len()).map(|i| self.chain_at(i))
    }

    /// The chain at an index counted over all groups. Panics if there is no such chain.
    pub fn chain_at(&self, index: usize) -> ChainRef<'_> {
        let chain = &self.chains[index];
        let next = self.chains.get(index + 1);
        let range =
            |first: u32, next: Option<u32>, len: usize| first as usize..next.map_or(len, |n| n as usize);
        let points = range(chain.first_point, next.map(|c| c.first_point), self.points.len());
        let paths = range(chain.first_path, next.map(|c| c.first_path), self.paths.len());
        let per_point = |flag: u8, first: u32| {
            if chain.flags & flag == 0 { 0..0 } else { first as usize..first as usize + points.len() }
        };
        ChainRef {
            widths: &self.widths[per_point(chain_flags::WIDTHS, chain.first_width)],
            lifts: &self.lifts[per_point(chain_flags::LIFTS, chain.first_lift)],
            points: &self.points[points],
            paths: &self.paths[paths],
            base: chain.first_point,
            inset: chain.inset,
            flags: chain.flags,
        }
    }

    pub fn paths(&self) -> impl Iterator<Item = PathRef<'_>> + Clone {
        self.chains().flat_map(ChainRef::paths)
    }

    /// Ranges of groups that are printed as one, in order. All have one group, except where one
    /// [`follows`](GroupInfo::follows) another.
    pub fn units(&self) -> impl Iterator<Item = std::ops::Range<usize>> + '_ {
        let mut start = 0;
        std::iter::from_fn(move || {
            let first = start;
            if first == self.groups.len() {
                return None;
            }
            start = (first + 1..self.groups.len())
                .find(|&i| !self.groups[i].follows)
                .unwrap_or(self.groups.len());
            Some(first..start)
        })
    }

    pub fn roles(&self) -> Roles {
        self.paths.iter().map(|p| p.role).collect()
    }

    /// Bounds of the center lines. Line widths are not included.
    pub fn bounds(&self) -> Rect {
        Rect::from_points(self.points.iter().copied())
    }

    /// Length in units.
    pub fn length(&self) -> f64 {
        self.chains().map(|c| c.length()).sum()
    }

    /// Extruded volume in mm³.
    pub fn volume(&self) -> f64 {
        self.paths().map(|p| p.volume()).sum()
    }

    /// Moves the groups of `other` to the end of these.
    pub fn append(&mut self, other: &Self) {
        for group in other.groups() {
            let mut out = self.group(group.info());
            for chain in group.chains() {
                out.push(chain);
            }
        }
    }

    pub fn translate(&mut self, by: Vector) {
        for p in &mut self.points {
            *p += by;
        }
    }

    /// Turns everything around the origin.
    pub fn rotate(&mut self, by: Rotation) {
        for p in &mut self.points {
            *p = p.rotated(by);
        }
    }

    /// A copy without the vertices that can go while the line stays within `tolerance(style)` units of where it was.
    /// Paths never lose their ends, and [lifted](Lift) chains stay as they are.
    // Orca: PrintObject.cpp::PrintObject::simplify_extrusion_path
    pub fn simplified(&self, tolerance: impl Fn(&PathStyle) -> f64) -> Self {
        let (mut out, mut scratch) = (Self::new(), ChainBuf::default());
        for group in self.groups() {
            let mut writer = out.group(group.info());
            for chain in group.chains() {
                scratch.load(chain);
                scratch.simplify(&tolerance);
                writer.push(scratch.chain());
            }
        }
        out.shrink_to_fit();
        out
    }

    /// Gives back spare capacity. Call it once a layer is complete, because all layers stay in memory together.
    pub fn shrink_to_fit(&mut self) {
        let Self { points, widths, lifts, paths, chains, groups } = self;
        points.shrink_to_fit();
        widths.shrink_to_fit();
        lifts.shrink_to_fit();
        paths.shrink_to_fit();
        chains.shrink_to_fit();
        groups.shrink_to_fit();
    }

    /// Bytes allocated.
    pub fn heap_size(&self) -> usize {
        fn bytes<T>(v: &Vec<T>) -> usize {
            v.capacity() * size_of::<T>()
        }
        let Self { points, widths, lifts, paths, chains, groups } = self;
        bytes(points) + bytes(widths) + bytes(lifts) + bytes(paths) + bytes(chains) + bytes(groups)
    }
}

#[cfg(test)]
mod tests;
