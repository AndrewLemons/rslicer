//! What each part of a slice has above and below it.

use rslicer_config::Step;
use rslicer_config::enums::{
    CounterboreBridging, ExtraBridgeLayer, SupportType, TopSurfaceExpansionDirection,
};
use rslicer_geometry::{AreaOps, EPSILON, Join, MultiPolygon, RectIndex, mm_to_units_f64};
use rslicer_print::{
    IslandLayer, Job, LayerId, Layered, ObjectContext, RegionAreas, RegionId, SliceError, SurfaceKind,
    WallAreas,
};

use super::areas::{Areas, LineTable, Lines, State, append};
use SurfaceKind::{Bottom, BottomBridge, Internal, InternalSolid, Top};

/// Sorts the slices of all regions into top, bottom and internal areas.
// Orca: PrintObject.cpp::detect_surfaces_type
pub(super) fn classify(
    job: &Job,
    object: &ObjectContext,
    lines: &LineTable,
    islands: &Layered<IslandLayer>,
    outlines: &Layered<RegionAreas>,
    areas: &Layered<WallAreas>,
) -> Result<State, SliceError> {
    let spiral = object.print.spiral.spiral_mode;
    let layers = object.plan.len();
    let solid_layers = if spiral { spiral_shell_layers(object) } else { layers };
    let exposed = job.par_layers(Step::Shells, layers, |layer| {
        let classify = |region| {
            let slice = outlines[layer].region(region).to_multi_polygon();
            let mut out = Areas::default();
            // The bottom of a vase is solid up to its last layer. Above that there is only the wall.
            if spiral && layer.index() + 1 >= solid_layers.max(2) {
                out.set(if layer.index() + 1 == solid_layers { Top } else { Internal }, slice);
                return out;
            }
            let view =
                View { object, layer, region, lines: lines.get(layer, region), islands, outlines, areas };
            view.classify(&slice)
        };
        Ok(object.region_ids().map(classify).collect::<Vec<_>>())
    })?;
    if matches!(
        object.config.surfaces.enable_extra_bridge_layer,
        ExtraBridgeLayer::All | ExtraBridgeLayer::External
    ) {
        return double_bridges(job, object, lines, &exposed);
    }
    Ok(exposed)
}

/// Number of layers that get a solid bottom in spiral mode.
pub(super) fn spiral_shell_layers(object: &ObjectContext) -> usize {
    let layers = object.regions.first().map_or(0, |r| r.config.shells.bottom_shell_layers);
    usize::try_from(layers).unwrap_or(0).min(object.plan.len())
}

struct View<'a> {
    object: &'a ObjectContext,
    layer: LayerId,
    region: RegionId,
    lines: &'a Lines,
    islands: &'a Layered<IslandLayer>,
    outlines: &'a Layered<RegionAreas>,
    areas: &'a Layered<WallAreas>,
}

