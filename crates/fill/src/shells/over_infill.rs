//! Bridges over sparse infill: finds solid areas with little below them, and stretches them to the lines that can hold them.

use rayon::prelude::*;
use rslicer_config::enums::{ExtraBridgeLayer, InfillPattern, InternalBridgeFilter};
use rslicer_config::{RegionConfig, Step};
use rslicer_geometry::{
    AreaIndex, AreaOps, EPSILON, EPSILON_MM, ExPolygonRef, Keep, MultiPolygon, Path, Point, Polygon,
    Polyline, Rect, Segment, UNITS_PER_MM, mm_to_units_f64,
};
use rslicer_print::{
    Flow, FlowRole, Job, LayerId, Layered, ObjectContext, RegionId, SliceError, Surface, SurfaceKind,
    WallAreas,
};

use super::anchoring::{Supports, Voters, bridging_angle, stretch_to_anchors};
use super::areas::{LineTable, State, append};
use SurfaceKind::{Internal, InternalBridge, InternalSolid, Top, Void};

const SLACK: f64 = EPSILON as f64;
/// Bridges sag into the infill below, so it has to be hollow almost as deep as a thread is thick.
const DEPTH: f64 = 0.9;

/// How far in mm from a bridge its supports are looked for, one after the other until enough are found. The last is farther than
/// any printer is wide.
const REACHES: [f64; 3] = [10.0, 40.0, 2000.0];
/// Lines of lightning infill farther from a bridge than this do not hold it.
const LIGHTNING_REACH: f64 = 10.0;
/// How many layers that depend on each other are prepared at once. More only takes memory.
const AHEAD: usize = 16;

/// A solid area that wants to be a bridge.
#[derive(Clone, Debug)]
pub(crate) struct Candidate {
    pub region: RegionId,
    /// The whole solid area.
    pub solid: MultiPolygon,
    /// The part to bridge.
    pub area: MultiPolygon,
    pub angle: f64,
}

/// Finds solid areas over sparse infill that are worth a bridge.
// Orca: PrintObject.cpp::bridge_over_infill, "SECTION to gather and filter surfaces for expanding"
pub(super) fn find_candidates(
    job: &Job,
    object: &ObjectContext,
    lines: &LineTable,
    areas: &Layered<WallAreas>,
    fill: &State,
) -> Result<Layered<Vec<Candidate>>, SliceError> {
    let filter = object.config.internal_bridge.filter;
    let margin = if filter == InternalBridgeFilter::Full { 3.0 } else { 1.0 };
    job.par_layers(Step::Shells, fill.len(), |layer| {
        let mut out = Vec::new();
        let Some(below) = layer.below() else { return Ok(out) };
        if fill[layer].iter().all(|region| region.of(InternalSolid).is_empty()) {
            return Ok(out);
        }
        let spacing = mm_to_units_f64(lines.get(layer, RegionId(0)).solid.spacing());
        let mut solid_below = MultiPolygon::new();
        for (region, areas) in object.region_ids().zip(&fill[below]) {
            let dense = object.region(region).sparse_infill.density.0 >= 100.0;
            areas
                .iter()
                .filter(|&(kind, _)| kind != Internal || dense)
                .for_each(|(_, area)| append(&mut solid_below, area));
        }
        // Thin solid areas support nothing.
        let solid_below = solid_below.offset(-spacing).offset((1.0 + margin) * spacing);
        let hollow =
            areas[below].fill.all().offset_twice(SLACK, -SLACK - margin * spacing, rslicer_geometry::MITER);
        let hollow = hollow.difference(&solid_below);
        if hollow.is_empty() && filter != InternalBridgeFilter::None {
            return Ok(out);
        }
        let hollow = AreaIndex::new(&hollow);
        for (region, areas) in object.region_ids().zip(&fill[layer]) {
            for solid in areas.of(InternalSolid).iter() {
                let unsupported = solid.intersection(&hollow.near(solid.bounds(), 0.0));
                let area = if filter == InternalBridgeFilter::None {
                    unsupported.offset(4.0 * spacing)
                } else {
                    let covered = unsupported.area();
                    let partly = covered < solid.area() - 1.0;
                    if unsupported.is_empty() || (partly && covered <= (3.0 * spacing).powi(2)) {
                        continue;
                    }
                    worth_bridging(solid, &unsupported, spacing)
                };
                out.push(Candidate { region, solid: std::iter::once(solid).collect(), area, angle: 0.0 });
            }
        }
        Ok(out)
    })
}

