//! Support, rafts, brims and skirts.
//!
//! [`support`] is the Support step. All styles go through the same stages, and differ only in the third:
//!
//! 1. `overhang` finds what cannot hold itself: slopes, floating tips, cantilevers, enforced areas.
//! 2. `stack` plans layers, which need not have the heights of the object's layers.
//! 3. The style fills them with areas: `normal` projects overhangs straight down, `tree` moves points down that merge on
//!    the way, `organic` does the same with areas and draws smooth branches through them.
//! 4. `interface` turns the layers near the object into denser ones, `raft` widens the lowest and adds those below the
//!    object, and `toolpaths` fills all of them with lines.
//!
//! [`adhesion()`] is the SkirtBrim step.

mod adhesion;
mod bridges;
mod clearance;
mod grid;
mod input;
mod interface;
mod normal;
mod organic;
mod overhang;
mod params;
mod raft;
mod stack;
mod toolpaths;
mod tree;
mod util;

#[cfg(test)]
mod tests;

pub use adhesion::{Adhesion, Brim, Ear, PlacedObject, Plate, Skirt, adhesion, has_brim};
pub use input::SupportInput;
pub use stack::{Kind, Slab, Stack, StackLayer};

use params::Params;
use rslicer_config::Step;
use rslicer_config::enums::SupportStyle;
use rslicer_print::{Job, ObjectContext, SliceError, SupportLayer, Warning};

/// The Support step. Gives the layers of support and raft by height, or none if the object does without.
// Orca: PrintObject.cpp::PrintObject::_generate_support_material
pub fn support(
    job: &Job,
    object: &ObjectContext,
    input: &SupportInput,
) -> Result<Vec<SupportLayer>, SliceError> {
    let support = &object.config.support;
    if !support.enable_support
        && support.enforce_support_layers == 0
        && let Some(reason) = overhang::is_needed(job, object, input)?
    {
        job.warn(Warning::SupportRecommended { object: object.id, reason });
    }
    let params = Params::new(object)?;
    let stack = areas(job, object, input, &params)?;
    if stack.is_empty() || input.islands.is_empty() {
        return Ok(Vec::new());
    }
    toolpaths::toolpaths(job, object, &params, &stack, input.island(0))
}

/// The areas of all support, before they are filled with lines.
pub fn plan(job: &Job, object: &ObjectContext, input: &SupportInput) -> Result<Stack, SliceError> {
    areas(job, object, input, &Params::new(object)?)
}

fn areas(
    job: &Job,
    object: &ObjectContext,
    input: &SupportInput,
    params: &Params,
) -> Result<Stack, SliceError> {
    if object.print.belt.belt_printer {
        let reason = "support for belt printers is not implemented yet".into();
        return Err(SliceError::Step { step: Step::Support, layer: None, reason });
    }
    let support = &object.config.support;
    if support.enable_support && params::is_tree(support.support_type) {
        if params.style == SupportStyle::Organic {
            return organic::generate(job, object, input, params);
        }
        return tree::generate(job, object, input, params);
    }
    normal::generate(job, object, input, params)
}
