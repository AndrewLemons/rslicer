//! Fills the areas of support with lines.

mod loops;
mod pen;
mod tree;

use rslicer_config::Step;
use rslicer_config::enums::{InfillPattern, SupportInterfacePattern, SupportPattern, SupportStyle};
use rslicer_fill::{Branches, Hatcher, Hatching};
use rslicer_geometry::{AreaOps, EPSILON_MM, MultiPolygon, mm_to_units_f64};
use rslicer_print::{
    Flow, FlowError, Job, ObjectContext, Order, PathStyle, Role, SliceError, SupportLayer, Toolpaths,
};

use crate::params::{Params, is_tree};
use crate::stack::{Kind, Slab, Stack, StackLayer, at};
use loops::contact_loops;
use pen::{Covers, Look, Pen, Walls, group};

/// Turns areas into lines, one layer of the result for each height.
///
/// `first_layer` is that of the object.
// Orca: SupportCommon.cpp::generate_support_toolpaths, TreeSupport.cpp::TreeSupport::generate_toolpaths
pub fn toolpaths(
    job: &Job,
    object: &ObjectContext,
    params: &Params,
    stack: &Stack,
    first_layer: &MultiPolygon,
) -> Result<Vec<SupportLayer>, SliceError> {
    let layers = stack.layers();
    let support = &object.config.support;
    let is_tree =
        support.enable_support && is_tree(support.support_type) && params.style != SupportStyle::Organic;
    let turns = if is_tree { tree::interface_turns(&layers) } else { interface_turns(&layers) };
    let branches = if is_tree && support.support_base_pattern == SupportPattern::Lightning {
        Some(tree::branches(job, object, params, &layers)?)
    } else {
        None
    };
    let plan = Plan { object, params, stack, layers: &layers, turns: &turns, first_layer, branches };
    let layers = job.par_layers_with(Step::Support, layers.len(), Hatcher::default, |hatcher, id| {
        plan.layer(id.index(), hatcher, is_tree)
    })?;
    Ok(layers.into_vec())
}

/// For each layer, how many layers of interface are below it, so that lines can cross those they lie on.
// Orca: SupportCommon.cpp::generate_support_layers
fn interface_turns(layers: &[StackLayer<'_>]) -> Vec<usize> {
    let mut next = 0;
    let mut turns: Vec<usize> = Vec::with_capacity(layers.len());
    for (i, layer) in layers.iter().enumerate() {
        let interfaces = layer
            .slabs
            .iter()
            .filter(|s| !matches!(s.kind, Kind::Base | Kind::Branch | Kind::RaftBase))
            .count();
        let contact = layer.slabs.iter().find(|s| s.kind == Kind::TopContact);
        // Contacts can end between two other layers. Then what counts is the layer they lie on.
        let alone = contact.filter(|_| interfaces == 1);
        let under = alone.and_then(|c| {
            (0..i).rev().find(|&j| (layers[j].print_z - c.bottom_z).abs() < EPSILON_MM).map(|j| turns[j] + 1)
        });
        turns.push(under.unwrap_or(next));
        next += usize::from(interfaces > 0 && alone.is_none());
    }
    turns
}

struct Plan<'a> {
    object: &'a ObjectContext,
    params: &'a Params,
    stack: &'a Stack,
    layers: &'a [StackLayer<'a>],
    turns: &'a [usize],
    first_layer: &'a MultiPolygon,
    /// What fills trees with the lightning pattern.
    branches: Option<Branches>,
}

/// What is printed in one go on a layer.
struct Sheet {
    kind: Kind,
    print_z: f64,
    height: f64,
    bridging: bool,
    area: MultiPolygon,
}

impl Sheet {
    fn new(slab: &Slab) -> Self {
        let Slab { kind, print_z, height, bridging, .. } = *slab;
        Self { kind, print_z, height, bridging, area: slab.area.clone() }
    }

    fn matches(&self, other: &Self) -> bool {
        (self.height - other.height).abs() < EPSILON_MM && self.bridging == other.bridging
    }
}