fn worth_bridging(solid: ExPolygonRef<'_>, unsupported: &MultiPolygon, spacing: f64) -> MultiPolygon {
    let mut area = solid.intersection(&unsupported.offset(4.0 * spacing));
    // Small leftovers beside the bridge would be more trouble than they are worth.
    for rest in solid.difference(&area.offset(spacing)).iter() {
        let size = rest.area();
        if size < spacing * 12.0 * UNITS_PER_MM && size > spacing * spacing {
            area.push(rest);
        }
    }
    area.closed(SLACK).intersection(&solid)
}

/// The sparse infill of a layer that lightning has to hold.
///
/// Without a margin around bridges to be, so that there are branches below to hold those.
// Orca: PrintObject.cpp::bridge_over_infill, "LIGHTNING INFILL SECTION"
pub(super) fn held_by_lightning(
    object: &ObjectContext,
    fill: &State,
    candidates: &Layered<Vec<Candidate>>,
    layer: LayerId,
) -> MultiPolygon {
    let is_lightning =
        |region: RegionId| object.region(region).sparse_infill.pattern == InfillPattern::Lightning;
    let rests_on_lightning = layer.below().is_some_and(|below| {
        let mut regions = object.region_ids().zip(&fill[below]);
        regions.any(|(region, areas)| is_lightning(region) && !areas.of(Internal).is_empty())
    });
    let mut out = MultiPolygon::new();
    for (region, areas) in object.region_ids().zip(&fill[layer]) {
        append(&mut out, areas.of(Void));
        let mut margins = MultiPolygon::new();
        for candidate in candidates[layer].iter().filter(|c| rests_on_lightning && c.region == region) {
            append(&mut margins, &candidate.area.offset(mm_to_units_f64(3.0)));
        }
        if margins.is_empty() {
            append(&mut out, areas.of(Internal));
        } else {
            append(&mut out, &areas.of(Internal).difference(&margins));
        }
    }
    out.snug()
}

/// Stretches the candidates until they rest on something, and turns them the best way.
///
/// `rotation` is that of the model on the bed, `direction` that of sparse infill on a layer, `sparse_lines` its lines.
// Orca: PrintObject.cpp::bridge_over_infill, "cluster layers by depth" on
pub(super) fn stretch(
    job: &Job,
    object: &ObjectContext,
    areas: &Layered<WallAreas>,
    fill: &State,
    candidates: Layered<Vec<Candidate>>,
    rotation: f64,
    direction: &(dyn Fn(RegionId, LayerId) -> f64 + Sync),
    sparse_lines: &(dyn Fn(LayerId) -> Result<Vec<Polyline>, SliceError> + Sync),
) -> Result<Layered<Vec<Candidate>>, SliceError> {
    // A bridge depends on those right below it. Layers farther apart, or beside each other, can be done in parallel.
    let mut clusters: Vec<Vec<LayerId>> = Vec::new();
    let mut reach_below = MultiPolygon::new();
    for (layer, own) in candidates.iter().filter(|(_, own)| !own.is_empty()) {
        let reach: Vec<Polygon> = own
            .iter()
            .map(|c| c.area.bounds())
            .filter(|b| b.has_area())
            .map(|b| b.inflated(mm_to_units_f64(7.0)).into())
            .collect();
        let reach = reach.merged();
        let depth = bridge_flow(object, layer, RegionId(0))?.height() * DEPTH;
        let joined = clusters.last().and_then(|c| c.last()).is_some_and(|&last| {
            object.plan[last].print_z >= object.plan[layer].print_z - depth - EPSILON_MM
                && reach.overlaps(&reach_below)
        });
        if joined {
            clusters.last_mut().expect("there is a last one").push(layer);
        } else {
            clusters.push(vec![layer]);
        }
        reach_below = reach;
    }

    let done = job.par_layers(Step::Shells, clusters.len(), |cluster| {
        let mut done: Vec<(LayerId, Vec<Candidate>)> = Vec::new();
        // Most of the work does not need the bridges below.
        for layers in clusters[cluster.index()].chunks(AHEAD) {
            let ready: Vec<Result<_, SliceError>> = layers
                .par_iter()
                .map(|&layer| {
                    job.check()?;
                    let candidates = by_distance(&candidates[layer]);
                    let stretch = Stretch { object, areas, fill, layer, candidates, rotation, direction };
                    Ok((stretch.surroundings(sparse_lines)?, stretch))
                })
                .collect();
            for ready in ready {
                job.check()?;
                let (around, stretch) = ready?;
                let bridges = stretch.run(&around, &done)?;
                done.push((stretch.layer, bridges));
            }
        }
        Ok(done)
    })?;
    let mut out: Layered<Vec<Candidate>> = vec![Vec::new(); candidates.len()].into();
    for (layer, bridges) in done.into_vec().into_iter().flatten() {
        out[layer] = bridges;
    }
    Ok(out)
}

