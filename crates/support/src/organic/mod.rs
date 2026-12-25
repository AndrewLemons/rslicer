//! Organic trees: areas that branches can go through are moved down and merged, then smooth branches are drawn in them.
//!
//! 1. `tips` places dense layers and the ends of branches under overhangs.
//! 2. `reach` goes down. For every branch it keeps the whole area where its center could be. Two branches whose areas
//!    meet become one.
//! 3. `place` goes back up and picks a point in every area, then smooths the branches.
//! 4. `draw` cuts the branches into layers.
//!
//! `obstacles` tells where branches cannot go. It is by far the largest part of the data, so only what is needed for a few
//! layers at a time is kept.
// Orca: TreeSupport3D.cpp, after the tree support of Cura by Thomas Rahm

mod draw;
mod obstacles;
mod place;
mod reach;
mod tips;

use std::borrow::Cow;
use std::sync::OnceLock;

use rslicer_geometry::{AreaIndex, AreaOps, EPSILON_MM, MultiPolygon, Rect, mm_to_units_f64};
use rslicer_print::{Job, ObjectContext, SliceError};

use crate::params::Params;
use crate::stack::Stack;
use crate::{SupportInput, interface, overhang, raft};
use obstacles::Obstacles;
use reach::Element;

/// Details smaller than this, in mm, do not matter for where branches go.
const RESOLUTION: f64 = 0.05;
/// Nor do those smaller than this, in mm, for where they are cut.
const FINE: f64 = 0.0125;
/// Branches on the bed get at least this radius, in mm, if there is room.
const FOOT_RADIUS: f64 = 3.75;
/// Steepest slope of a foot, in radians to the vertical.
const FOOT_ANGLE: f64 = 0.7;
/// The least gap in mm between branches and the object if supports touch it. Branches could lag through walls otherwise.
const LEAST_GAP: f64 = 0.1;
/// Areas smaller than this, in square units, are left over from rounding.
const TINY: f64 = 1e4;

/// A layer of support. They are those of the object, and the ones of the raft below.
#[derive(Clone, Copy, Debug)]
struct Level {
    bottom_z: f64,
    print_z: f64,
}

impl Level {
    fn height(self) -> f64 {
        self.print_z - self.bottom_z
    }
}

/// Everything the stages have in common. Lengths are in mm.
struct Organic<'a> {
    job: &'a Job,
    object: &'a ObjectContext,
    input: &'a SupportInput<'a>,
    params: &'a Params,
    levels: Vec<Level>,
    /// How many levels are below the object.
    raft: usize,
    /// Outlines of the object, and what they are without small details.
    exact: Vec<Outline<'a>>,
    simple: Vec<Outline<'a>>,
    /// Radius of a tip and of the branch below it.
    tip_radius: f64,
    branch_radius: f64,
    /// Over how many levels a tip widens.
    tip_levels: usize,
    /// How much the radius grows with every level below the tip, and in a foot.
    growth: f64,
    foot_growth: f64,
    /// Tangents of the steepest and the preferred angle to the vertical.
    lean: f64,
    slow_lean: f64,
    /// Gap to the object, and the narrower one next to overhangs.
    gap: f64,
    narrow_gap: f64,
    /// Levels to keep free below and above the object.
    levels_above: usize,
    levels_below: usize,
    on_bed_only: bool,
}

struct Outline<'a> {
    area: &'a MultiPolygon,
    /// Made when someone asks for a place in it.
    index: OnceLock<AreaIndex<&'a MultiPolygon>>,
}

impl<'a> Outline<'a> {
    fn new(area: &'a MultiPolygon) -> Self {
        Self { area, index: OnceLock::new() }
    }

    fn near(&self, place: Rect, margin: f64) -> MultiPolygon {
        self.index.get_or_init(|| AreaIndex::new(self.area)).near(place, margin)
    }
}

impl<'a> Organic<'a> {
    // Orca: TreeSupportCommon.hpp::TreeSupportSettings
    fn new(
        job: &'a Job,
        object: &'a ObjectContext,
        input: &'a SupportInput<'a>,
        params: &'a Params,
        simple: &'a [MultiPolygon],
    ) -> Result<Self, SliceError> {
        let support = &object.config.support;
        let slicing = &object.slicing;
        let height = slicing.layer_height;
        let branch_radius = support.tree_support_branch_diameter_organic / 2.0;
        let tip_radius = (support.tree_support_tip_diameter / 2.0).min(branch_radius);
        let line = params.line_width;
        let lean = support.tree_support_branch_angle_organic.clamp(0.0, 85.0).to_radians();
        let slow = support.tree_support_angle_slow.to_radians().min(lean);
        let mut gap = params.gap_xy;
        let outer_wall = object
            .region_ids()
            .map(|r| {
                let layer = rslicer_print::LayerId::from_index(object.plan.len().saturating_sub(1).min(1));
                Ok(object.flow(r, rslicer_print::FlowRole::OuterWall, layer)?.width())
            })
            .collect::<Result<Vec<f64>, SliceError>>()?;
        let mut narrow_gap = gap.min(0.5 * outer_wall.into_iter().fold(f64::INFINITY, f64::min));
        if slicing.support_top.gap < EPSILON_MM {
            narrow_gap = narrow_gap.max(LEAST_GAP);
            gap = gap.max(narrow_gap);
        }
        let levels = levels(object);
        let count = |gap: f64| (gap / height).round() as usize;
        Ok(Self {
            raft: levels.len() - object.plan.len(),
            levels,
            exact: input.islands.iter().map(|(_, i)| Outline::new(i.areas())).collect(),
            simple: simple.iter().map(Outline::new).collect(),
            tip_radius,
            branch_radius,
            // Lines on each other should overlap even if layers are high.
            tip_levels: (((branch_radius - tip_radius) / (line / 3.0)).max(branch_radius / height) as usize)
                .max(1),
            growth: support.tree_support_branch_diameter_angle.to_radians().tan() * height,
            foot_growth: (FOOT_ANGLE.tan() * height).min(0.5 * line),
            lean: lean.tan(),
            slow_lean: slow.tan(),
            gap,
            narrow_gap,
            levels_above: count(slicing.support_top.gap),
            levels_below: count(slicing.support_bottom.gap),
            on_bed_only: support.support_on_build_plate_only,
            job,
            object,
            input,
            params,
        })
    }