impl View<'_> {
    fn classify(&self, slice: &MultiPolygon) -> Areas {
        let config = self.object.region(self.region);
        let interfaces = self.object.config.slicing.interface_shells && !self.object.print.spiral.spiral_mode;
        // Slivers, as sloping walls make them, are not worth a surface of their own.
        let sliver = mm_to_units_f64(self.lines.outer.width()) / 10.0;
        let mut whole = slice.clone();
        if config.walls.counterbore_hole_bridging == CounterboreBridging::SacrificialLayer {
            // The layer that closes the hole is not part of the slice.
            append(&mut whole, &self.areas[self.layer].fill.region(self.region).to_multi_polygon());
            whole = whole.merged();
        }

        let mut top = match self.islands.above(self.layer) {
            Some(_) if interfaces => {
                let above = self.outlines[self.layer.above()].region(self.region).to_multi_polygon();
                whole.difference(&above.snug()).opened(sliver)
            }
            Some(above) => whole.difference(&above.areas().snug()).opened(sliver),
            None => slice.clone(),
        };
        let mut bottom = MultiPolygon::new();
        let mut bridge = MultiPolygon::new();
        if let Some(below) = self.islands.below(self.layer) {
            let hanging = whole.difference(&below.areas().snug()).opened(sliver);
            *(if self.is_supported() { &mut bottom } else { &mut bridge }) = hanging;
            if interfaces {
                let below_id = LayerId(self.layer.0 - 1);
                let own = self.outlines[below_id].region(self.region).to_multi_polygon();
                let resting = whole.intersection(below.areas()).difference(&own.snug()).opened(sliver);
                append(&mut bottom, &resting);
            }
        } else {
            bottom = slice.clone();
        }
        if self.layer != LayerId::FIRST {
            self.close_cracks(&top, &mut bottom, &mut bridge);
        }
        if !top.is_empty() && !(bottom.is_empty() && bridge.is_empty()) {
            top = top.difference(&(&bottom, &bridge));
        }
        self.expand_top(&whole, &mut top, &bottom, &bridge);

        let mut out = Areas::default();
        out.set(Internal, whole.difference(&(&top, &(&bottom, &bridge))));
        out.set(Top, top);
        out.set(Bottom, bottom);
        out.set(BottomBridge, bridge);
        out
    }

    /// Whether support carries every bottom without a gap, so that none has to be bridged.
    fn is_supported(&self) -> bool {
        let support = &self.object.config.support;
        support.enable_support
            && support.support_top_z_distance == 0.0
            && match support.support_type {
                SupportType::NormalAuto => !support.bridge_no_support,
                SupportType::TreeAuto => {
                    support.support_interface_top_layers > 0
                        && support.max_bridge_length == 0.0
                        && !support.support_critical_regions_only
                }
                SupportType::NormalManual | SupportType::TreeManual => false,
            }
    }

    /// Where a narrow strip has air above and below, leaves it to the top, unless it belongs to a larger bottom.
    fn close_cracks(&self, top: &MultiPolygon, bottom: &mut MultiPolygon, bridge: &mut MultiPolygon) {
        if top.is_empty() || (bottom.is_empty() && bridge.is_empty()) {
            return;
        }
        let narrow = 1.5 * mm_to_units_f64(self.lines.outer.width());
        let slack = f64::from(EPSILON);
        let boxes =
            |areas: &MultiPolygon| RectIndex::new(areas.iter().map(|a| a.bounds().inflated(slack)).collect());
        let (bottom_boxes, bridge_boxes) = (boxes(bottom), boxes(bridge));
        let mut cracks = MultiPolygon::new();
        for crack in top.intersection(&(&*bottom, &*bridge)).iter() {
            if !crack.offset(-narrow).is_empty() {
                continue;
            }
            let is_edge_of = |area: rslicer_geometry::ExPolygonRef<'_>| {
                area.area() > 2.0 * crack.area()
                    && crack.difference(&area.snug()).is_empty()
                    && !area.difference(&crack).offset(-narrow).is_empty()
            };
            let around = |areas: &MultiPolygon, boxes: &RectIndex| {
                let is_around = |&i: &usize| boxes.boxes()[i].contains_rect(crack.bounds());
                let near = boxes.near(crack.bounds()).into_iter().filter(is_around);
                near.filter_map(|i| areas.get(i)).any(is_edge_of)
            };
            if !around(bottom, &bottom_boxes) && !around(bridge, &bridge_boxes) {
                cracks.push(crack);
            }
        }
        if !cracks.is_empty() {
            let grown = cracks.offset(narrow);
            *bottom = bottom.difference(&grown);
            *bridge = bridge.difference(&grown);
        }
    }

    /// Lets the top grow under the walls of what stands on it, as the settings ask for.
    fn expand_top(
        &self,
        whole: &MultiPolygon,
        top: &mut MultiPolygon,
        bottom: &MultiPolygon,
        bridge: &MultiPolygon,
    ) {
        let config = self.object.region(self.region);
        let shells = &config.shells;
        if shells.top_surface_expansion <= 0.0
            || shells.top_shell_layers <= 0
            || shells.top_surface_density.0 <= 0.0
            || top.is_empty()
        {
            return;
        }
        let distance = mm_to_units_f64(shells.top_surface_expansion);
        let margin = mm_to_units_f64(shells.top_surface_expansion_margin);
        let walls = if config.walls.only_one_wall_top {
            config.walls.wall_loops.min(1)
        } else {
            config.walls.wall_loops
        };
        let wall_band = match walls {
            ..=0 => 0.0,
            n => mm_to_units_f64(self.lines.outer.width() + self.lines.inner.spacing() * f64::from(n - 1)),
        };
        let min_top = mm_to_units_f64(self.lines.top.width());
        let mut grown = top.clone();
        for island in whole.merged().iter() {
            let infill = if wall_band > 0.0 { island.offset(-wall_band) } else { island.merged() };
            let own = top.intersection(&infill);
            if own.opened(min_top).is_empty() {
                continue; // Nothing of this top shows between the walls.
            }
            let mut expanded = own.offset_with(distance, Join::Miter { limit: 2.0 });
            if shells.top_surface_expansion_direction != TopSurfaceExpansionDirection::InwardAndOutward {
                let filled = own.iter().map(|area| area.contour()).collect::<Vec<_>>();
                let filled = filled.merged();
                expanded = if shells.top_surface_expansion_direction == TopSurfaceExpansionDirection::Inward {
                    expanded.intersection(&filled)
                } else {
                    expanded.difference(&filled.difference(&own))
                };
            }
            let allowed = if margin > 0.0 { infill.offset(-margin) } else { infill };
            append(&mut grown, &expanded.intersection(&allowed));
        }
        *top = grown.difference(&(bottom, bridge));
    }
}