fn bridge_flow(object: &ObjectContext, layer: LayerId, region: RegionId) -> Result<Flow, SliceError> {
    Ok(object.bridging_flow(region, FlowRole::SolidInfill, layer, true)?)
}

struct Stretch<'a> {
    object: &'a ObjectContext,
    areas: &'a Layered<WallAreas>,
    fill: &'a State,
    layer: LayerId,
    /// The areas to bridge, in the order to do so.
    candidates: Vec<&'a Candidate>,
    rotation: f64,
    direction: &'a (dyn Fn(RegionId, LayerId) -> f64 + Sync),
}

/// What there is on a layer and below it, but for bridges.
struct Surroundings {
    /// Where the infill below is sparse as deep as a bridge needs it.
    hollow: MultiPolygon,
    /// How far down that is.
    bottom: f64,
    top: MultiPolygon,
    /// What bridges may cover if it is hollow below.
    internal: MultiPolygon,
    lightning: MultiPolygon,
    /// Everything within the walls.
    whole: MultiPolygon,
    /// The lines of the infill below.
    lines: Vec<Polyline>,
}

impl Stretch<'_> {
    fn surroundings(
        &self,
        sparse_lines: &(dyn Fn(LayerId) -> Result<Vec<Polyline>, SliceError> + Sync),
    ) -> Result<Surroundings, SliceError> {
        let layer_below = self.layer.below().expect("the first layer has no candidates");
        let flow = bridge_flow(self.object, self.layer, self.candidates[0].region)?;
        let bottom = self.object.plan[self.layer].print_z - flow.height() * DEPTH - EPSILON_MM;
        let regions = &self.fill[self.layer];
        let collect = |kinds: &[SurfaceKind]| {
            let mut out = MultiPolygon::new();
            regions.iter().for_each(|r| kinds.iter().for_each(|&k| append(&mut out, r.of(k))));
            out
        };
        let mut lightning = MultiPolygon::new();
        for (region, areas) in self.object.region_ids().zip(regions) {
            if self.object.region(region).sparse_infill.pattern == InfillPattern::Lightning {
                append(&mut lightning, areas.of(Internal));
            }
        }
        Ok(Surroundings {
            hollow: self.hollow_below(bottom),
            bottom,
            top: collect(&[Top]),
            internal: collect(&[Internal, InternalSolid]).closed(SLACK),
            lightning,
            whole: self.areas[self.layer].fill.all().closed(SLACK),
            lines: sparse_lines(layer_below)?,
        })
    }

    fn run(
        &self,
        surroundings: &Surroundings,
        below: &[(LayerId, Vec<Candidate>)],
    ) -> Result<Vec<Candidate>, SliceError> {
        let Surroundings { hollow, bottom, top, internal, lightning, whole, lines } = surroundings;
        let first_flow = bridge_flow(self.object, self.layer, self.candidates[0].region)?;
        let spacing = mm_to_units_f64(first_flow.spacing());
        let filled: Vec<&MultiPolygon> = below
            .iter()
            .rev()
            .take_while(|(layer, _)| self.object.plan[*layer].print_z >= *bottom)
            .flat_map(|(_, bridges)| bridges.iter().map(|b| &b.area))
            .collect();
        let deep = if filled.is_empty() {
            hollow.offset(1.5 * spacing)
        } else {
            hollow.difference(&filled).offset(1.5 * spacing)
        };
        let anchored = || {
            let free = internal.intersection(&deep);
            let anchors = free.offset(-spacing).clip_paths(lines.iter().map(|l| &**l), Keep::Inside);
            (free, Voters::new(anchors.iter().flat_map(|l| l.segments()), f64::INFINITY))
        };
        let (core, (free, anchors)) = rayon::join(|| deep.offset(-4.5 * spacing), anchored);

        let [deep, core, top, free, lightning, whole] =
            [&deep, &core, top, &free, lightning, whole].map(AreaIndex::new);
        let around = Around { top, free, whole, anchors };
        let mut out: Vec<Candidate> = Vec::new();
        let mut bounds: Vec<Rect> = Vec::new();
        for &candidate in &self.candidates {
            let flow = bridge_flow(self.object, self.layer, candidate.region)?;
            let spacing = mm_to_units_f64(flow.spacing());
            let infill = &self.object.region(candidate.region).sparse_infill;
            // Lines that change direction all the time hold a bridge anywhere, but need a closer look.
            let turning =
                matches!(infill.pattern, InfillPattern::HilbertCurve | InfillPattern::OctagramSpiral);
            let grown = candidate.area.offset(spacing);
            let bridged = grown.intersection(&deep.near(grown.bounds(), 0.0));
            let core = core.near(bridged.bounds(), 0.0);
            let bridged: MultiPolygon = bridged.iter().filter(|area| area.overlaps(&core)).collect();
            if bridged.is_empty() {
                continue;
            }
            let over_lightning = bridged.overlaps(&lightning.near(bridged.bounds(), 0.0));
            let known = self.angle_across_curve(
                candidate,
                &bridged,
                turning && !around.anchors.is_empty(),
                self.layer.below().expect("the first layer has no candidates"),
            );
            let bridge = Bridge {
                area: &bridged,
                flow: &flow,
                spacing,
                turning,
                over_lightning,
                known,
                config: self.object.region(candidate.region),
                rotation: if infill.align_to_model { self.rotation } else { 0.0 },
            };
            let found = REACHES.iter().find_map(|&reach| {
                bridge.lay(&around, mm_to_units_f64(reach), reach == REACHES[2], &out, &bounds)
            });
            let (area, angle) = found.expect("nothing is out of the last reach");
            bounds.push(area.bounds());
            out.push(Candidate { area, angle, ..candidate.clone() });
        }
        Ok(out)
    }

    /// Where the infill below is sparse down to a height.
    fn hollow_below(&self, bottom: f64) -> MultiPolygon {
        let (mut sparse, mut dense) = (MultiPolygon::new(), MultiPolygon::new());
        let below = (0..self.layer.0).rev().map(LayerId);
        for (n, layer) in below.enumerate() {
            if n > 0 && self.object.plan[layer].print_z < bottom {
                break;
            }
            for (region, areas) in self.object.region_ids().zip(&self.fill[layer]) {
                let hollow = self.object.region(region).sparse_infill.density.0 < 100.0;
                for (kind, area) in areas.iter() {
                    let is_sparse = kind == Void || (kind == Internal && hollow);
                    append(if is_sparse { &mut sparse } else { &mut dense }, area);
                }
            }
        }
        sparse.closed(SLACK).difference(&dense.closed(SLACK))
    }

    /// The direction that crosses the lines of a curve like Hilbert's, whose lines give no direction when counted.
    fn angle_across_curve(
        &self,
        candidate: &Candidate,
        area: &MultiPolygon,
        applies: bool,
        below: LayerId,
    ) -> Option<f64> {
        let sparse = self.fill[below][candidate.region.index()].of(Internal);
        (applies && area.overlaps(sparse)).then(|| {
            let angle = (self.direction)(candidate.region, below);
            (angle + std::f64::consts::FRAC_PI_2).rem_euclid(std::f64::consts::PI)
        })
    }
}

