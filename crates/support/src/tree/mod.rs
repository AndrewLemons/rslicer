//! Slim, strong and hybrid trees: points that move down layer by layer, towards each other and away from the object.

mod areas;
mod avoidance;
mod drop;
mod node;
mod plan;
mod smooth;
mod tips;

use rslicer_config::enums::SupportStyle;
use rslicer_geometry::{AreaOps, MultiPolygon, mm_to_units_f64};
use rslicer_print::{Job, ObjectContext, SliceError};

use crate::overhang::{self, Overhangs};
use crate::params::Params;
use crate::stack::Stack;
use crate::{SupportInput, raft};
use node::Forest;
use plan::TreeLayer;

/// Limits for the radius of branches, in mm.
const MIN_RADIUS: f64 = 0.4;
const MAX_RADIUS: f64 = 10.0;
/// Details of the object smaller than this, in mm, do not matter for where branches go.
const RESOLUTION: f64 = 0.2;

/// Everything the stages have in common. Lengths are in mm.
struct Tree<'a> {
    job: &'a Job,
    object: &'a ObjectContext,
    input: &'a SupportInput<'a>,
    params: &'a Params,
    slim: bool,
    strong: bool,
    hybrid: bool,
    /// Radius of a branch below its tip.
    radius: f64,
    /// How much the radius grows per mm of height.
    growth: f64,
    /// Tangent of the steepest angle to the vertical that branches may have.
    lean: f64,
    /// Gap between support and the overhang above.
    gap: f64,
    on_bed_only: bool,
    /// Outlines of the object without small details.
    outlines: Vec<MultiPolygon>,
}

impl Tree<'_> {
    /// Radius of a branch this far below its overhang.
    // Orca: TreeSupport.cpp::TreeSupport::calc_branch_radius
    fn radius_at(&self, depth: f64) -> f64 {
        let radius =
            if depth > self.radius { self.radius + (depth - self.radius) * self.growth } else { depth };
        let radius = radius.clamp(MIN_RADIUS, MAX_RADIUS);
        // Interfaces need something to lie on.
        if self.object.config.support.support_interface_top_layers > 0 {
            radius.max(self.radius)
        } else {
            radius
        }
    }

    /// What the object covers on this layer or any below.
    fn below(&self) -> Vec<MultiPolygon> {
        let mut below: Vec<MultiPolygon> = Vec::with_capacity(self.outlines.len());
        for outline in &self.outlines {
            below.push(match below.last() {
                Some(lower) => lower.union(outline),
                None => outline.clone(),
            });
        }
        below
    }
}

// Orca: TreeSupport.cpp::TreeSupport::generate
pub fn generate(
    job: &Job,
    object: &ObjectContext,
    input: &SupportInput,
    params: &Params,
) -> Result<Stack, SliceError> {
    let support = &object.config.support;
    let overhangs = overhang::detect(job, object, input, &[])?;
    let resolution = mm_to_units_f64(RESOLUTION);
    let gap = support.support_top_z_distance;
    let tree = &Tree {
        job,
        object,
        input,
        params,
        slim: params.style == SupportStyle::TreeSlim,
        strong: params.style == SupportStyle::TreeStrong,
        hybrid: params.style == SupportStyle::TreeHybrid,
        radius: MIN_RADIUS.max(support.tree_support_branch_diameter / 2.0),
        growth: support.tree_support_branch_diameter_angle.to_radians().clamp(0.0, 1.57),
        lean: support.tree_support_branch_angle.to_radians().tan(),
        gap: if gap > 0.0 { gap.max(object.slicing.min_layer_height) } else { 0.0 },
        on_bed_only: support.support_on_build_plate_only,
        outlines: input.islands.iter().map(|(_, i)| i.areas().simplify(resolution)).collect(),
    };
    let below = if tree.hybrid { tree.below() } else { Vec::new() };
    let mut forest = Forest::default();
    let mut nodes = tree.tips(&overhangs, &below, &mut forest)?;
    drop(below);
    if nodes.iter().all(Vec::is_empty) && object.slicing.raft.is_none() {
        return Ok(Stack::default());
    }
    let shape = tips::Shape::of(&nodes, &forest);
    let layers: Vec<TreeLayer> = tree.plan(&mut nodes, &mut forest);
    tree.drop(&layers, &mut nodes, &mut forest)?;
    smooth::smooth(&nodes, &mut forest);
    let mut stack = tree.areas(&layers, &nodes, &forest, &overhangs, shape)?;
    raft::add_tree_raft(&mut stack, object, input, params);
    Ok(stack)
}

/// Tips by layer, for keeping narrow distances to them.
fn tips_of(overhangs: &[Overhangs]) -> Vec<&[overhang::Tip]> {
    overhangs.iter().map(|o| o.tips.as_slice()).collect()
}
