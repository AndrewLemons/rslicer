//! Colours tops and bottoms as they are painted, down through the shell.

use rslicer_geometry::{AreaOps, MultiPolygon, mm_to_units_f64};
use rslicer_mesh::{Slabs, SliceParams, slice, slice_slabs};
use rslicer_print::{Flow, FlowRole, LayerId, ObjectContext, SliceError};

use super::super::{Phases, append};
use super::{Brush, MIN_AREA};
use crate::plate::PrintObject;

/// How a colour prints on a layer.
#[derive(Clone, Copy, Debug, Default)]
struct Stats {
    /// Room for two walls, in units.
    walls: f64,
    /// Areas narrower than twice this do not print.
    opening: f64,
    top_layers: usize,
    bottom_layers: usize,
}

/// The visible top and bottom of each layer with the shells under them, for unpainted areas and each of the brush's states.
// Orca: MultiMaterialSegmentation.cpp::segmentation_top_and_bottom_layers
pub fn project(
    phases: &Phases,
    context: &ObjectContext,
    object: &PrintObject,
    brush: &Brush,
    outlines: &[MultiPolygon],
) -> Result<Vec<Vec<MultiPolygon>>, SliceError> {
    let count = outlines.len();
    let zs: Vec<f32> = context.plan.layers()[..count].iter().map(|l| l.slice_z as f32).collect();
    let states: Vec<u8> = std::iter::once(0).chain(brush.states.iter().copied()).collect();
    let empty = || vec![vec![MultiPolygon::new(); states.len()]; count];

    let (mut tops, mut bottoms) = (empty(), empty());
    for (part, object_part) in object.object.parts.iter().enumerate() {
        if object_part.kind != crate::snapshot::PartKind::Solid {
            continue;
        }
        let transform = object.part_transform(part);
        let facets =
            brush.parts.iter().find(|(p, _)| *p == part).map(|(_, paint)| paint.facets(&object_part.mesh));
        for (k, &state) in states.iter().enumerate() {
            let patch;
            let mesh = match &facets {
                Some(facets) => {
                    patch = facets.joined_patch(state).mesh;
                    &patch
                }
                None if state == 0 => &*object_part.mesh,
                None => continue,
            };
            if mesh.is_empty() {
                continue;
            }
            let Slabs { top, bottom } = phases.mesh(81..82, |monitor| {
                if mesh.bounds_transformed(&transform).min.z >= -0.001 {
                    return slice_slabs(mesh, &zs, &transform, monitor);
                }
                // What lies below the bed is cut off, and what the bed cuts is the bottom.
                let from_bed: Vec<f32> = std::iter::once(0.0).chain(zs.iter().copied()).collect();
                let mut slabs = slice_slabs(mesh, &from_bed, &transform, monitor)?;
                slabs.top.remove(0);
                slabs.bottom.remove(0);
                let cut =
                    slice(mesh, &zs[..1], &SliceParams { transform, ..SliceParams::default() }, monitor)?;
                slabs.bottom[0] = slabs.bottom[0].union(&cut);
                Ok(slabs)
            })?;
            for (to, from) in [(&mut tops, top), (&mut bottoms, bottom)] {
                for (layer, area) in from.into_iter().enumerate() {
                    append(&mut to[layer][k], area);
                }
            }
        }
    }

    // What another part covers is not visible.
    let raw = tops.into_iter().zip(bottoms).collect();
    let visible = phases.layers(82..82, raw, |layer, (tops, bottoms): (Vec<MultiPolygon>, _)| {
        let above = outlines.get(layer.index() + 1);
        let below = layer.below().and_then(|l| outlines.get(l.index()));
        let clean = |areas: Vec<MultiPolygon>, cover: Option<&MultiPolygon>| {
            areas
                .into_iter()
                .enumerate()
                .map(|(k, area)| {
                    let area = area.merged().without_small(MIN_AREA);
                    if area.is_empty() {
                        return Ok(area);
                    }
                    let area = cover.map_or_else(|| area.clone(), |c| area.difference(c));
                    let opening = stats(context, layer, k.checked_sub(1).map(|k| brush.states[k]))?.opening;
                    Ok(area.opened(opening))
                })
                .collect::<Result<Vec<_>, SliceError>>()
        };
        Ok((clean(tops, above)?, clean(bottoms, below)?))
    })?;

    // Every layer collects what reaches it from the layers within a shell's thickness.
    phases.layers(82..83, (0..count).collect(), |_, i: usize| {
        let mut own = Vec::with_capacity(states.len());
        let mut shells = Vec::with_capacity(states.len());
        for k in 0..states.len() {
            let color = k.checked_sub(1).map(|k| brush.states[k]);
            let mut shell = MultiPolygon::new();
            let most = most_layers(context, color);
            // Layers next to the bed or the top have no shell of their own to colour.
            for (source, (tops, _)) in visible.iter().enumerate().take(i + most.0).skip(i + 1) {
                if i > 0 && !tops[k].is_empty() {
                    let stats = stats(context, LayerId::from_index(source), color)?;
                    if source - i < stats.top_layers {
                        reach(&tops[k], outlines, (source, i), stats, &mut shell);
                    }
                }
            }
            for (source, (_, bottoms)) in
                visible.iter().enumerate().take(i).skip((i + 1).saturating_sub(most.1))
            {
                if !bottoms[k].is_empty() {
                    let stats = stats(context, LayerId::from_index(source), color)?;
                    if i - source < stats.bottom_layers {
                        reach(&bottoms[k], outlines, (source, i), stats, &mut shell);
                    }
                }
            }
            own.push([&visible[i].1[k], &visible[i].0[k]].merged());
            shells.push(shell);
        }
        // What is visible here goes before what lies under another surface.
        let all_own = own.merged();
        for (own, shell) in own.iter_mut().zip(shells).filter(|(_, shell)| !shell.is_empty()) {
            *own = own.union(&shell.merged().difference(&all_own));
        }
        let mut taken = MultiPolygon::new();
        for k in (1..states.len()).chain([0]) {
            if !taken.is_empty() && !own[k].is_empty() {
                own[k] = own[k].difference(&taken);
            }
            taken.extend(own[k].iter());
        }
        Ok(own)
    })
}

