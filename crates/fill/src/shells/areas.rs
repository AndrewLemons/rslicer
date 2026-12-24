use rslicer_geometry::{AreaOps, MultiPolygon};
use rslicer_print::{
    Flow, FlowError, FlowRole, LayerId, Layered, ObjectContext, RegionId, Surface, SurfaceKind, Surfaces,
};

const KINDS: [SurfaceKind; 7] = [
    SurfaceKind::Top,
    SurfaceKind::Bottom,
    SurfaceKind::BottomBridge,
    SurfaceKind::Internal,
    SurfaceKind::InternalSolid,
    SurfaceKind::InternalBridge,
    SurfaceKind::Void,
];

/// What is to be filled in a region of a layer, while the kinds are being worked out.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Areas {
    plain: [MultiPolygon; KINDS.len()],
    /// Areas with a thickness or bridging angle of their own.
    pub special: Vec<(Surface, MultiPolygon)>,
}

impl Areas {
    pub fn of(&self, kind: SurfaceKind) -> &MultiPolygon {
        &self.plain[kind as usize]
    }

    pub fn of_mut(&mut self, kind: SurfaceKind) -> &mut MultiPolygon {
        &mut self.plain[kind as usize]
    }

    pub fn set(&mut self, kind: SurfaceKind, area: MultiPolygon) {
        self.plain[kind as usize] = area;
    }

    pub fn take(&mut self, kind: SurfaceKind) -> MultiPolygon {
        std::mem::take(self.of_mut(kind))
    }

    /// Turns all of one kind into another.
    pub fn convert(&mut self, from: SurfaceKind, to: SurfaceKind) {
        let area = self.take(from);
        append(self.of_mut(to), &area);
    }

    /// Every area with its kind.
    pub fn iter(&self) -> impl Iterator<Item = (SurfaceKind, &MultiPolygon)> + Clone {
        let plain = KINDS.iter().map(|&kind| (kind, self.of(kind)));
        plain.chain(self.special.iter().map(|(s, area)| (s.kind, area))).filter(|(_, area)| !area.is_empty())
    }

    /// Applies an operation to every area.
    pub fn map(&self, op: impl Fn(&MultiPolygon) -> MultiPolygon) -> Self {
        let op = |area: &MultiPolygon| if area.is_empty() { MultiPolygon::new() } else { op(area) };
        Self {
            plain: std::array::from_fn(|i| op(&self.plain[i])),
            special: self.special.iter().map(|(s, area)| (*s, op(area))).collect(),
        }
    }
}

/// The areas of all layers, for each region.
pub(crate) type State = Layered<Vec<Areas>>;

/// Packs the regions of a layer.
pub(crate) fn pack(regions: &[Areas], height: f64) -> Surfaces {
    let mut out = Surfaces::new();
    for region in regions {
        for kind in KINDS {
            region.of(kind).iter().for_each(|area| out.push(Surface::new(kind, height as f32), area));
        }
        for (surface, areas) in &region.special {
            areas.iter().for_each(|area| out.push(*surface, area));
        }
        out.end_region();
    }
    out.shrink_to_fit();
    out
}

pub(crate) fn append(to: &mut MultiPolygon, areas: &MultiPolygon) {
    areas.iter().for_each(|area| to.push(area));
}

/// Removes what gets lost when shrinking by `radius`, with little change to corners.
///
/// The slight excess when growing back swallows the rounding.
pub(crate) fn opened_sharp(area: &MultiPolygon, radius: f64) -> MultiPolygon {
    area.offset_twice(-radius, radius + 2.0, rslicer_geometry::Join::Miter { limit: 5.0 })
}

/// Line widths and spacings the shells depend on, in units.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Lines {
    pub outer: Flow,
    pub inner: Flow,
    pub solid: Flow,
    pub top: Flow,
}

/// [`Lines`] for each region and layer.
pub(crate) struct LineTable {
    lines: Vec<Lines>,
    regions: usize,
}

impl LineTable {
    pub fn new(object: &ObjectContext) -> Result<Self, FlowError> {
        let regions = object.regions.len();
        let mut lines = Vec::with_capacity(regions * object.plan.len());
        for layer in (0..object.plan.len()).map(LayerId::from_index) {
            for region in object.region_ids() {
                let flow = |role| object.flow(region, role, layer);
                lines.push(Lines {
                    outer: flow(FlowRole::OuterWall)?,
                    inner: flow(FlowRole::InnerWall)?,
                    solid: flow(FlowRole::SolidInfill)?,
                    top: flow(FlowRole::TopSurface)?,
                });
            }
        }
        Ok(Self { lines, regions })
    }

    pub fn get(&self, layer: LayerId, region: RegionId) -> &Lines {
        &self.lines[layer.index() * self.regions + region.index()]
    }
}
