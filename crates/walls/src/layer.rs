//! The walls of one layer.

use rslicer_config::RegionConfig;
use rslicer_config::enums::CounterboreBridging;
use rslicer_geometry::{AreaIndex, AreaOps, ExPolygonRef, MultiPolygon, UNITS_PER_MM};
use rslicer_print::{
    FlowRole, IslandFinder, IslandId, IslandLayer, LayerId, Layered, ObjectContext, RegionAreas, RegionId,
    SliceError, Toolpaths, WallAreas,
};

use crate::arachne::Arachne;
use crate::context::{Context, is_variable, printable};
use crate::fuzzy::{Fuzzy, Place};
use crate::trace::Tracer;
use crate::{classic, counterbore, extra, variable};

pub fn layer(
    arachne: &mut Arachne,
    object: &ObjectContext,
    layer: LayerId,
    islands: &Layered<IslandLayer>,
    outlines: &Layered<RegionAreas>,
    rotation: f64,
) -> Result<(Toolpaths, WallAreas), SliceError> {
    let below = islands.below(layer).map(|below| printable(object, below.areas()));
    let regions = &outlines[layer];
    let mut toolpaths = Toolpaths::new();
    let mut fill = vec![MultiPolygon::new(); regions.region_count()];
    let mut without_overlap = fill.clone();

    let own_islands = islands[layer].finder();
    for group in compatible(object, regions) {
        let region = main_region(object, &group);
        let config = object.region(region);
        let same_above;
        let above = if object.config.shell.interface {
            same_above = outlines.above(layer).map(|above| above.region(region).to_multi_polygon());
            same_above.as_ref()
        } else {
            islands.above(layer).map(IslandLayer::areas)
        };
        let whole = if let [only] = group[..] {
            regions.region(only).to_multi_polygon()
        } else {
            let all: Vec<ExPolygonRef<'_>> =
                group.iter().flat_map(|&region| regions.region(region).iter()).collect();
            all.snug()
        };

        let place = Place {
            layer: object.plan.number_from_bed(layer),
            slice_z: object.plan[layer].slice_z,
            height: object.plan[layer].height,
            outer_width: object.flow(region, FlowRole::OuterWall, layer)?.width() * UNITS_PER_MM,
            below: below.as_ref(),
        };
        let parts = group.iter().map(|&id| (object.region(id), regions.region(id).to_multi_polygon()));
        let fuzzy = Fuzzy::new(parts, &place);
        let is_fuzzy = fuzzy.affects(false) || fuzzy.affects(true);
        let (above, below) = (above.map(AreaIndex::new), below.as_ref().map(AreaIndex::new));
        let cx = Context::new(object, region, layer, below.as_ref(), above.as_ref(), is_fuzzy)?;
        let supported = below.as_ref().filter(|_| config.wall.detect_overhang);
        let supported = supported.map(|below| below.area().offset(cx.nozzle / 2.0));
        let mut tracer = Tracer::new(&cx, fuzzy, supported.as_ref())?;

        let extra = config.overhang.extra_walls && !cx.spiral && config.wall.loops > 0;
        let supported = supported.as_ref().filter(|_| extra).map(AreaIndex::new);
        let (areas, bridged) = counterbore::split(&cx, whole, rotation);
        let (mut group_fill, mut group_clean) = (bridged.clone(), bridged);
        for area in areas.iter() {
            let mut walls = if is_variable(&object.config, cx.spiral) {
                variable::walls(&cx, area, arachne)
            } else {
                classic::walls(&cx, area)
            };
            let mut lines = Vec::new();
            if let Some(supported) = &supported {
                let filled;
                (lines, filled) = extra::over_overhangs(&cx, &walls.fill, supported);
                if !lines.is_empty() {
                    walls.fill = walls.fill.difference(&filled);
                }
            }
            tracer.write(walls.walls, &lines, &walls.gaps, island_of(&own_islands, area), &mut toolpaths);
            group_fill.extend(walls.fill.iter());
            group_clean.extend(walls.without_overlap.iter());
        }

        if let [only] = group[..] {
            // Infill of neighbours may overlap.
            fill[only.index()] = group_fill.merged();
            without_overlap[only.index()] = group_clean.merged();
            continue;
        }
        for &id in &group {
            fill[id.index()] = group_fill.intersection(&regions.region(id));
            without_overlap[id.index()] = group_clean.intersection(&regions.region(id));
        }
        if config.bridge.counterbore_holes != CounterboreBridging::None {
            // Bridges across holes lie in no region.
            let all: Vec<ExPolygonRef<'_>> =
                group.iter().flat_map(|&region| regions.region(region).iter()).collect();
            let all = all.snug();
            fill[group[0].index()].extend(group_fill.difference(&all).iter());
            without_overlap[group[0].index()].extend(group_clean.difference(&all).iter());
        }
    }
    toolpaths.shrink_to_fit();
    let areas = |areas: Vec<MultiPolygon>| {
        let mut areas = RegionAreas::from_regions(areas.iter().map(|areas| areas.iter()));
        areas.shrink_to_fit();
        areas
    };
    Ok((toolpaths, WallAreas { fill: areas(fill), without_overlap: areas(without_overlap) }))
}