/// Adds the part of a visible surface that a layer `steps` further inside continues, one more pair of walls in on each.
fn reach(
    surface: &MultiPolygon,
    outlines: &[MultiPolygon],
    (source, target): (usize, usize),
    stats: Stats,
    out: &mut MultiPolygon,
) {
    let steps = source.abs_diff(target);
    let bounds = surface.bounds();
    let distance = steps as f64 * stats.walls;
    // Only what is near the surface matters.
    let window: rslicer_geometry::Polygon = bounds.inflated(4.0 * distance + 1000.0).into();
    let between = if source < target { source..target + 1 } else { target..source + 1 };
    let mut solid = window.merged();
    for outline in &outlines[between] {
        solid = solid.intersection(outline);
        if solid.is_empty() {
            return;
        }
    }
    let area = surface.intersection(&solid.offset(-distance)).opened(stats.opening);
    append(out, area);
}

/// The most layers that the tops and bottoms of a colour reach, over all regions.
fn most_layers(context: &ObjectContext, color: Option<u8>) -> (usize, usize) {
    let mut most = (0, 0);
    for region in context.regions.iter().filter(|r| prints(r, color)) {
        let (top, bottom) = depths(&region.config);
        most = (most.0.max(top), most.1.max(bottom));
    }
    most
}

fn prints(region: &rslicer_print::RegionContext, color: Option<u8>) -> bool {
    color.is_none_or(|c| region.config.walls.outer_wall_filament_id == i32::from(c))
}

/// How many layers deep a painted top or bottom is coloured. Without a setting, as deep as the shell.
// Orca: MultiMaterialSegmentation.cpp::color_penetration_layers
fn depths(config: &rslicer_config::RegionConfig) -> (usize, usize) {
    let shells = &config.shells;
    let depth = |own: i32, shell: i32| usize::try_from(if own > 0 { own } else { shell }).unwrap_or(0);
    (
        depth(shells.top_color_penetration_layers, shells.top_shell_layers),
        depth(shells.bottom_color_penetration_layers, shells.bottom_shell_layers),
    )
}

/// `None` stands for unpainted areas, which any region may be under.
fn stats(context: &ObjectContext, layer: LayerId, color: Option<u8>) -> Result<Stats, SliceError> {
    let height = context.plan[layer].height;
    let mut out = Stats::default();
    let (mut widest, mut spacing) = (0.0f64, 0.0);
    for (region, id) in context.regions.iter().zip(context.region_ids()).filter(|(r, _)| prints(r, color)) {
        let role = FlowRole::OuterWall;
        let filament = context.filament(id, role);
        let nozzle = context.tools.nozzle(filament).diameter;
        let setting = region.config.walls.outer_wall_line_width;
        let width = role.resolve_width(setting, context.config.slicing.line_width, nozzle);
        widest = widest.max(width);
        spacing = Flow::new(width, height, nozzle)?.spacing();
        let has_gap_fill =
            region.config.speed.gap_infill_speed.at(context.tools.tool(filament).index()) > 0.0;
        // With gap fill, a line of half the width still prints; without, it takes two that overlap a bit.
        let narrowest = if has_gap_fill { 0.5 * width } else { width + 0.7 * spacing };
        out.opening = mm_to_units_f64(0.5 * narrowest);
        let (top, bottom) = depths(&region.config);
        out.top_layers = out.top_layers.max(top);
        out.bottom_layers = out.bottom_layers.max(bottom);
    }
    out.walls = mm_to_units_f64(widest + spacing);
    Ok(out)
}