/// What there is on a layer besides the bridges.
struct Around<'a> {
    top: AreaIndex<&'a MultiPolygon>,
    /// What bridges may cover, not counting other bridges.
    free: AreaIndex<&'a MultiPolygon>,
    /// Everything within the walls.
    whole: AreaIndex<&'a MultiPolygon>,
    /// Lines of the infill below.
    anchors: Voters,
}

/// A bridge to be stretched.
struct Bridge<'a> {
    area: &'a MultiPolygon,
    flow: &'a Flow,
    spacing: f64,
    turning: bool,
    over_lightning: bool,
    /// The angle, where the infill below decides on it.
    known: Option<f64>,
    config: &'a RegionConfig,
    /// By which fixed angles turn.
    rotation: f64,
}

impl Bridge<'_> {
    /// Finds an angle and stretches the bridge until it rests on something. `others` are the bridges before it with their
    /// `bounds`.
    ///
    /// Looks only at what lies within `reach`. Returns `None` if something farther away could matter, unless this is the
    /// `last` try.
    fn lay(
        &self,
        around: &Around,
        reach: f64,
        last: bool,
        others: &[Candidate],
        bounds: &[Rect],
    ) -> Option<(MultiPolygon, f64)> {
        let &Self { area: bridged, flow, spacing, turning, .. } = self;
        let place = bridged.bounds().inflated(reach);
        // Bridges end a line's width behind what holds them.
        let margin = 4.0 * spacing;
        let nearby = place.inflated(margin);
        let mut free = around.free.near(place, margin);
        let covered: Vec<&MultiPolygon> =
            others.iter().zip(bounds).filter(|(_, b)| b.intersects(nearby)).map(|(o, _)| &o.area).collect();
        if !covered.is_empty() {
            free = free.difference(&covered);
        }
        let limits = bridged.union(&free);
        let whole = around.whole.near(place, margin);

        let mut segments: Vec<Segment> = Vec::new();
        let (outer, inner) = rayon::join(|| whole.offset(1.3 * spacing), || limits.offset(0.3 * spacing));
        for area in [outer, inner] {
            segments.extend(area.rings().flat_map(|r| r.segments()));
        }
        segments.extend(around.anchors.near(place));
        let mut supports = Supports { segments: &segments, reach, all: last };
        let angle = match self.known {
            Some(angle) => Some(angle),
            None if around.anchors.is_empty() => {
                let reach = if last { f64::INFINITY } else { reach };
                bridging_angle(bridged, &Voters::new(segments.iter().copied(), reach), supports, spacing)
            }
            None => bridging_angle(bridged, &around.anchors, supports, spacing),
        };
        let mut angle = angle?;
        if self.config.internal_bridge.direction > 0.0 {
            let own = self.config.internal_bridge.direction.to_radians();
            angle = own + if self.config.bridge.relative_direction { angle } else { self.rotation };
        }
        let held;
        if self.over_lightning {
            let near = bridged.offset(mm_to_units_f64(LIGHTNING_REACH));
            supports.all |= place.contains_rect(near.bounds());
            let lines: Vec<[Point; 2]> = segments.iter().map(|s| [s.a, s.b]).collect();
            let lines = near.clip_paths(lines.iter().map(|l| Path::new(l)), Keep::Inside);
            held = lines.iter().flat_map(|l| l.segments()).collect::<Vec<_>>();
            supports.segments = &held;
        }

        let step = if turning { spacing / 4.0 } else { spacing }.max(1.0);
        let mut area = stretch_to_anchors(bridged, supports, flow, angle, step, false)?;
        // Bridges that meet run the same way.
        let near = area.offset(3.0 * spacing);
        let mut others = others.iter().zip(bounds);
        let meets = |&(other, bounds): &(&Candidate, &Rect)| {
            bounds.intersects(near.bounds()) && other.area.overlaps(&near)
        };
        if let Some((other, _)) = others.find(meets) {
            angle = other.angle;
            area = stretch_to_anchors(bridged, supports, flow, angle, step, false)?;
        }
        area = area.opened(0.75 * spacing).closed(spacing);
        if turning && !area.is_empty() {
            // From here on less is left of the reach.
            let (from, to) = (bridged.bounds(), area.bounds());
            let grown = [from.min - to.min, to.max - from.max].map(|d| d.x.max(d.y)).into_iter().max();
            supports.reach -= grown.unwrap_or(0) as f64;
            area = area.union(&stretch_to_anchors(&area, supports, flow, angle, step, true)?);
        }
        let area = area.intersection(&limits).intersection(&whole);
        let area = area.difference(&around.top.near(area.bounds(), 0.0));
        Some((area, angle))
    }
}

