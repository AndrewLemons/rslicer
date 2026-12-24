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
mod tree;
mod util;

#[cfg(test)]
mod tests;

pub use adhesion::{Adhesion, Brim, Ear, PlacedObject, Plate, Skirt, adhesion, has_brim};
pub use input::SupportInput;
pub use stack::{Kind, Slab, Stack, StackLayer};

use rslicer_config::enums::SupportStyle;
use rslicer_print::{Job, ObjectContext, SliceError};

/// The areas of all support, before they are filled with lines.
pub fn plan(job: &Job, object: &ObjectContext, input: &SupportInput) -> Result<Stack, SliceError> {
    let params = params::Params::new(object)?;
    let support = &object.config.support;
    if support.enable_support && params::is_tree(support.support_type) {
        if params.style == SupportStyle::Organic {
            return organic::generate(job, object, input, &params);
        }
        return tree::generate(job, object, input, &params);
    }
    normal::generate(job, object, input, &params)
}