/// Regions with walls alike, which get common ones.
// Orca: Layer.cpp::Layer::make_perimeters
fn compatible(object: &ObjectContext, regions: &RegionAreas) -> Vec<Vec<RegionId>> {
    let mut groups: Vec<Vec<RegionId>> = Vec::new();
    for (id, areas) in regions.regions() {
        if areas.is_empty() {
            continue;
        }
        let known = groups.iter_mut().find(|group| {
            let first = object.region(group[0]);
            let tool = |id| object.tools.tool(object.filament(id, FlowRole::OuterWall)).index();
            tool(group[0]) == tool(id) && are_alike(first, object.region(id), tool(id))
        });
        match known {
            Some(group) => group.push(id),
            None => groups.push(vec![id]),
        }
    }
    groups
}

// Orca: Layer.cpp::Layer::is_perimeter_compatible
fn are_alike(a: &RegionConfig, b: &RegionConfig, tool: usize) -> bool {
    macro_rules! same {
        ($($($part:ident).+,)*) => { [$(a.$($part).+ == b.$($part).+),*] };
    }
    macro_rules! same_speed {
        ($($name:ident),*) => { [$(a.speed.$name.at(tool) == b.speed.$name.at(tool)),*] };
    }
    let settings = same! {
        filament_for.outer_wall,
        filament_for.inner_wall,
        wall.loops,
        wall.order,
        gap_fill.min_length,
        wall.detect_overhang,
        wall.unsupported_last,
        overhang.reversal.enabled,
        overhang.reversal.threshold,
        wall.direction,
        line_width.inner_wall,
        line_width.outer_wall,
        wall.detect_thin,
        wall.single_on_first_layer,
        wall.single_on_top,
        wall.single_on_top_threshold,
        wall.infill_first,
        sparse_infill.wall_overlap,
        solid_infill.wall_overlap,
        seam.scarf.walls,
        seam.scarf.conditional,
        seam.scarf.angle_threshold,
        seam.scarf.overhang_threshold,
        seam.scarf.speed,
        seam.scarf.flow_ratio,
        seam.scarf.start_height,
        seam.scarf.entire_loop,
        seam.scarf.min_length,
        seam.scarf.steps,
        seam.scarf.inner_walls,
    };
    let speeds = same_speed!(inner_wall, outer_wall, small_wall, small_support_wall, gap_fill);
    settings.iter().chain(&speeds).all(|&same| same)
}

/// The region whose settings count: the one with the densest infill.
fn main_region(object: &ObjectContext, group: &[RegionId]) -> RegionId {
    let density = |id: RegionId| object.region(id).sparse_infill.density.0;
    let denser = |best: RegionId, id: RegionId| if density(id) > density(best) { id } else { best };
    group.iter().copied().reduce(denser).unwrap_or(group[0])
}

fn island_of(islands: &IslandFinder<'_>, area: ExPolygonRef<'_>) -> IslandId {
    let find = |area: ExPolygonRef<'_>| area.points().iter().find_map(|&p| islands.at(p));
    // Merged areas are slightly larger than their island.
    find(area).or_else(|| area.offset(-10.0).iter().find_map(find)).unwrap_or(IslandId(0))
}
