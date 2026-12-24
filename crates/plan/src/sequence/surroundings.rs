//! What the nozzle travels over: worked out for many layers at once, before the moves are put in order.

use std::sync::OnceLock;

use rslicer_config::enums::LiftType;
use rslicer_geometry::{
    AreaOps, EPSILON_MM, MultiPolygon, Point, Rect, Segment, SegmentTree, UNITS_PER_MM, Vector,
};
use rslicer_print::{ChainRef, Flow, FlowRole, LayerId, SurfaceKind, Toolpaths};

use super::schedule::{Load, PrintLayer, toolpaths};
use super::{Input, Object};
use crate::overhang::Underlay;
use crate::tools::{Part, Source};
use crate::travel::Interior;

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
    /// If travels are to avoid walls.
    interior: Option<Interior>,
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
    fn new(object: &Object, part: &Part, z: f64) -> Self {
        let layers = &object.layers;
        let interior = object.context.print.travel.reduce_crossing_wall.then(|| interior(object, part, z));
        let mut out = Self { interior: interior.flatten(), ..Self::default() };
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
            let Some(surfaces) = object.layers.exposed.as_ref().and_then(|e| e.get(layer)) else {
                return vec![];
            };
            let region = |region| {
                let hidden = surfaces.region(region).filter(|(surface, _)| !surface.kind.is_external());
                Areas::new(SegmentTree::from(&hidden.map(|(_, area)| area).collect::<MultiPolygon>()))
            };
            object.context.region_ids().map(region).collect()
        });
        inside.iter().any(|areas| areas.contain(way))
    }

    /// A way inside the object, relative to it, that crosses few walls.
    pub fn detour(&self, object: &Object, from: Point, to: Point) -> Option<Vec<Point>> {
        let longest = object.context.print.travel.max_travel_detour_distance;
        self.interior.as_ref().map(|interior| interior.detour(from, to, longest))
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
            .map(|p| Surroundings::new(&input.objects[p.object as usize], p, layer.tools.z))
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

/// What travels can use to get around walls. Support goes between the walls of the layer below it.
fn interior(object: &Object, part: &Part, z: f64) -> Option<Interior> {
    let context = &object.context;
    let below = || context.plan.layers().iter().rposition(|span| span.print_z <= z + EPSILON_MM);
    let layer = part.layer.or_else(|| below().map(LayerId::from_index))?;
    let slices = object.layers.islands.as_ref()?.get(layer)?.areas();
    let regions = || context.region_ids();
    let flow = |role| {
        let flows: Vec<_> = regions().filter_map(|r| context.flow(r, role, layer).ok()).collect();
        let count = flows.len().max(1) as f64;
        [Flow::width, Flow::spacing].map(|of| flows.iter().map(of).sum::<f64>() / count)
    };
    let ([width, _], [_, spacing]) = (flow(FlowRole::OuterWall), flow(FlowRole::InnerWall));
    let mut visible = MultiPolygon::default();
    if let Some(surfaces) = object.layers.exposed.as_ref().and_then(|e| e.get(layer)) {
        for region in regions() {
            let top = surfaces.region(region).filter(|(surface, _)| surface.kind == SurfaceKind::Top);
            let top: MultiPolygon = top.map(|(_, area)| area).collect();
            // The walls cover the edge of it, and passing over them leaves no marks.
            let walls = f64::from(context.region(region).walls.wall_loops.max(0));
            visible.extend(top.offset(-(walls + 0.6) * spacing * UNITS_PER_MM).iter());
        }
    }
    Some(Interior::new(slices, &visible, width, spacing))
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
