//! Which filament and nozzle prints what on each layer, and in which order.
//!
//! [`plan`] merges the layers of all objects by height and decides for the whole print:
//!
//! 1. [`layers`]: what has to be printed at each height, and with which filaments;
//! 2. `mix`: the real filaments that stand in for mixed ones;
//! 3. [`group`]: the nozzle for each filament, if the printer gives a choice;
//! 4. [`order`]: the order of the filaments on each layer;
//! 5. `purge`: how much to flush at each change, and which infill, support or objects take up some of it.
//!
//! The result is a [`ToolPlan`]. The prime tower is built from it, and the sequence of moves follows it: for every
//! [`Visit`] of a layer, all lines whose [`Assigned`] filament is that of the visit.
//!
//! Lines ask for a filament *slot* by their settings. The plan answers with [`ToolLayer::assigned`], which knows about
//! mixed slots, tool changes set with the layer slider, lines that take up a purge, and support that may use whichever
//! filament is loaded.

pub mod group;
pub mod layers;
mod mix;
pub mod order;
mod purge;
#[cfg(test)]
mod tests;

use std::ops::Range;

use rslicer_config::enums::{FilamentMapMode, PrintSequence, WipeTowerType};
use rslicer_config::{CustomGcode, PrintConfig};
use rslicer_print::{FilamentId, LayerId, ObjectContext, ObjectLayers, RegionId, Roles, ToolId, Toolpaths};

use group::{GroupError, Loaded, Nozzle};

/// An object with its toolpaths.
#[derive(Clone, Copy)]
pub struct Object<'a> {
    pub context: &'a ObjectContext,
    /// Needs walls, fills and support, and outlines for the order on the first layer. What is missing counts as empty.
    pub layers: &'a ObjectLayers,
    pub copies: usize,
}

/// Where a filament cannot be printed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Avoid {
    /// Extruders that do not reach an object of this filament, one bit for each. `filament_printable` is added.
    pub tools: u32,
    /// Types of nozzles for which its preset has no settings. See [`layers::avoided_nozzles`].
    pub nozzles: Vec<rslicer_config::enums::NozzleVolumeType>,
}

/// What the plan is made from.
#[derive(Clone, Copy)]
pub struct Request<'a> {
    pub config: &'a PrintConfig,
    /// In the order of printing if they are finished one by one.
    pub objects: &'a [Object<'a>],
    pub custom_gcode: &'a CustomGcode,
    /// The printer feeds its filaments to a few nozzles, as those of Bambu Lab do. Otherwise a printer has one nozzle
    /// for all filaments, or one for each.
    pub maps_filaments: bool,
    /// By filament; may be shorter.
    pub avoid: &'a [Avoid],
    /// The filaments in the printer, for each extruder. Empty if unknown.
    pub loaded: &'a [Vec<Loaded>],
    /// Every filament can feed every extruder.
    pub has_filament_switcher: bool,
    /// Filaments may move to other nozzles during the print (`enable_filament_dynamic_map`).
    pub regroups: bool,
}

impl<'a> Request<'a> {
    pub fn new(config: &'a PrintConfig, objects: &'a [Object<'a>], custom_gcode: &'a CustomGcode) -> Self {
        Self {
            config,
            objects,
            custom_gcode,
            maps_filaments: false,
            avoid: &[],
            loaded: &[],
            has_filament_switcher: false,
            regroups: false,
        }
    }

    fn by_object(&self) -> bool {
        self.config.sequence.print_sequence == PrintSequence::ByObject
            && self.objects.iter().map(|o| o.copies).sum::<usize>() > 1
    }

    /// The design of the prime tower. The option does not matter for Bambu Lab printers.
    ///
    /// Orca: Print.cpp::Print::wipe_tower_type
    pub fn tower_type(&self) -> WipeTowerType {
        if self.maps_filaments { WipeTowerType::Type1 } else { self.config.tower.wipe_tower_type }
    }

    /// Whether changes flush the filament that is in the nozzle, instead of just getting a nozzle ready that has had a
    /// rest.
    fn flushes(&self) -> bool {
        let changes = &self.config.filament_change;
        self.tower_type() == WipeTowerType::Type1
            || (self.config.tower.purge_in_prime_tower && changes.single_extruder_multi_material)
    }
}

/// Where lines come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Source {
    Walls,
    Fills,
    Support,
}

/// What an object prints at one height.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Part {
    /// Index of the object.
    pub object: u32,
    pub layer: Option<LayerId>,
    /// Index into the object's support layers.
    pub support: Option<u32>,
}

/// A share of a layer's height for one of the components of a mixed filament.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sublayer {
    pub filament: FilamentId,
    /// The shares of a layer add up to one.
    pub share: f32,
}