/// Whether both exist and can be printed as one.
fn alike(a: &Option<Sheet>, b: &Option<Sheet>) -> bool {
    matches!((a, b), (Some(a), Some(b)) if a.matches(b))
}

/// Moves `from` into `into`.
fn merge(into: &mut Option<Sheet>, from: &mut Option<Sheet>) {
    if let (Some(into), Some(from)) = (into, from.take()) {
        into.area = into.area.union(&from.area);
    }
}

fn cut(from: &mut Option<Sheet>, by: &Option<Sheet>) {
    if let (Some(from), Some(by)) = (from, by) {
        from.area = from.area.difference(&by.area);
    }
}

impl Plan<'_> {
    fn layer(&self, index: usize, hatcher: &mut Hatcher, is_tree: bool) -> Result<SupportLayer, SliceError> {
        let layer = &self.layers[index];
        let raft_top = self.object.slicing.object_bottom() + EPSILON_MM;
        let is_raft = self.object.slicing.raft.is_some() && layer.print_z < raft_top;
        let has_raft = layer.slabs.iter().any(|s| matches!(s.kind, Kind::RaftBase | Kind::RaftInterface));
        let mut toolpaths = Toolpaths::default();
        let mut pen = Pen { hatcher, out: &mut toolpaths, covers: Covers::default() };
        match (is_tree, has_raft) {
            (true, _) if is_raft => self.tree_raft(index, &mut pen)?,
            (true, _) => self.tree(index, &mut pen)?,
            (false, true) => self.raft(index, &mut pen)?,
            (false, false) => self.stacked(index, &mut pen)?,
        }
        toolpaths.shrink_to_fit();
        let mut areas: Vec<&MultiPolygon> = layer.slabs.iter().map(|s| &s.area).collect();
        if has_raft && layer.slabs.iter().any(|s| s.kind == Kind::RaftInterface) {
            areas.push(&self.stack.raft_columns);
        }
        let mut islands = match areas[..] {
            [one] => one.clone(),
            _ => areas.merged(),
        };
        islands.shrink_to_fit();
        Ok(SupportLayer { print_z: layer.print_z, height: layer.height, raft: is_raft, toolpaths, islands })
    }

    fn look(&self, index: usize, hatch: Hatch, role: Role, flow: &Flow, walls: Walls) -> Look {
        Look {
            hatching: Hatching {
                pattern: hatch.pattern,
                density: hatch.density,
                spacing: mm_to_units_f64(hatch.spacing),
                angle: hatch.angle,
                layer: index as u32,
                print_z: self.layers[index].print_z,
            },
            style: PathStyle::new(role, flow),
            spacing: mm_to_units_f64(flow.spacing()),
            walls,
            edges: hatch.edges,
        }
    }

    /// Layers below the one that carries the object.
    fn raft(&self, index: usize, pen: &mut Pen<'_>) -> Result<(), SliceError> {
        let params = self.params;
        let layer = &self.layers[index];
        let of = |kinds: &[Kind]| layer.slabs.iter().find(|s| kinds.contains(&s.kind)).copied();
        let Some(slab) = of(&[Kind::RaftBase, Kind::RaftInterface]) else { return Ok(()) };
        let role = if slab.kind == Kind::RaftBase { Role::Support } else { Role::SupportInterface };
        if index == 0 {
            let density = self.object.config.support.raft_first_layer_density.fraction();
            let flow = &params.first_flow;
            let hatch = Hatch::lines(density, flow, params.raft_first_angle);
            pen.draw(&slab.area, &self.look(index, hatch, role, flow, Walls::SheathFirst));
            return Ok(());
        }
        let base_flow = params.base_flow.with_height(slab.height)?;
        // Trees go through the raft down to the bed.
        let trunks = of(&[Kind::Base, Kind::Branch]);
        let around = |area: &MultiPolygon| match trunks {
            Some(trunks) => area.difference(&trunks.area),
            None => area.clone(),
        };
        let is_base = slab.kind == Kind::RaftBase;
        let columns = if is_base { &slab.area } else { &self.stack.raft_columns };
        let hatch = Hatch::base(params, &params.base_flow, params.raft_base_angle);
        let walls = if params.walled { Walls::Sheath } else { Walls::None };
        let base = self.look(index, hatch, Role::Support, &base_flow, walls);
        pen.draw(&around(columns), &base);
        if let Some(trunks) = trunks {
            let walls = Walls::Hollow { double_above: params.double_wall_area };
            pen.draw(&trunks.area, &Look { walls, ..base });
        }
        if !is_base {
            let flow = params.raft_flow.with_height(slab.height)?;
            let angle = params.raft_interface_angle_at(self.turns[index]);
            let hatch = Hatch::lines(params.raft_density, &params.base_flow, angle).free();
            pen.draw(&around(&slab.area), &self.look(index, hatch, role, &flow, Walls::None));
        }
        Ok(())
    }

    /// Layers of support that need not have the same height, and so can overlap others.
    fn stacked(&self, index: usize, pen: &mut Pen<'_>) -> Result<(), SliceError> {
        let params = self.params;
        let support = &self.object.config.support;
        let layer = &self.layers[index];
        let is_organic = support.enable_support && params.style == SupportStyle::Organic;
        let find =
            |kinds: &[Kind]| layer.slabs.iter().find(|s| kinds.contains(&s.kind)).map(|s| Sheet::new(s));
        let mut contact = find(&[Kind::TopContact]);
        let mut interface = find(&[Kind::TopInterface, Kind::BottomInterface]);
        let mut base_interface = find(&[Kind::BaseInterface]);
        let mut base = find(&[Kind::Base, Kind::Branch]);
        // Organic trees stand on the object themselves.
        let mut bottom = find(&[Kind::BottomContact]).filter(|_| !is_organic);

        let raft = self.object.slicing.raft.filter(|r| r.interface_layers > 0);
        let on_raft = raft.is_some_and(|r| (layer.print_z - r.contact_top).abs() < EPSILON_MM);
        let (has_top, has_bottom) = (params.top.layers > 0, params.bottom.layers > 0);
        let ironed = contact.as_ref().filter(|_| has_top && params.ironing.is_some()).map(|c| c.area.clone());
        let mut loops = Vec::new();
        if let Some(sheet) = contact.as_mut().filter(|_| has_top && support.support_interface_loop_pattern)
            && let Some(i) = at(&self.stack.top_contacts, sheet.print_z)
        {
            let width = mm_to_units_f64(params.interface_flow.width());
            (loops, sheet.area) = contact_loops(&sheet.area, &self.stack.overhangs[i], width);
        }
        if has_top {
            if !on_raft && alike(&contact, &interface) {
                merge(&mut contact, &mut interface);
            }
        } else if params.same_filament && !on_raft {
            as_base(&mut base, &mut contact);
        }
        if !has_bottom && params.same_filament {
            as_base(&mut base, &mut bottom);
        } else if !on_raft && alike(&bottom, &contact) {
            match (has_top, has_bottom) {
                (true, true) => merge(&mut contact, &mut bottom),
                (false, true) => cut(&mut contact, &bottom),
                _ => cut(&mut bottom, &contact),
            }
        } else if alike(&bottom, &interface) {
            if has_bottom && interface.as_ref().is_some_and(|i| i.kind == Kind::BottomInterface) {
                merge(&mut bottom, &mut interface);
            } else {
                cut(&mut bottom, &interface);
            }
        }
        if is_organic && params.top.touching && !params.same_filament {
            // Walls are wider than the area drawn for them. They must not weld the interface to the object.
            let near: Vec<_> = [&contact, &interface].into_iter().flatten().map(|s| &s.area).collect();
            if !near.is_empty() {
                let near =
                    near.offset(mm_to_units_f64(params.base_flow.width().max(params.interface_flow.width())));
                for sheet in [&mut base, &mut base_interface].into_iter().flatten() {
                    sheet.area = sheet.area.difference(&near);
                }
            }
        }

        if on_raft && let Some(contact) = &mut contact {
            contact.kind = Kind::RaftInterface;
        }
        let mut sheets: Vec<Sheet> =
            [bottom, contact, interface, base_interface, base].into_iter().flatten().collect();
        // The thickest first: thin ones next to it must not be run over.
        sheets.sort_by(|a, b| b.height.total_cmp(&a.height));
        for sheet in &sheets {
            pen.covers = self.covers(sheet);
            let look = self.look_of(sheet, index)?;
            let is_top = matches!(sheet.kind, Kind::TopContact | Kind::RaftInterface);
            if is_top && !loops.is_empty() {
                let style =
                    PathStyle::new(Role::SupportInterface, &params.interface_flow.with_height(sheet.height)?);
                let mut group = pen.out.group(group(Order::Any));
                loops.iter().for_each(|l| pen.covers.line(&mut group, &style, l, false));
            }
            pen.draw(&sheet.area, &look);
        }
        pen.covers = Covers::default();
        if let Some(area) = ironed {
            self.iron(index, &area, pen);
        }
        Ok(())
    }

    /// How a sheet of normal and organic support is printed.
    fn look_of(&self, sheet: &Sheet, index: usize) -> Result<Look, FlowError> {
        let params = self.params;
        let support = &self.object.config.support;
        let turn = self.turns[index];
        let (has_top, has_bottom) = (params.top.layers > 0, params.bottom.layers > 0);
        let crosses = support.support_base_pattern == SupportPattern::RectilinearGrid && index % 2 == 1;
        let base_angle = if crosses { params.interface_angle } else { params.base_angle };
        let dense = |density: f64| {
            Hatch::contact(params, density, &params.interface_flow, params.interface_angle_at(turn))
        };
        let (hatch, flow, role) = match sheet.kind {
            Kind::Base | Kind::Branch => {
                if sheet.print_z - sheet.height < EPSILON_MM {
                    let density = support.raft_first_layer_density.fraction();
                    let flow = &params.first_flow;
                    let hatch = Hatch::lines(density, flow, params.interface_angle);
                    return Ok(self.look(index, hatch, Role::Support, flow, Walls::SheathFirst));
                }
                let is_tree = sheet.kind == Kind::Branch;
                let is_hollow =
                    matches!(support.support_base_pattern, SupportPattern::Hollow | SupportPattern::Default);
                let walls = match () {
                    () if is_tree && is_hollow => Walls::Hollow { double_above: params.double_wall_area },
                    () if is_tree || params.walled => Walls::Sheath,
                    () => Walls::None,
                };
                let hatch = Hatch::base(params, &params.base_flow, base_angle);
                let flow = params.base_flow.with_height(sheet.height)?;
                return Ok(self.look(index, hatch, Role::Support, &flow, walls));
            }
            Kind::RaftInterface => {
                let angle = params.raft_interface_angle_at(turn);
                let hatch = if has_top {
                    Hatch::contact(params, params.raft_density, &params.raft_flow, angle)
                } else {
                    Hatch::lines(params.raft_density, &params.raft_flow, angle).free()
                };
                (hatch, params.raft_flow, Role::SupportInterface)
            }
            Kind::TopContact | Kind::TopInterface if has_top => {
                (dense(params.top.density), params.interface_flow, Role::SupportInterface)
            }
            Kind::BottomContact | Kind::BottomInterface if has_bottom => {
                (dense(params.bottom.density), params.interface_flow, Role::SupportInterface)
            }
            Kind::BaseInterface => {
                let face = if has_top || !has_bottom { params.top } else { params.bottom };
                let angle = params.interface_angle_at(turn);
                let lines = Hatch::lines(face.density, &params.interface_flow, angle);
                let is_organic = params.style == SupportStyle::Organic;
                let hatch = if is_organic || params.walled { lines } else { lines.free() };
                (hatch, params.base_flow, Role::Support)
            }
            // Contacts without layers of interface.
            _ => {
                let hatch = Hatch::contact(params, params.base_density, &params.base_flow, base_angle);
                (hatch, params.base_flow, Role::Support)
            }
        };
        let (flow, role) = if sheet.bridging {
            (Flow::bridging(sheet.height, params.bottom_flow.nozzle())?, role)
        } else {
            (flow.with_height(sheet.height)?, role)
        };
        Ok(self.look(index, hatch, role, &flow, Walls::None))
    }

    /// Slabs that end within the height of a sheet.
    fn covers(&self, sheet: &Sheet) -> Covers {
        let stack = self.stack;
        let others = [&stack.base, &stack.interfaces, &stack.base_interfaces];
        let others = others.into_iter().filter(|_| sheet.kind == Kind::BottomContact);
        let bottom = sheet.print_z - sheet.height + EPSILON_MM;
        let mut lower: Vec<&Slab> = Vec::new();
        for list in [&stack.top_contacts].into_iter().chain(others) {
            let end = list.partition_point(|s| s.print_z < sheet.print_z - EPSILON_MM);
            let within = list[..end].iter().rev().take_while(|s| s.print_z > bottom);
            lower.extend(within.filter(|s| !s.area.is_empty()));
        }
        // The highest leaves the least room, so it is the one that counts.
        lower.sort_by(|a, b| b.print_z.total_cmp(&a.print_z));
        let margin = mm_to_units_f64(self.params.interface_flow.width()) / 2.0;
        Covers::new(lower.into_iter().map(|s| (s.area.offset(margin), sheet.print_z - s.print_z)))
    }

    /// Irons an area, but for what has something on top.
    // Orca: SupportCommon.cpp::generate_support_ironing
    fn iron(&self, index: usize, area: &MultiPolygon, pen: &mut Pen<'_>) {
        let Some(ironing) = &self.params.ironing else { return };
        let layer = &self.layers[index];
        let above = self.layers.get(index + 1);
        let above = above.filter(|a| a.print_z - a.height <= layer.print_z + EPSILON_MM);
        let above: Vec<&MultiPolygon> = above.into_iter().flat_map(|a| &a.slabs).map(|s| &s.area).collect();
        let area = if above.is_empty() { area.clone() } else { area.difference(&above) };
        let hatch = Hatch {
            pattern: ironing.pattern,
            density: 1.0,
            spacing: ironing.spacing,
            angle: self.params.interface_angle_at(self.turns[index]),
            edges: false,
        };
        let look = self.look(index, hatch, Role::Ironing, &ironing.flow, Walls::None);
        pen.hatch(&area, &look, group(Order::Any));
    }
}

