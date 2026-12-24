//! Slim, strong and hybrid trees, whose layers have one height each and are cut into areas that do not overlap.

use rslicer_fill::Branches;
use rslicer_geometry::{AreaOps, EPSILON_MM, MultiPolygon, Path, mm_to_units_f64};
use rslicer_print::{Job, LayerId, ObjectContext, Role, SliceError};

use super::pen::{Look, Pen, Walls};
use super::{Hatch, Plan};
use crate::params::Params;
use crate::stack::{Kind, StackLayer};
use crate::util::SQUARE;
use std::f64::consts::FRAC_PI_2;

/// For each layer, how many layers with interface at the top are below it.
// Orca: TreeSupport.cpp::TreeSupport::draw_circles
pub fn interface_turns(layers: &[StackLayer<'_>]) -> Vec<usize> {
    let is_top = |k: Kind| {
        matches!(k, Kind::TopInterface | Kind::InterfaceDeck | Kind::BaseInterface | Kind::BaseInterfaceDeck)
    };
    let mut next = 0;
    let turn = |layer: &StackLayer<'_>| {
        let turn = next;
        next += usize::from(layer.slabs.iter().any(|s| is_top(s.kind)));
        turn
    };
    layers.iter().map(turn).collect()
}

/// Grows branches in all layers of trees.
// Orca: TreeSupport.cpp::TreeSupport::draw_circles
pub fn branches(
    job: &Job,
    object: &ObjectContext,
    params: &Params,
    layers: &[StackLayer<'_>],
) -> Result<Branches, SliceError> {
    /// How much denser tips are than lines, as they thin out further down.
    const SPREAD: f64 = 2.0;
    const LEAST_DENSITY: f64 = 0.15;
    let areas = |layer: &StackLayer<'_>| -> MultiPolygon {
        layer.slabs.iter().filter(|s| s.kind == Kind::Base).flat_map(|s| s.area.iter()).collect()
    };
    let areas: Vec<MultiPolygon> = layers.iter().map(areas).collect();
    let density = (params.base_density * SPREAD).clamp(LEAST_DENSITY, 1.0);
    let gap = mm_to_units_f64(params.base_flow.width() / density);
    Branches::new(job, &areas.into(), gap, mm_to_units_f64(object.slicing.layer_height))
}