    /// The object at a level, without small details unless they are asked for. If only a place matters, with a margin
    /// around it, not much more than that is there.
    fn outline(
        &self,
        level: usize,
        exact: bool,
        place: Option<(Rect, f64)>,
    ) -> Option<Cow<'_, MultiPolygon>> {
        let outlines = if exact { &self.exact } else { &self.simple };
        let outline = outlines.get(level.checked_sub(self.raft)?)?;
        Some(match place {
            Some((place, margin)) => Cow::Owned(outline.near(place, margin)),
            None => Cow::Borrowed(outline.area),
        })
    }

    /// Radius of a branch that has widened over this many levels, and `foot` more at the faster rate of a foot.
    fn radius(&self, widened: usize, foot: f64) -> f64 {
        let radius = match widened.checked_sub(self.tip_levels) {
            Some(below) => self.branch_radius + below as f64 * self.growth,
            None => {
                let share = widened as f64 / self.tip_levels as f64;
                self.tip_radius + (self.branch_radius - self.tip_radius) * share
            }
        };
        radius + foot * (self.foot_growth - self.growth).max(0.0)
    }

    /// The radius a branch to the bed should have at least at this level.
    fn foot_radius(&self, level: usize) -> f64 {
        let widened = ((FOOT_RADIUS - self.branch_radius) / self.foot_growth).floor() - level as f64;
        if widened > 0.0 { self.branch_radius + widened * self.foot_growth } else { 0.0 }
    }

    /// Whether tips become part of the interface: they do if they are as wide as one, or touch the object.
    fn widens_tips(&self) -> bool {
        let wide = std::f64::consts::PI * self.tip_radius * self.tip_radius > 1.0;
        self.params.top.layers > 0 && (wide || self.params.top.touching)
    }

    fn on_bed(&self, area: MultiPolygon) -> MultiPolygon {
        match self.input.bed {
            Some(bed) if !area.is_empty() => area.intersection(bed),
            _ => area,
        }
    }
}

/// The levels up to the top of the object.
fn levels(object: &ObjectContext) -> Vec<Level> {
    let slicing = &object.slicing;
    let mut tops = Vec::new();
    if let Some(raft) = slicing.raft {
        let mut z = slicing.first_layer_height;
        tops.push(z);
        for _ in 1..raft.base_layers {
            z += raft.base_height;
            tops.push(z);
        }
        for _ in 1..raft.interface_layers {
            z += raft.interface_height;
            tops.push(z);
        }
        if raft.layers() > 1 {
            z = raft.contact_top;
            tops.push(z);
        }
        let gap = slicing.object_bottom() - z;
        if gap > EPSILON_MM {
            let highest = slicing.max_support_layer_height.unwrap_or(slicing.layer_height);
            let count = ((gap - EPSILON_MM) / highest).ceil().max(1.0);
            tops.extend((1..=count as usize).map(|i| z + gap / count * i as f64));
        }
    }
    let mut bottom_z = 0.0;
    let raft = tops
        .into_iter()
        .map(|print_z| Level { bottom_z: std::mem::replace(&mut bottom_z, print_z), print_z });
    let mut levels: Vec<Level> = raft.collect();
    levels.extend(object.plan.layers().iter().map(|l| Level { bottom_z: l.bottom_z(), print_z: l.print_z }));
    levels
}

// Orca: TreeSupport3D.cpp::generate_support_areas
pub fn generate(
    job: &Job,
    object: &ObjectContext,
    input: &SupportInput,
    params: &Params,
) -> Result<Stack, SliceError> {
    let resolution = mm_to_units_f64(RESOLUTION);
    let simple: Vec<MultiPolygon> =
        input.islands.iter().map(|(_, i)| i.areas().simplify(resolution)).collect();
    let organic = Organic::new(job, object, input, params, &simple)?;
    let overhangs = organic.overhangs(overhang::detect(job, object, input, &[])?);
    let mut roofs = tips::Roofs::new(organic.levels.len());
    organic.add_raft_contact(&mut roofs);
    let mut branches: Vec<Vec<Element>> = Vec::new();
    if let Some(highest) = overhangs.iter().rposition(|o| !o.is_empty()) {
        let highest = highest.saturating_sub(organic.levels_above + 1).max(1);
        let mut obstacles = Obstacles::new(&organic, highest)?;
        branches = organic.reach(&mut obstacles, &overhangs, &mut roofs)?;
        drop(obstacles);
        organic.place(&mut branches);
        organic.smooth(&mut branches)?;
    }
    let mut stack = organic.draw(&branches, roofs)?;
    if stack.is_empty() {
        return Ok(stack);
    }
    drop(branches);
    job.check()?;
    interface::split(&mut stack, params);
    raft::add_raft(&mut stack, object, input, params);
    if input.bed.is_some() {
        let lists = [
            &mut stack.raft,
            &mut stack.bottom_contacts,
            &mut stack.top_contacts,
            &mut stack.base,
            &mut stack.interfaces,
            &mut stack.base_interfaces,
        ];
        for slab in lists.into_iter().flatten() {
            slab.area = organic.on_bed(std::mem::take(&mut slab.area));
        }
    }
    Ok(stack)
}
