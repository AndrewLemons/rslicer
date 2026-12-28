//! The walls of an object: loops along the outlines, thin lines, gap fill, and what they leave for infill.
//!
//! [`walls`] is the whole step. For each layer, regions whose walls are alike are merged, and each of their islands goes
//! through one of two generators: the classic one with loops at constant distances, or [`arachne`] with lines of varying
//! width. Both return walls in printing order, which are then made fuzzy, split where they hang over the layer below, turned
//! into the wanted direction and written as [`Toolpaths`].

pub mod arachne;
mod classic;
mod context;
mod counterbore;
mod extra;
mod fuzzy;
mod hazards;
mod layer;
mod one_wall;
mod order;
mod trace;
mod variable;

#[cfg(test)]
mod tests;

use std::sync::Arc;

use rslicer_config::Step;
use rslicer_print::{
    Hazards, IslandLayer, Job, Layered, ObjectContext, RegionAreas, SliceError, Toolpaths, WallAreas,
};

/// Makes the walls of all layers.
///
/// Walls are groups in [`Order::Fixed`](rslicer_print::Order), one per island, or two if outer and inner walls have
/// different filaments. Gap fill follows in groups of its own that may be printed in any order.
// Orca: PrintObject.cpp::PrintObject::make_perimeters
pub fn walls(
    job: &Job,
    object: &ObjectContext,
    islands: &Layered<IslandLayer>,
    outlines: &Layered<RegionAreas>,
    rotation: f64,
) -> Result<(Layered<Toolpaths>, Layered<WallAreas>, Layered<Hazards>), SliceError> {
    let repeats = Arc::default();
    let scratch = || arachne::Arachne::sharing(&repeats);
    let layers = job.par_layers_with(Step::Walls, object.plan.len(), scratch, |scratch, id| {
        layer::layer(scratch, object, id, islands, outlines, rotation)
    })?;
    let (toolpaths, areas): (Vec<_>, Vec<_>) = layers.into_vec().into_iter().unzip();
    let toolpaths = Layered::from(toolpaths);
    let hazards = hazards::hazards(job, object, islands, &toolpaths)?;
    Ok((toolpaths, Layered::from(areas), hazards))
}