impl Plan<'_> {
    pub(super) fn tree_raft(&self, index: usize, pen: &mut Pen<'_>) -> Result<(), SliceError> {
        let params = self.params;
        let support = &self.object.config.support;
        let layer = &self.layers[index];
        let on_bed = index == 0;
        let first_density = support.raft_first_layer_density.fraction();
        let has_interface = |i: usize| {
            self.layers.get(i).is_some_and(|l| l.slabs.iter().any(|s| s.kind == Kind::RaftInterface))
        };
        let is_top = has_interface(index) && !has_interface(index + 1);
        let loose = {
            let spacing = params.interface_flow.spacing();
            (spacing / (spacing + support.support_interface_spacing)).min(1.0)
        };
        for slab in &layer.slabs {
            let flow = params.base_flow.with_height(slab.height)?;
            let look = |density: f64, angle: f64, role: Role, walls: Walls| {
                self.look(index, Hatch::lines(density, &flow, angle), role, &flow, walls)
            };
            match slab.kind {
                Kind::RaftBase if on_bed => {
                    let look = look(first_density, FRAC_PI_2, Role::Support, Walls::None);
                    let half = 0.5 * look.spacing;
                    pen.loops(&slab.area.offset(half), &look, 1);
                    pen.draw(&slab.area.offset(-half), &look);
                }
                // Below branches the interface is as dense as the bed layer.
                Kind::RaftBase if has_interface(index) => {
                    pen.draw(&slab.area, &look(first_density, FRAC_PI_2, Role::Support, Walls::None));
                }
                Kind::RaftBase => {
                    pen.draw(&slab.area, &look(params.base_density, 0.0, Role::Support, Walls::None))
                }
                Kind::RaftInterface => {
                    let density = if is_top { params.raft_density } else { loose };
                    pen.draw(&slab.area, &look(density, FRAC_PI_2, Role::SupportInterface, Walls::None));
                }
                _ => {
                    let count = usize::from(support.tree_support_wall_count > 0);
                    pen.draw(&slab.area, &look(loose, FRAC_PI_2, Role::Support, Walls::Loops(count)));
                }
            }
            if is_top && slab.kind == Kind::RaftInterface && params.ironing.is_some() {
                // What the object stands on.
                let expansion = mm_to_units_f64(support.raft_first_layer_expansion);
                let foot = slab.area.intersection(&self.first_layer.offset(expansion));
                self.iron(index, &foot.offset_with(-0.5 * mm_to_units_f64(flow.spacing()), SQUARE), pen);
            }
        }
        Ok(())
    }

    pub(super) fn tree(&self, index: usize, pen: &mut Pen<'_>) -> Result<(), SliceError> {
        let params = self.params;
        let support = &self.object.config.support;
        let layer = &self.layers[index];
        let on_bed = layer.print_z - layer.height < EPSILON_MM;
        let wall_count = support.tree_support_wall_count.max(0) as usize;
        let angle = params.interface_angle_at(self.turns[index]);
        for slab in &layer.slabs {
            let base_flow = params.base_flow.with_height(slab.height)?;
            let interface_flow = params.interface_flow.with_height(slab.height)?;
            match slab.kind {
                Kind::Base | Kind::Branch | Kind::LeaningBranch if on_bed => {
                    let flow = &params.first_flow;
                    let density = support.raft_first_layer_density.fraction();
                    let hatch = Hatch::lines(density, flow, params.base_angle);
                    pen.draw(&slab.area, &self.look(index, hatch, Role::Support, flow, Walls::SheathFirst));
                }
                Kind::Base if let Some(branches) = &self.branches => {
                    let hatch = Hatch::lines(params.base_density, &base_flow, params.base_angle);
                    let walls = Walls::Hollow { double_above: params.double_wall_area };
                    let look = self.look(index, hatch, Role::Support, &base_flow, walls);
                    let lines: Vec<&Path> = branches.lines(LayerId::from_index(index)).collect();
                    for island in slab.area.iter() {
                        pen.branched(&[island].into_iter().collect(), &look, &lines);
                    }
                }
                Kind::Base => {
                    // The gap between lines is the same at all heights.
                    let distance = support.support_base_pattern_spacing + base_flow.spacing();
                    let density = (base_flow.spacing() / distance).min(1.0);
                    let hatch = Hatch { density, ..Hatch::base(params, &base_flow, params.base_angle) };
                    let look = self.look(index, hatch, Role::Support, &base_flow, Walls::None);
                    let gap = mm_to_units_f64(distance);
                    for island in slab.area.iter() {
                        // Lines alone only hold where there are a few.
                        let area: MultiPolygon = [island].into_iter().collect();
                        // Moving so many short edges so far would be slow.
                        let is_thin = area.simplify(mm_to_units_f64(0.02)).offset(-1.5 * gap).is_empty();
                        let walls = Walls::Loops(wall_count.max(usize::from(is_thin)));
                        pen.draw(&area, &Look { walls, ..look });
                    }
                }
                Kind::Branch | Kind::LeaningBranch => {
                    let is_leaning = slab.kind == Kind::LeaningBranch && wall_count == 0;
                    let double_above = if is_leaning { 0.1 } else { params.double_wall_area };
                    let hatch = Hatch::lines(params.base_density, &base_flow, params.base_angle);
                    let walls = Walls::Hollow { double_above };
                    pen.draw(&slab.area, &self.look(index, hatch, Role::Support, &base_flow, walls));
                }
                kind => {
                    let is_deck = matches!(kind, Kind::InterfaceDeck | Kind::BaseInterfaceDeck);
                    let as_base = matches!(kind, Kind::BaseInterface | Kind::BaseInterfaceDeck);
                    let (flow, role) = match as_base {
                        true => (base_flow, Role::Support),
                        false => (interface_flow, Role::SupportInterface),
                    };
                    let density =
                        if kind == Kind::BottomInterface { params.bottom } else { params.top }.density;
                    let hatch = if is_deck {
                        Hatch::lines(density, &interface_flow, angle)
                    } else {
                        Hatch::contact(params, density, &interface_flow, angle)
                    };
                    let look = self.look(index, hatch, role, &flow, Walls::None);
                    if on_bed && !is_deck {
                        let has_raft = self.object.slicing.raft.is_some();
                        let edge = if has_raft { &base_flow } else { &params.first_flow };
                        let edge = self.look(index, hatch, role, edge, Walls::None);
                        for island in slab.area.iter() {
                            pen.loops(&[island].into_iter().collect(), &edge, wall_count);
                        }
                        pen.draw(&slab.area.offset(-edge.spacing), &look);
                    } else {
                        let walls = if is_deck { Walls::Loops(1) } else { Walls::None };
                        pen.draw(&slab.area, &Look { walls, ..look });
                    }
                    if !as_base && kind != Kind::BottomInterface && params.ironing.is_some() {
                        let inset = -0.5 * mm_to_units_f64(interface_flow.spacing());
                        self.iron(index, &slab.area.offset_with(inset, SQUARE), pen);
                    }
                }
            }
        }
        Ok(())
    }
}
