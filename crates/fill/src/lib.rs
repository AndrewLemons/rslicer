//! Infill pattern generators

use rslicer_config::Step;
use rslicer_geometry::Mesh;
use rslicer_print::{
    IslandLayer, Job, LayerId, Layered, ObjectContext, RegionAreas, SliceError, Surfaces, Toolpaths,
    WallAreas,
};

use infill::Filler;
use patterns::Scratch;

mod angles;
mod connect;
mod gaps;
mod groups;
mod hatch;
mod infill;
mod join;
mod lines;
mod narrow;
mod patterns;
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
}

pub fn shells(
    job: &Job,
    object: &ObjectContext,
    islands: &Layered<IslandLayer>,
    outlines: &Layered<RegionAreas>,
    areas: &Layered<WallAreas>,
    model: &Model<'_>,
) -> Result<Shells, SliceError> {
    let filler = Filler::new(object, model.rotation)?;
    let draft = shells::Draft::new(job, object, islands, outlines, areas, model.rotation)?;
    let direction = |region, layer| filler.sparse_direction(region, layer);
    let sparse_lines = |layer: LayerId, surfaces: &Surfaces| {
        filler.sparse_lines(layer, surfaces, &areas[layer], &mut Scratch::default())
    };
    let (exposed, fill) = draft.finish(job, object, areas, model.rotation, &direction, &sparse_lines)?;
    Ok(Shells { exposed, fill })
}

/// Fills the areas of all layers.
pub fn infill(
    job: &Job,
    object: &ObjectContext,
    islands: &Layered<IslandLayer>,
    fill: &Layered<Surfaces>,
    areas: &Layered<WallAreas>,
    model: &Model<'_>,
) -> Result<Layered<Toolpaths>, SliceError> {
    let filler = Filler::new(object, model.rotation)?;
    job.par_layers_with(Step::Infill, object.plan.len(), Scratch::default, |scratch, layer| {
        let mut out = Toolpaths::new();
        filler.layer(layer, &islands[layer], &fill[layer], &areas[layer], scratch, &mut out)?;
        out.shrink_to_fit();
        Ok(out)
    })
}
