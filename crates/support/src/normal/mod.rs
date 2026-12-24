//! Normal supports: overhangs projected straight down, onto the bed or the object.

mod base;
mod columns;
mod contacts;

use rslicer_geometry::{AreaOps, MultiPolygon, mm_to_units_f64};
use rslicer_print::{Job, ObjectContext, SliceError};

use crate::clearance::Clearance;
use crate::grid::Shape;
use crate::overhang::{self, Overhangs, Tip};
use crate::params::Params;
use crate::stack::{Slab, Stack};
use crate::{SupportInput, interface, raft};
use rslicer_config::enums::SupportStyle;

/// A slab that carries the object.
struct Contact {
    slab: Slab,
    /// What the area takes up further down.
    projection: MultiPolygon,
    overhangs: MultiPolygon,
}

/// Everything the stages have in common.
struct Normal<'a> {
    job: &'a Job,
    object: &'a ObjectContext,
    input: &'a SupportInput<'a>,
    params: &'a Params,
    shape: Shape,
    /// For support on the bed only: what the object covers below each layer.
    covered: Vec<MultiPolygon>,
}

/// Support for all overhangs, or only a raft if support is off.
// Orca: SupportMaterial.cpp::PrintObjectSupportMaterial::generate
pub fn generate(
    job: &Job,
    object: &ObjectContext,
    input: &SupportInput,
    params: &Params,
) -> Result<Stack, SliceError> {
    let support = &object.config.support;
    let enabled = support.enable_support || support.enforce_support_layers > 0;
    let covered = if enabled && support.support_on_build_plate_only { covered(input) } else { Vec::new() };
    let snug = params.style == SupportStyle::Snug;
    let shape = Shape::new(&object.config, snug, &params.base_flow);
    let normal = Normal { job, object, input, params, shape, covered };

    let overhangs = if enabled {
        overhang::detect(job, object, input, &normal.covered)?
    } else {
        vec![Overhangs { areas: input.island(0).clone(), ..Overhangs::default() }]
    };
    let mut contacts = normal.contacts(&overhangs)?;
    let tips: Vec<&[Tip]> = overhangs.iter().map(|o| o.tips.as_slice()).collect();
    let clearance = Clearance::new(object, input, &tips, params.gap_xy);
    if contacts.is_empty() {
        return Ok(Stack::default());
    }
    let (mut bottoms, columns) = normal.columns(&contacts)?;
    clearance.trim(&mut bottoms);
    job.check()?;

    let mut base = normal.plan_base(&mut contacts, &bottoms);
    let (mut tops, overhangs): (Vec<Slab>, Vec<MultiPolygon>) =
        contacts.into_iter().map(|c| (c.slab, c.overhangs)).unzip();
    clearance.trim(&mut tops);
    job.check()?;
    normal.fill_base(&mut base, &tops, &bottoms, &columns);
    drop(columns);
    clearance.trim(&mut base);
    job.check()?;
    contacts::cut_by_bottoms(&mut tops, &bottoms);

    let mut stack =
        Stack { top_contacts: tops, bottom_contacts: bottoms, overhangs, base, ..Stack::default() };
    interface::split(&mut stack, params);
    job.check()?;
    raft::add_raft(&mut stack, object, input, params);
    Ok(stack)
}

// Orca: SupportMaterial.cpp::PrintObjectSupportMaterial::buildplate_covered
fn covered(input: &SupportInput) -> Vec<MultiPolygon> {
    // Makes layers with slightly different outlines join.
    let margin = mm_to_units_f64(0.01);
    let mut covered = vec![MultiPolygon::new()];
    for (id, islands) in input.islands.iter().take(input.islands.len().saturating_sub(1)) {
        let below = &covered[id.index()];
        let same = id.below().is_some_and(|b| input.islands[b].areas() == islands.areas());
        covered.push(if same { below.clone() } else { below.union(&islands.areas().offset(margin)) });
    }
    covered
}
