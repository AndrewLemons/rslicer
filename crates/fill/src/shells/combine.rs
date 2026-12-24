//! Prints infill once for several layers.

use rslicer_config::Step;
use rslicer_config::enums::InfillPattern;
use rslicer_geometry::{AreaOps, EPSILON_MM, MultiPolygon, mm_to_units_f64};
use rslicer_print::{FlowRole, Job, LayerId, ObjectContext, RegionId, SliceError, Surface, SurfaceKind};

use super::areas::{LineTable, State, append};
use SurfaceKind::{Internal, InternalSolid, Void};

/// Leaves out infill where all layers of a group have it, for the topmost of them to fill in one go.
// Orca: PrintObject.cpp::combine_infill
pub(super) fn combine_infill(
    job: &Job,
    object: &ObjectContext,
    lines: &LineTable,
    fill: &mut State,
) -> Result<(), SliceError> {
    for region in object.region_ids() {
        let infill = &object.region(region).infill;
        let density = infill.sparse_infill_density.0;
        if !infill.infill_combination || density <= 0.0 {
            continue;
        }
        let groups = groups(object, region);
        // Each group concerns its own layers only.
        let combined = job.par_layers(Step::Shells, groups.len(), |group| {
            let (first, count) = groups[group.index()];
            Ok(combine(object, lines, fill, region, first, count))
        })?;
        for ((first, _), layers) in groups.iter().zip(combined.into_vec()) {
            for (i, areas) in layers.into_iter().enumerate() {
                fill[LayerId::from_index(first + i)][region.index()] = areas;
            }
        }
    }
    Ok(())
}

/// Runs of layers that together are no higher than the nozzle allows, as first layer and count.
fn groups(object: &ObjectContext, region: RegionId) -> Vec<(usize, usize)> {
    let nozzle = |role| object.tools.nozzle(object.filament(region, role)).diameter;
    let nozzle = nozzle(FlowRole::SparseInfill).min(nozzle(FlowRole::SolidInfill));
    let limit = object.region(region).infill.infill_combination_max_layer_height.over(nozzle);
    let max_height = if limit > 0.0 { limit.min(nozzle) } else { nozzle };
    let mut out = Vec::new();
    let mut height = 0.0;
    let start = usize::from(object.is_on_bed(LayerId::FIRST));
    let mut first = start;
    for i in start..object.plan.len() {
        let layer = object.plan[LayerId::from_index(i)].height;
        if height + layer >= max_height + EPSILON_MM {
            out.push((first, i - first));
            (first, height) = (i, 0.0);
        }
        height += layer;
    }
    out.push((first, object.plan.len().saturating_sub(first)));
    out.retain(|&(_, count)| count > 1);
    out
}

fn combine(
    object: &ObjectContext,
    lines: &LineTable,
    fill: &State,
    region: RegionId,
    first: usize,
    count: usize,
) -> Vec<super::areas::Areas> {
    let config = object.region(region);
    let solid = config.infill.sparse_infill_density.0 >= 100.0;
    let (kind, pattern) = if solid {
        (InternalSolid, config.shells.internal_solid_infill_pattern)
    } else {
        (Internal, config.infill.sparse_infill_pattern)
    };
    let ids = (first..first + count).map(LayerId::from_index);
    let mut out: Vec<_> = ids.clone().map(|i| fill[i][region.index()].clone()).collect();

    let mut common = out[0].of(kind).merged();
    for areas in &out[1..] {
        common = areas.of(kind).intersection(&common);
    }
    let min_area = mm_to_units_f64(lines.get(LayerId::from_index(first), region).solid.spacing()).powi(2);
    let common: MultiPolygon = common.iter().filter(|area| area.area() > min_area).collect();
    if common.is_empty() {
        return out;
    }
    // Lines that end at walls overlap them. Without some distance, those of the layers below would lie under the thick ones.
    use InfillPattern as P;
    let ends_at_walls = matches!(
        pattern,
        P::Rectilinear
            | P::Monotonic
            | P::Grid
            | P::LateralLattice
            | P::Line
            | P::Honeycomb
            | P::LateralHoneycomb
    );
    let last = lines.get(LayerId::from_index(first + count - 1), region);
    let clearance = 0.5 * last.inner.width() + if ends_at_walls { 1.5 } else { 0.5 } * last.solid.width();
    let mut grown = MultiPolygon::new();
    common.iter().for_each(|area| append(&mut grown, &area.offset(mm_to_units_f64(clearance))));

    for (i, areas) in out.iter_mut().enumerate() {
        let all = areas.take(kind);
        areas.set(kind, all.difference(&grown));
        if i + 1 == count {
            let thickness: f64 = ids.clone().map(|i| object.plan[i].height).sum();
            let surface = Surface { layers: count as u16, ..Surface::new(kind, thickness as f32) };
            areas.special.push((surface, common.clone()));
        } else {
            append(areas.of_mut(Void), &all.intersection(&grown));
        }
    }
    out
}