/// What a mixed filament stands for in an object on a layer.
#[derive(Clone, Debug, PartialEq)]
struct Mix {
    object: u32,
    slot: FilamentId,
    /// From the bottom.
    parts: Vec<Sublayer>,
}

/// The filaments that print some lines.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Assigned<'a> {
    One(FilamentId),
    /// The lines are printed several times, one above the other, each for a share of the height.
    Sublayers(&'a [Sublayer]),
}

/// Lines that print with another filament than they would, to take up what has to be purged.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Taker {
    object: u32,
    copy: u32,
    source: Source,
    /// The first group of a unit.
    group: u32,
    filament: FilamentId,
}

/// A change of filament.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Change {
    /// The filament that printed before.
    pub from: FilamentId,
    /// The filament that is in the nozzle and has to be flushed out. `None` if the nozzle is clean or still has the one
    /// it needs.
    pub flushes: Option<FilamentId>,
    /// mm³ to flush in all.
    pub volume: f32,
    /// mm³ that it takes to clean the nozzle. Custom G-code may flush that itself, also if we do not.
    pub needed: f32,
    /// What is left of that after the lines that take up some of it.
    pub rest: f32,
}

/// The time in a layer during which one filament prints.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Visit {
    pub filament: FilamentId,
    /// Index into [`ToolPlan::nozzles`].
    pub nozzle: u8,
    /// What has to happen first, unless the filament printed last.
    pub change: Option<Change>,
}

/// A layer of the prime tower.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TowerSpan {
    /// Top of the tower's layer. Layers of the print that are too close to each other share one.
    pub z: f64,
    pub height: f64,
    /// Completes the tower's layer.
    pub is_end: bool,
}

/// Everything that prints at one height.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ToolLayer {
    /// Top of the layer above the bed, in mm.
    pub z: f64,
    /// Of the highest part.
    pub height: f64,
    /// By object. Empty for layers that only the tower needs.
    pub parts: Vec<Part>,
    /// In the order of printing.
    pub visits: Vec<Visit>,
    /// Whether the skirt has lines at this height, if it is that high.
    pub skirt: bool,
    pub tower: Option<TowerSpan>,
    /// The item of [`CustomGcode`] that precedes the layer.
    pub custom: Option<usize>,
    /// Prints all parts of objects, as set with the layer slider.
    pub forced: Option<FilamentId>,
    mixes: Vec<Mix>,
    takers: Vec<Taker>,
}

/// Layers from the bottom up.
#[derive(Clone, Debug, PartialEq)]
pub struct Pass {
    /// Index of the object and its copy, if they are printed one by one.
    pub object: Option<(u32, u32)>,
    pub layers: Vec<ToolLayer>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stats {
    pub changes: u32,
    /// Changes that flush a nozzle.
    pub flushes: u32,
    /// mm³ of each filament that is wasted, the lines that take up a purge deducted.
    pub flushed: Vec<f64>,
}

impl Stats {
    pub fn volume(&self) -> f64 {
        self.flushed.iter().sum()
    }

    /// In g.
    pub fn weight(&self, config: &PrintConfig) -> f64 {
        let weight = |(i, volume): (usize, &f64)| volume * config.filament.filament_density.at(i) * 0.001;
        self.flushed.iter().enumerate().map(weight).sum()
    }
}

/// What other settings would waste, to show what the grouping saves.
#[derive(Clone, Debug, PartialEq)]
pub struct Alternatives {
    /// All filaments in one nozzle.
    pub one_nozzle: Stats,
    /// The grouping that wastes the least.
    pub best: Stats,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolPlan {
    /// One, or if objects are finished one by one, one for each copy.
    pub passes: Vec<Pass>,
    pub nozzles: Vec<Nozzle>,
    /// The nozzle for each filament at the start of the print. [`Visit::nozzle`] says it for each layer.
    pub nozzle_of: Vec<u8>,
    /// The filaments that print, sorted.
    pub filaments: Vec<FilamentId>,
    pub stats: Stats,
    /// If the printer has several nozzles to choose from.
    pub alternatives: Option<Alternatives>,
}

impl ToolPlan {
    /// The extruder of a visit.
    pub fn tool(&self, visit: &Visit) -> ToolId {
        self.nozzles[usize::from(visit.nozzle)].tool
    }

    pub fn first_filament(&self) -> Option<FilamentId> {
        self.visits().next().map(|v| v.filament)
    }

    /// The filaments that touch the bed. Others, for instance those of support interfaces, must not raise its
    /// temperature.
    // Orca: Print.cpp::Print::get_slice_used_filaments
    pub fn on_bed(&self) -> impl Iterator<Item = FilamentId> {
        let first = self.passes.iter().filter_map(|p| p.layers.first());
        first.flat_map(|l| &l.visits).map(|v| v.filament)
    }