/// Turns the sparse infill right above bridges into a second layer of bridges.
// Orca: PrintObject.cpp::detect_surfaces_type, enable_extra_bridge_layer
fn double_bridges(
    job: &Job,
    object: &ObjectContext,
    lines: &LineTable,
    exposed: &State,
) -> Result<State, SliceError> {
    job.par_layers(Step::Shells, exposed.len(), |layer| {
        let mut out = exposed[layer].clone();
        let Some(below) = layer.below() else { return Ok(out) };
        for (region, areas) in object.region_ids().zip(&mut out) {
            let bridge = exposed[below][region.index()].of(BottomBridge);
            if bridge.is_empty() {
                continue;
            }
            // Bridges that the walls cover alone need none.
            let lines = lines.get(below, region);
            let inner_walls = f64::from((object.region(region).walls.wall_loops - 1).max(0));
            let walls = mm_to_units_f64(lines.outer.width() + lines.inner.width() * inner_walls);
            let mut second = areas.of(Internal).intersection(&bridge.snug()).opened(walls);
            if !areas.of(Top).is_empty() && !second.is_empty() {
                second = second.difference(&areas.of(Top).offset(walls).snug());
            }
            let rest = areas.of(Internal).difference(&second.snug());
            areas.set(Internal, rest);
            append(areas.of_mut(BottomBridge), &second.snug());
        }
        Ok(out)
    })
}

/// Cuts the kinds down to what the walls leave, and applies settings that turn whole kinds into others.
// Orca: LayerRegion.cpp::slices_to_fill_surfaces_clipped, prepare_fill_surfaces
pub(super) fn clip_to_fill(
    job: &Job,
    object: &ObjectContext,
    exposed: &State,
    areas: &Layered<WallAreas>,
) -> Result<State, SliceError> {
    let spiral = object.print.spiral.spiral_mode;
    job.par_layers(Step::Shells, exposed.len(), |layer| {
        let clip = |region: RegionId| {
            let fill = areas[layer].fill.region(region).to_multi_polygon();
            let config = object.region(region);
            let mut out = exposed[layer][region.index()].map(|area| area.intersection(&fill));
            if !spiral && config.shells.top_shell_layers <= 0 {
                out.convert(Top, Internal);
            }
            if config.shells.bottom_shell_layers <= 0 {
                out.convert(Bottom, Internal);
                out.convert(BottomBridge, Internal);
            }
            if !spiral && config.infill.sparse_infill_density.0 >= 100.0 {
                out.convert(Internal, InternalSolid);
            }
            out
        };
        Ok(object.region_ids().map(clip).collect())
    })
}
