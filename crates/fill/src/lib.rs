//! Decides what the areas within the walls become, and fills them with lines.
//!
//! [`shells`] tells tops, bottoms and bridges from sparse infill. [`infill`] fills each kind with its pattern. What
//! both need to know about the object as a whole, like the cubes of adaptive infill, is in [`Guides`]. [`contour`] moves
//! finished lines to the height of the model.

use std::sync::Arc;

use rslicer_config::Step;
use rslicer_geometry::Mesh;
use rslicer_print::{
    IslandLayer, Job, LayerId, Layered, ObjectContext, RegionAreas, SliceError, Surfaces, Toolpaths,
    WallAreas,
};

pub use contour::contour;
pub use guides::Guides;
use infill::Filler;
use patterns::Scratch;
pub use plain::{Branches, Hatcher, Hatching};

mod angles;
mod bodies;
mod connect;
mod contour;
mod depth;
mod gaps;
mod groups;
mod guides;
mod hatch;
mod hooks;
mod infill;
mod ironing;
mod join;
mod lightning;
mod lines;
mod narrow;
mod octree;
mod patterns;
mod plain;
mod random;
mod scan;
mod shells;
mod smooth;
mod trace;

/// What infill takes from the model itself.
#[derive(Clone, Copy, Debug, Default)]
pub struct Model<'a> {
    /// How far the model is turned around the z axis, in radians. Infill can be set to turn along.
    pub rotation: f64,
    /// The solid parts of the model, as they stand on the bed, with the origin of the layers.
    pub mesh: Option<Mesh<'a>>,
}

/// What [`shells`] returns.
#[derive(Clone, Debug)]
pub struct Shells {
    pub exposed: Layered<Surfaces>,
    pub fill: Layered<Surfaces>,
    /// What [`infill`] has to follow.
    pub guides: Guides,
}

/// Decides what each area within the walls becomes.
pub fn shells(
    job: &Job,
    object: &ObjectContext,
    islands: &Layered<IslandLayer>,
    outlines: &Layered<RegionAreas>,
    areas: &Layered<WallAreas>,
    model: &Model<'_>,
) -> Result<Shells, SliceError> {
    let draft = shells::Draft::new(job, object, islands, outlines, areas, model.rotation)?;
    let guides = Guides::new(job, object, islands, &draft, model.mesh)?;
    let filler = Filler::new(object, islands, &guides, model.rotation)?;
    let direction = |region, layer| filler.sparse_direction(region, layer);
    let sparse_lines = |layer: LayerId, surfaces: &Surfaces| {
        filler.sparse_lines(layer, surfaces, &areas[layer], &mut Scratch::default())
    };
    let (exposed, fill) = draft.finish(job, object, areas, model.rotation, &direction, &sparse_lines)?;
    Ok(Shells { exposed, fill, guides })
}

/// Fills the areas of all layers, and irons what is exposed.
pub fn infill(
    job: &Job,
    object: &ObjectContext,
    islands: &Layered<IslandLayer>,
    exposed: &Layered<Surfaces>,
    fill: &Layered<Surfaces>,
    areas: &Layered<WallAreas>,
    guides: &Guides,
    model: &Model<'_>,
) -> Result<Layered<Toolpaths>, SliceError> {
    let filler = Filler::new(object, islands, guides, model.rotation)?;
    let repeats = Arc::default();
    let scratch = || Scratch::sharing(&repeats);
    job.par_layers_with(Step::Infill, object.plan.len(), scratch, |scratch, layer| {
        let mut out = Toolpaths::new();
        filler.layer(layer, &fill[layer], &areas[layer], scratch, &mut out)?;
        filler.iron(layer, &exposed[layer], &fill[layer], scratch, &mut out);
        out.shrink_to_fit();
        Ok(out)
    })
}
