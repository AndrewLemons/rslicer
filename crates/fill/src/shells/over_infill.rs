//! Bridges over sparse infill: finds solid areas with little below them, and stretches them to the lines that can hold them.

use rslicer_config::Step;
use rslicer_config::enums::{ExtraBridgeLayer, InfillPattern, InternalBridgeFilter};
use rslicer_geometry::{
    AreaOps, EPSILON, EPSILON_MM, ExPolygonRef, Keep, MultiPolygon, Polygon, Polyline, UNITS_PER_MM,
    mm_to_units_f64,
};
use rslicer_print::{
    Flow, FlowRole, Job, LayerId, Layered, ObjectContext, RegionId, SliceError, Surface, SurfaceKind,
    WallAreas,
};

use super::anchoring::{bridging_angle, stretch_to_anchors};
use super::areas::{Areas, LineTable, State, append};
use SurfaceKind::{Internal, InternalBridge, InternalSolid, Top, Void};

const SLACK: f64 = EPSILON as f64;
/// Bridges sag into the infill below, so it has to be hollow almost as deep as a thread is thick.
const DEPTH: f64 = 0.9;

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
    let filter = object.config.surfaces.dont_filter_internal_bridges;
    let margin = if filter == InternalBridgeFilter::Disabled { 3.0 } else { 1.0 };
    job.par_layers(Step::Shells, fill.len(), |layer| {
        let mut out = Vec::new();
        let Some(below) = layer.below() else { return Ok(out) };
        if fill[layer].iter().all(|region| region.of(InternalSolid).is_empty()) {
            return Ok(out);
        }
        let spacing = mm_to_units_f64(lines.get(layer, RegionId(0)).solid.spacing());
        let mut solid_below = MultiPolygon::new();
        for (region, areas) in object.region_ids().zip(&fill[below]) {
            let dense = object.region(region).infill.sparse_infill_density.0 >= 100.0;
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
        if hollow.is_empty() && filter != InternalBridgeFilter::NoFilter {
            return Ok(out);
        }
        for (region, areas) in object.region_ids().zip(&fill[layer]) {
            for solid in areas.of(InternalSolid).iter() {
                let unsupported = solid.intersection(&hollow);
                let area = if filter == InternalBridgeFilter::NoFilter {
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

/// Grows lightning infill a little around the bridges to be, so that it is there to hold them.
///
/// Returns the fill areas for the infill generator only.
// Orca: PrintObject.cpp::bridge_over_infill, "LIGHTNING INFILL SECTION"
pub(super) fn extend_for_lightning(
    object: &ObjectContext,
    fill: &State,
    candidates: &Layered<Vec<Candidate>>,
    layer: LayerId,
) -> Option<Vec<Areas>> {
    let candidates = &candidates[layer];
    let below = fill.get(layer.below()?)?;
    let is_lightning =
        |region: RegionId| object.region(region).infill.sparse_infill_pattern == InfillPattern::Lightning;
    let needed =
        object.region_ids().zip(below).any(|(r, areas)| is_lightning(r) && !areas.of(Internal).is_empty());
    if candidates.is_empty() || !needed {
        return None;
    }
    let mut out = fill[layer].clone();
    for (region, areas) in object.region_ids().zip(&mut out) {
        if areas.of(Internal).is_empty() {
            continue;
        }
        let mut solid = areas.of(InternalSolid).clone();
        for candidate in candidates.iter().filter(|c| c.region == region) {
            let grown = candidate.area.offset(mm_to_units_f64(3.0));
            append(&mut solid, &areas.of(Internal).intersection(&grown));
        }
        let solid = solid.snug();
        areas.set(Internal, areas.of(Internal).difference(&solid));
        areas.set(InternalSolid, solid);
    }
    Some(out)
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
        for &layer in &clusters[cluster.index()] {
            job.check()?;
            let stretch = Stretch { object, areas, fill, layer, rotation, direction };
            let bridges = stretch.run(&candidates[layer], &done, sparse_lines)?;
            done.push((layer, bridges));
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
    rotation: f64,
    direction: &'a (dyn Fn(RegionId, LayerId) -> f64 + Sync),
}

impl Stretch<'_> {
    fn run(
        &self,
        candidates: &[Candidate],
        below: &[(LayerId, Vec<Candidate>)],
        sparse_lines: &(dyn Fn(LayerId) -> Result<Vec<Polyline>, SliceError> + Sync),
    ) -> Result<Vec<Candidate>, SliceError> {
        let mut candidates: Vec<&Candidate> = candidates.iter().collect();
        order_by_distance(&mut candidates);
        let layer_below = self.layer.below().expect("the first layer has no candidates");
        let first_flow = bridge_flow(self.object, self.layer, candidates[0].region)?;
        let spacing = mm_to_units_f64(first_flow.spacing());
        let bottom = self.object.plan[self.layer].print_z - first_flow.height() * DEPTH - EPSILON_MM;

        let mut deep = self.hollow_below(bottom);
        let filled: Vec<&MultiPolygon> = below
            .iter()
            .rev()
            .take_while(|(layer, _)| self.object.plan[*layer].print_z >= bottom)
            .flat_map(|(_, bridges)| bridges.iter().map(|b| &b.area))
            .collect();
        if !filled.is_empty() {
            deep = deep.difference(&filled);
        }
        let deep = deep.offset(1.5 * spacing);

        let regions = &self.fill[self.layer];
        let collect = |kinds: &[SurfaceKind]| {
            let mut out = MultiPolygon::new();
            regions.iter().for_each(|r| kinds.iter().for_each(|&k| append(&mut out, r.of(k))));
            out
        };
        let top = collect(&[Top]);
        let mut free = collect(&[Internal, InternalSolid]).closed(SLACK).intersection(&deep);
        let mut lightning = MultiPolygon::new();
        for (region, areas) in self.object.region_ids().zip(regions) {
            if self.object.region(region).infill.sparse_infill_pattern == InfillPattern::Lightning {
                append(&mut lightning, areas.of(Internal));
            }
        }
        let whole = self.areas[self.layer].fill.all().closed(SLACK);
        let core = deep.offset(-4.5 * spacing);
        let anchors = {
            let lines = sparse_lines(layer_below)?;
            free.offset(-spacing).clip_paths(lines.iter().map(|l| &**l), Keep::Inside)
        };

        let mut out: Vec<Candidate> = Vec::new();
        for candidate in candidates {
            let flow = bridge_flow(self.object, self.layer, candidate.region)?;
            let spacing = mm_to_units_f64(flow.spacing());
            let infill = &self.object.region(candidate.region).infill;
            let bridged = candidate.area.offset(spacing).intersection(&deep);
            let bridged: MultiPolygon = bridged.iter().filter(|area| area.overlaps(&core)).collect();
            if bridged.is_empty() {
                continue;
            }
            let limits = bridged.union(&free);
            // Lines that change direction all the time hold a bridge anywhere, but need a closer look.
            let turning = matches!(
                infill.sparse_infill_pattern,
                InfillPattern::HilbertCurve | InfillPattern::OctagramSpiral
            );

            let mut supports: Vec<Polyline> = Vec::new();
            for area in [whole.offset(1.3 * spacing), limits.offset(0.3 * spacing)] {
                supports.extend(area.rings().map(|r| r.open_at(0)));
            }
            let mut angle = self
                .angle_across_curve(candidate, &bridged, turning && !anchors.is_empty(), layer_below)
                .unwrap_or_else(|| {
                    bridging_angle(&bridged, if anchors.is_empty() { &supports } else { &anchors })
                });
            let shells = &self.object.region(candidate.region).shells;
            if shells.internal_bridge_angle > 0.0 {
                let own = shells.internal_bridge_angle.to_radians();
                angle = if shells.relative_bridge_angle {
                    angle + own
                } else {
                    own + if infill.align_infill_direction_to_model { self.rotation } else { 0.0 }
                };
            }
            supports.extend(anchors.iter().cloned());
            if !lightning.is_empty() && bridged.overlaps(&lightning) {
                let near = bridged.offset(mm_to_units_f64(10.0));
                supports = near.clip_paths(supports.iter().map(|l| &**l), Keep::Inside);
            }

            let step = if turning { spacing / 4.0 } else { spacing }.max(1.0);
            let mut area = stretch_to_anchors(&bridged, &supports, &flow, angle, step, false);
            // Bridges that meet run the same way.
            let near = area.offset(3.0 * spacing);
            let meets = |other: &&Candidate| {
                other.area.bounds().intersects(near.bounds()) && other.area.overlaps(&near)
            };
            if let Some(other) = out.iter().find(meets) {
                angle = other.angle;
                area = stretch_to_anchors(&bridged, &supports, &flow, angle, step, false);
            }
            area = area.opened(0.75 * spacing).closed(spacing);
            if turning && !area.is_empty() {
                area = area.union(&stretch_to_anchors(&area, &supports, &flow, angle, step, true));
            }
            area = area.intersection(&limits).intersection(&whole).difference(&top);
            free = free.difference(&area);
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
                let hollow = self.object.region(region).infill.sparse_infill_density.0 < 100.0;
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

/// Starts at the lower left, and goes on with the areas nearest to the first.
fn order_by_distance(candidates: &mut [&Candidate]) {
    candidates.sort_by_key(|c| {
        let min = c.area.bounds().min;
        (min.x, min.y)
    });
    if let [first, rest @ ..] = candidates {
        let origin = first.area.bounds().max;
        rest.sort_by_key(|c| c.area.bounds().min.distance_sq(origin));
    }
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
    if !matches!(
        object.config.surfaces.enable_extra_bridge_layer,
        ExtraBridgeLayer::All | ExtraBridgeLayer::Internal
    ) {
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