/// Starts at the lower left, and goes on with the areas nearest to the first.
fn by_distance(candidates: &[Candidate]) -> Vec<&Candidate> {
    let mut candidates: Vec<&Candidate> = candidates.iter().collect();
    candidates.sort_by_key(|c| {
        let min = c.area.bounds().min;
        (min.x, min.y)
    });
    if let [first, rest @ ..] = &mut candidates[..] {
        let origin = first.area.bounds().max;
        rest.sort_by_key(|c| c.area.bounds().min.distance_sq(origin));
    }
    candidates
}

/// Puts the bridges into the fill areas, and supports them near walls by more solid infill below.
// Orca: PrintObject.cpp::bridge_over_infill, last part
pub(super) fn insert(
    job: &Job,
    object: &ObjectContext,
    lines: &LineTable,
    fill: &State,
    bridges: &Layered<Vec<Candidate>>,
) -> Result<State, SliceError> {
    job.par_layers(Step::Shells, fill.len(), |layer| {
        let mut out = fill[layer].clone();
        let own = &bridges[layer];
        let above = bridges.above(layer).map_or(&[][..], Vec::as_slice);
        if own.is_empty() && above.is_empty() {
            return Ok(out);
        }
        let covered: Vec<&MultiPolygon> = own.iter().map(|b| &b.area).collect();
        let mut rims = MultiPolygon::new();
        for bridge in above {
            let width = mm_to_units_f64(lines.get(layer.above(), bridge.region).solid.spacing());
            append(&mut rims, &bridge.area.difference(&bridge.area.offset(-width)));
        }
        let thickness = object.plan[layer].height as f32;
        for (region, areas) in object.region_ids().zip(&mut out) {
            let width = mm_to_units_f64(lines.get(layer, region).solid.spacing());
            let all = areas.iter().map(|(_, area)| area).collect::<Vec<_>>().snug();
            let near_walls = all.difference(&all.offset(-width));
            let rims = rims.intersection(&near_walls);

            let sparse = areas.of(Internal).difference(&covered).difference(&rims);
            let mut solid = areas.of(InternalSolid).clone();
            append(&mut solid, &rims);
            areas.set(InternalSolid, solid.difference(&covered).snug());
            areas.set(Internal, sparse);
            for bridge in own.iter().filter(|b| b.region == region) {
                let surface = Surface {
                    bridge_angle: Some(bridge.angle as f32),
                    ..Surface::new(InternalBridge, thickness)
                };
                areas.special.push((surface, bridge.area.merged()));
            }
        }
        Ok(out)
    })
}