/// Turns a contact into base, unless it differs from the base there is.
fn as_base(base: &mut Option<Sheet>, contact: &mut Option<Sheet>) {
    if alike(base, contact) {
        merge(base, contact);
    } else if base.is_none() {
        *base = contact.take_if(|c| !c.bridging).map(|c| Sheet { kind: Kind::Base, ..c });
    }
}

/// Lines as the settings describe them. The spacing is in mm.
#[derive(Clone, Copy)]
struct Hatch {
    pattern: InfillPattern,
    density: f64,
    spacing: f64,
    angle: f64,
    edges: bool,
}

impl Hatch {
    fn base(params: &Params, flow: &Flow, angle: f64) -> Self {
        let lines = Self { pattern: params.base_pattern, ..Self::lines(params.base_density, flow, angle) };
        if params.walled { lines } else { lines.free() }
    }

    /// Next to the object.
    fn contact(params: &Params, density: f64, flow: &Flow, angle: f64) -> Self {
        let lines = Self { pattern: params.contact_pattern, ..Self::lines(density, flow, angle) };
        let is_interlaced = params.interface_pattern == SupportInterfacePattern::RectilinearInterlaced;
        if is_interlaced { lines } else { lines.free() }
    }

    /// Lines that carry others and have no wall, which need long edges of their own.
    fn free(self) -> Self {
        /// Solid enough to do without.
        const SOLID: f64 = 0.95;
        Self { edges: self.pattern == InfillPattern::Rectilinear && self.density <= SOLID, ..self }
    }

    fn lines(density: f64, flow: &Flow, angle: f64) -> Self {
        Self { pattern: InfillPattern::Rectilinear, density, spacing: flow.spacing(), angle, edges: false }
    }
}
