//! What the nozzle travels over: worked out for many layers at once, before the moves are put in order.

use std::sync::OnceLock;

use rslicer_config::enums::LiftType;
use rslicer_geometry::{
    AreaOps, EPSILON_MM, MultiPolygon, Point, Rect, Segment, SegmentTree, UNITS_PER_MM, Vector,
};
use rslicer_print::{ChainRef, LayerId, Toolpaths};

use super::schedule::{Load, PrintLayer, toolpaths};
use super::{Input, Object};
use crate::overhang::Underlay;
use crate::tools::{Part, Source};

/// Curled overhangs of layers this many mm below can still touch the nozzle.
const CURL_HEIGHT: f64 = 0.4;

/// Areas of one kind on a layer.
#[derive(Debug)]
pub(super) struct Areas {
    outline: SegmentTree,
    bounds: Rect,
}

impl Areas {
    fn new(outline: SegmentTree) -> Self {
        Self { bounds: outline.bounds(), outline }
    }

    /// Whether a way lies in one of the areas.
    pub fn contain(&self, way: &[Point]) -> bool {
        !self.outline.is_empty()
            && way.iter().all(|&p| self.bounds.contains(p))
            && way.first().is_some_and(|&p| self.outline.contains(p))
            && way.windows(2).all(|w| !self.outline.intersects(Segment::new(w[0], w[1])))
    }

    fn meet(&self, way: Segment) -> bool {
        self.bounds.intersects(way.bounds()) && (self.outline.intersects(way) || self.outline.contains(way.a))
    }
}

/// One object on a layer.
#[derive(Debug, Default)]
pub(super) struct Surroundings {
    /// The layer below. `None` for the first one.
    pub underlay: Option<Underlay>,
    /// By chain: it lies fully on the layer below, so no part of it needs to slow down.
    walls_supported: Vec<bool>,
    fills_supported: Vec<bool>,
    /// The parts of each region that nothing shows of from above or below.
    inside: OnceLock<Vec<Areas>>,
    support: Option<Areas>,
}

/// A layer of the print.
#[derive(Debug, Default)]
pub(super) struct Prepared {
    /// By part of the layer.
    pub parts: Vec<Surroundings>,
    /// What each visit prints: for each part the lines for every copy, or once if they are the same for all.
    loads: Vec<Vec<Vec<Load>>>,
    /// Overhangs that may have curled up, by object.
    overhangs: Vec<(usize, Areas)>,
}

impl Surroundings {
    fn new(object: &Object, part: &Part) -> Self {
        let layers = &object.layers;
        let mut out = Self::default();
        if let Some(i) = part.support
            && let Some(support) = layers.support.as_ref().and_then(|s| s.get(i as usize))
        {
            out.support = Some(Areas::new(SegmentTree::from(&support.islands)));
        }
        let Some(layer) = part.layer else { return out };
        let below = layer.below().and_then(|below| Some((below, layers.islands.as_ref()?.get(below)?)));
        let Some((below, islands)) = below else { return out };
        let hazards = layers.hazards.as_ref().and_then(|h| h.get(below));
        let underlay = Underlay::new(islands.areas(), hazards);
        let supported = |chain: ChainRef<'_>| {
            let matters = |role: rslicer_print::Role| role.is_wall() || role.is_bridge();
            chain.paths().filter(|p| matters(p.role())).all(|p| {
                let width = f64::from(p.style().width) * UNITS_PER_MM;
                !p.role().is_bridge() && underlay.supports(p.points(), width)
            })
        };
        let all = |t: Option<&Toolpaths>| t.map_or(vec![], |t| t.chains().map(supported).collect());
        out.walls_supported = all(toolpaths(object, part, Source::Walls));
        out.fills_supported = all(toolpaths(object, part, Source::Fills));
        out.underlay = Some(underlay);
        out
    }

    pub fn is_supported(&self, source: Source, chain: usize) -> bool {
        let list = match source {
            Source::Walls => &self.walls_supported,
            Source::Fills => &self.fills_supported,
            Source::Support => return true,
        };
        list.get(chain).copied().unwrap_or(true)
    }

    /// Whether a way inside the object, relative to it, stays where strings cannot be seen.
    // Orca: RetractWhenCrossingPerimeters.cpp
    pub fn hides(&self, object: &Object, layer: LayerId, way: &[Point]) -> bool {
        let inside = self.inside.get_or_init(|| {
            let layers = &object.layers;
            let Some(outlines) = layers.outlines.as_ref().and_then(|o| o.get(layer)) else { return vec![] };
            let exposed = layers.exposed.as_ref().and_then(|e| e.get(layer));
            let inner = outlines.regions().map(|(region, areas)| {
                let areas = areas.to_multi_polygon();
                let mut open = MultiPolygon::new();
                for (_, area) in exposed.into_iter().flat_map(|e| e.region(region)) {
                    open.push(area);
                }
                if open.is_empty() { areas } else { areas.difference(&open) }
            });
            inner.map(|areas| Areas::new(SegmentTree::from(&areas))).collect()
        });
        inside.iter().any(|areas| areas.contain(way))
    }

    pub fn is_in_support(&self, way: &[Point]) -> bool {
        self.support.as_ref().is_some_and(|areas| areas.contain(way))
    }
}

impl Prepared {
    pub fn new(input: &Input, layer: &PrintLayer<'_>) -> Self {
        let parts = layer
            .tools
            .parts
            .iter()
            .map(|p| Surroundings::new(&input.objects[p.object as usize], p))
            .collect();
        let kinds = &input.config.retraction.z_hop_types;
        let overhangs = match kinds.contains(&LiftType::Auto) {
            true => overhangs(input, layer.tools.z),
            false => vec![],
        };
        let tools = layer.tools;
        let load = |filament| {
            let of = |part: &Part| {
                let copies =
                    if tools.has_takers() { input.objects[part.object as usize].copies.len() } else { 1 };
                (0..copies).map(|copy| Load::new(input, tools, part, copy, filament)).collect()
            };
            tools.parts.iter().map(of).collect()
        };
        Self { parts, overhangs, loads: tools.filaments().map(load).collect() }
    }

    pub fn load(&self, visit: usize, part: usize, copy: usize) -> &Load {
        let loads = &self.loads[visit][part];
        &loads[copy.min(loads.len() - 1)]
    }

    /// Whether a way over the plate leads over an overhang.
    // Orca: GCode.cpp::GCode::needs_retraction
    pub fn crosses_overhang(&self, input: &Input, way: Segment) -> bool {
        self.overhangs.iter().any(|(object, areas)| {
            input.objects[*object].copies.iter().any(|copy| {
                let back = Vector::new(-copy.shift.x, -copy.shift.y);
                areas.meet(Segment::new(way.a + back, way.b + back))
            })
        })
    }
}

fn overhangs(input: &Input, z: f64) -> Vec<(usize, Areas)> {
    let mut out = vec![];
    for (i, object) in input.objects.iter().enumerate() {
        let Some(hazards) = &object.layers.hazards else { continue };
        let plan = &object.context.plan;
        let from = plan.first_above(z - CURL_HEIGHT).map_or(plan.len(), LayerId::index);
        let reached = plan.layers().iter().enumerate().skip(from);
        for (layer, _) in reached.take_while(|(_, span)| span.print_z <= z + EPSILON_MM) {
            if let Some(h) = hazards.get(LayerId::from_index(layer)).filter(|h| !h.overhangs.is_empty()) {
                out.push((i, Areas::new(SegmentTree::from(&h.overhangs))));
            }
        }
    }
    out
}