/// Adds a second layer of bridges across those over infill.
// Orca: PrintObject.cpp::bridge_over_infill, stSecondInternalBridge
pub(super) fn double(
    job: &Job,
    object: &ObjectContext,
    lines: &LineTable,
    fill: State,
) -> Result<State, SliceError> {
    if !matches!(object.config.bridge.extra_layer, ExtraBridgeLayer::All | ExtraBridgeLayer::Internal) {
        return Ok(fill);
    }
    job.par_layers(Step::Shells, fill.len(), |layer| {
        let mut out = fill[layer].clone();
        let Some(below) = layer.below() else { return Ok(out) };
        let width = mm_to_units_f64(lines.get(below, RegionId(0)).solid.width());
        let mut bridge = MultiPolygon::new();
        let mut angle = 0.0;
        for (surface, area) in fill[below].iter().flat_map(|r| &r.special) {
            if surface.kind == InternalBridge {
                append(&mut bridge, area);
                angle = surface.bridge_angle.unwrap_or(0.0);
            }
        }
        let bridge = bridge.opened(width);
        if bridge.is_empty() {
            return Ok(out);
        }
        let bridge = bridge.snug();
        let surface = Surface {
            bridge_angle: Some(angle + std::f32::consts::FRAC_PI_2),
            ..Surface::new(InternalBridge, object.plan[layer].height as f32)
        };
        for areas in &mut out {
            for kind in [Internal, InternalSolid] {
                let mut rest = MultiPolygon::new();
                for area in areas.take(kind).iter() {
                    let mut second = area.intersection(&bridge).opened(width);
                    if second.is_empty() {
                        rest.push(area);
                        continue;
                    }
                    let left = area.difference(&bridge).opened(width);
                    if kind == InternalSolid {
                        // Slivers beside the bridge become part of it, or nothing would cover them.
                        let grown = second.offset(2.0 * SLACK);
                        let min_contact = width * SLACK;
                        for sliver in area.difference(&second).difference(&left).iter() {
                            if sliver.intersection(&grown).area() > min_contact {
                                second.push(sliver);
                            }
                        }
                        second = second.merged();
                    }
                    append(&mut rest, &left.snug());
                    areas.special.push((surface, second));
                }
                areas.set(kind, rest);
            }
        }
        Ok(out)
    })
}