    pub fn visits(&self) -> impl Iterator<Item = &Visit> {
        self.passes.iter().flat_map(|p| &p.layers).flat_map(|l| &l.visits)
    }

    /// `filament_map` as the grouping has it: extruders counted from one.
    pub fn filament_map(&self) -> Vec<i32> {
        self.nozzle_of.iter().map(|n| i32::from(self.nozzles[usize::from(*n)].tool.0) + 1).collect()
    }
}

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum ToolError {
    #[error(transparent)]
    Group(#[from] GroupError),
    #[error("{kind} (filament {}) cannot be printed with extruder {}", .filament.0 + 1, .tool.0 + 1)]
    Unprintable { filament: FilamentId, kind: String, tool: ToolId },
    #[error("there is no filament {}", .0.0 + 1)]
    NoSuchFilament(FilamentId),
}

impl ToolLayer {
    pub fn bottom_z(&self) -> f64 {
        self.z - self.height
    }

    pub fn filaments(&self) -> impl ExactSizeIterator<Item = FilamentId> + DoubleEndedIterator {
        self.visits.iter().map(|v| v.filament)
    }

    /// The filaments that print a unit of toolpaths, see [`Toolpaths::units`]. They are among those of the visits.
    ///
    /// `index` is that of the object in the request. Copies differ only if lines take up a purge.
    pub fn assigned(
        &self,
        object: &ObjectContext,
        (index, copy): (usize, usize),
        source: Source,
        toolpaths: &Toolpaths,
        unit: Range<usize>,
    ) -> Assigned<'_> {
        let key = (index as u32, copy as u32, source, unit.start as u32);
        let taker = self.takers.binary_search_by_key(&key, |t| (t.object, t.copy, t.source, t.group));
        if let Ok(taker) = taker {
            return Assigned::One(self.takers[taker].filament);
        }
        let (slot, roles) = slot_of(object, source, toolpaths, unit, self.forced);
        match slot {
            Some(slot) => {
                let mix = self.mixes.iter().find(|m| m.object == index as u32 && m.slot == slot);
                match mix.map(|m| &m.parts[..]) {
                    None => Assigned::One(slot),
                    Some([only]) => Assigned::One(only.filament),
                    Some(parts) => Assigned::Sublayers(parts),
                }
            }
            None => Assigned::One(self.whichever(object, roles)),
        }
    }

    /// Whether lines of the layer print with another filament than their settings say, to take up a purge.
    pub fn has_takers(&self) -> bool {
        !self.takers.is_empty()
    }

    /// The filament for support that may take any: the first of the layer, but better none that is meant for contact
    /// with the object.
    // Orca: GCode.cpp::GCode::process_layer
    fn whichever(&self, object: &ObjectContext, roles: Roles) -> FilamentId {
        let filament = &object.print.filament;
        let support = &object.config.support;
        let interface = FilamentId::from_config(support.support_interface_filament);
        let is_body = !is_interface(roles);
        let is_other = |f: &FilamentId| !is_body || Some(*f) != interface;
        let is_plain = |f: &FilamentId| {
            !filament.filament_soluble.at(f.index()) && !filament.filament_is_support.at(f.index())
        };
        let find = |test: &dyn Fn(&FilamentId) -> bool| self.filaments().find(|f| test(f));
        find(&|f| is_other(f) && is_plain(f))
            .or_else(|| find(&is_other))
            .or_else(|| self.filaments().next())
            .unwrap_or_default()
    }
}

fn is_interface(roles: Roles) -> bool {
    roles.within(Roles::of(&[rslicer_print::Role::SupportInterface]))
}

/// The slot that settings give a unit of toolpaths, and its roles. `None` is whichever filament is loaded.
fn slot_of(
    object: &ObjectContext,
    source: Source,
    toolpaths: &Toolpaths,
    unit: Range<usize>,
    forced: Option<FilamentId>,
) -> (Option<FilamentId>, Roles) {
    let roles = unit.clone().fold(Roles::NONE, |all, g| all.union(toolpaths.group_at(g).roles()));
    if forced.is_some() && source != Source::Support {
        return (forced, roles);
    }
    let inner_walls = unit.clone().all(|g| toolpaths.group_at(g).is_inner_wall());
    let region = toolpaths.group_at(unit.start).info().region;
    // Support has no region of its own.
    let region = if region.index() < object.regions.len() { region } else { RegionId(0) };
    (object.group_filament(region, roles, inner_walls), roles)
}

/// Decides which filaments and nozzles print each layer.
///
/// Orca: ToolOrdering.cpp::ToolOrdering::ToolOrdering
pub fn plan(request: &Request) -> Result<ToolPlan, ToolError> {
    layers::plan(request)
}

/// How the user wants filaments assigned to nozzles.
fn map_mode(request: &Request) -> FilamentMapMode {
    request.config.sequence.filament_map_mode
}
