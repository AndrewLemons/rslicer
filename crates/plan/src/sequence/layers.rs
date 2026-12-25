//! Prints layers: what happens between them, then filament by filament, and copy by copy with a short way around the
//! plate.

use std::collections::{BTreeMap, BTreeSet};

use rslicer_config::enums::{DraftShield, GcodeFlavor, LiftType, PowerLossRecovery, PrinterStructure};
use rslicer_gcode::variables::{BeforeLayerChange, LayerChange, WrappingDetection};
use rslicer_gcode::{Cmd, Limit, Mark};
use rslicer_geometry::glam::DVec2;
use rslicer_geometry::{Point, Polygon, UNITS_PER_MM, Vector, mm_to_units, order_points};
use rslicer_print::{ChainBuf, FilamentId, Flow, RegionId, SliceError, Toolpaths};

use super::lines::{Neighbours, RingPlan};
use super::picture::Moment;
use super::schedule::{IslandLoad, Load, PrintLayer, Unit, failed, goes_by_list, is_ironing, toolpaths};
use super::speeds::Settings;
use super::surroundings::Prepared;
use super::tour;
use super::tower::Turn;
use super::writer::{Site, Writer};
use super::{Input, Skirt};
use crate::tools::{Part, Source, ToolLayer};
use crate::travel::Purpose;

/// Everything that is remembered from layer to layer.
pub(super) struct Printer<'a> {
    pub input: &'a Input,
    pub writer: Writer<'a>,
    /// The printer is one of Bambu Lab's, which have commands and habits of their own.
    pub bambu: bool,
    /// The first of the labels of each object.
    labels: Vec<u32>,
    /// For each skirt, how often it was printed, and its height in mm.
    skirts: Vec<(u32, f64)>,
    brims_done: Vec<bool>,
    /// By filament: the ways around the plate, which stay the same as long as the islands do.
    tours: BTreeMap<FilamentId, Tour>,
    /// The commands that end the first layer were given.
    pub left_first_layer: bool,
    /// Temperature of the bed as last set, in °C.
    pub bed: Option<i32>,
    /// Tools that were told a temperature.
    pub heated: BTreeSet<u8>,
    /// Changes of filament so far.
    pub changes: i32,
    /// Weight in g of all filament up to the last layer change.
    last_weight: f64,
    /// mm
    last_z: f64,
    pub most_used_tool: usize,
    /// Height up to which each filament is used, in mm.
    pub last_use: Vec<f64>,
    /// Where all nozzles can go.
    pub shared_area: Polygon,
    /// The filament that the start G-code loaded.
    pub loaded: Option<FilamentId>,
    /// See [`Self::numbers_ahead`].
    pub ahead: Vec<u32>,
}

/// An island, or a whole copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Node {
    part: usize,
    copy: usize,
    /// Index in the load.
    island: Option<usize>,
    at: Point,
}

/// What is printed of a copy in one go.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Stop {
    part: usize,
    copy: usize,
    /// Indices in the load. All if there are none.
    islands: Vec<usize>,
    /// The copy has not been visited on this layer.
    first: bool,
}

#[derive(Default)]
struct Tour {
    nodes: Vec<Node>,
    stops: Vec<Stop>,
}

/// A copy of an object on a layer.
struct Scene<'s> {
    input: &'s Input,
    prepared: &'s Prepared,
    layer: &'s ToolLayer,
    part: usize,
    copy: usize,
    filament: FilamentId,
}

/// When walls are printed.
#[derive(Clone, Copy, PartialEq, Eq)]
enum WallPass {
    BeforeInfill,
    /// Walls that only the infill holds up.
    Hanging,
    AfterInfill,
}

impl<'s> Scene<'s> {
    fn part(&self) -> &'s Part {
        &self.layer.parts[self.part]
    }

    fn toolpaths(&self, source: Source) -> Option<&'s Toolpaths> {
        toolpaths(&self.input.objects[self.part().object as usize], self.part(), source)
    }

    /// The toolpaths that hold a unit of this scene.
    fn holder(&self, source: Source) -> &'s Toolpaths {
        self.toolpaths(source).expect("units are made from toolpaths")
    }

    fn region_of(&self, unit: &Unit) -> RegionId {
        self.holder(unit.source).group_at(unit.groups.start).info().region
    }

    fn site(&self, source: Source, region: RegionId, share: Option<[f32; 2]>) -> Site<'s> {
        let part = self.part();
        let index = part.object as usize;
        let object = &self.input.objects[index];
        let context = &*object.context;
        let is_support = source == Source::Support;
        let on_bed = match part.layer.filter(|_| !is_support) {
            Some(layer) => context.is_on_bed(layer),
            None => {
                let supports = object.layers.support.as_ref();
                let support = part.support.and_then(|i| supports?.get(i as usize));
                support.is_some_and(|s| s.print_z - s.height < rslicer_geometry::EPSILON_MM)
            }
        };
        let region = region.index().min(context.regions.len() - 1);
        Site {
            settings: Settings {
                over_raft: !is_support && !on_bed && part.layer.is_some_and(|l| l.index() == 0),
                first_layer: on_bed,
                layer: part.layer.map_or(u32::MAX, |l| l.0),
                ..settings(self.input, index, region, self.filament)
            },
            prepared: self.prepared,
            shift: object.copies[self.copy].shift,
            object: Some((object, &self.prepared.parts[self.part])),
            layer: part.layer.filter(|_| !is_support),
            is_support,
            share,
        }
    }
}

/// Settings for lines of a region, as if on an upper layer.
pub(super) fn settings(input: &Input, object: usize, region: usize, filament: FilamentId) -> Settings<'_> {
    let context = &input.objects[object].context;
    Settings {
        print: &input.config,
        object: &context.config,
        region: &context.regions[region].config,
        filament: filament.index(),
        tool: input.tools.tool(filament).index(),
        nozzle_diameter: input.tools.nozzle(filament).diameter,
        first_layer: false,
        over_raft: false,
        layer: u32::MAX,
    }
}

/// Where a loop starts that is to be entered from a direction.
// Orca: GCode.cpp::Skirt::find_start_point
fn start_towards(points: &[Point], degrees: f64) -> Point {
    let bounds = rslicer_geometry::Rect::from_points(points.iter().copied());
    let radius = bounds.center().distance(bounds.min);
    bounds.center() + Vector::from_f64(DVec2::from_angle(degrees.to_radians()) * radius)
}

impl<'a> Printer<'a> {
    pub fn new(input: &'a Input, writer: Writer<'a>, layers: &[PrintLayer<'_>]) -> Self {
        let mut next = 0;
        let mut first_label = |copies: usize| {
            next += copies as u32;
            next - copies as u32
        };
        let mut last_use = vec![0.0; input.tools.filament_count()];
        let mut uses = vec![0; input.tools.nozzles().len()];
        for layer in layers {
            let mut used = vec![false; uses.len()];
            for filament in layer.tools.filaments() {
                last_use[filament.index()] = f64::max(last_use[filament.index()], layer.tools.z);
                used[input.tools.tool(filament).index()] = true;
            }
            uses.iter_mut().zip(used).for_each(|(n, used)| *n += u32::from(used));
        }
        Self {
            bambu: input.config.output.printer_model.starts_with("Bambu Lab"),
            labels: input.objects.iter().map(|o| first_label(o.copies.len())).collect(),
            skirts: vec![(0, 0.0); input.skirts.len()],
            brims_done: vec![false; input.brims.len()],
            tours: BTreeMap::new(),
            left_first_layer: false,
            bed: None,
            heated: BTreeSet::new(),
            changes: 0,
            last_weight: 0.0,
            last_z: 0.0,
            // Of several, the last.
            most_used_tool: (0..uses.len()).max_by_key(|&i| uses[i]).unwrap_or(0),
            last_use,
            shared_area: crate::tower::shared_area(&input.config),
            loaded: None,
            ahead: vec![],
            input,
            writer,
        }
    }

    /// The settings that count between lines: those of an object on the layer.
    pub fn settings_of(&self, layer: Option<&PrintLayer<'_>>) -> Settings<'a> {
        let object = layer.and_then(|l| l.tools.parts.first()).map_or(0, |p| p.object as usize);
        let filament = FilamentId::from_index(self.writer.filament());
        let is_first = layer.is_none_or(|l| l.is_first);
        Settings { first_layer: is_first, ..settings(self.input, object, 0, filament) }
    }

    /// Prints a layer. The stream's layer has been started.
    // Orca: GCode.cpp::GCode::process_layer
    pub fn layer(&mut self, layer: &PrintLayer<'a>, prepared: &Prepared) -> Result<(), SliceError> {
        let is_vase = self.is_vase(layer);
        self.writer.clips_loops = !is_vase;
        self.change_layer(layer)?;
        let input = self.input;
        let changes = self.changes;
        let mut used_tower = false;
        let moment = self.plan_picture(layer, prepared);
        if moment == Moment::BeforeLayer {
            self.take_picture(layer, prepared)?;
        }
        let mut has_picture = moment != Moment::BetweenLines;
        let mut probes = input.config.bed.enable_wrapping_detection
            && !input.config.templates.wrapping_detection_gcode.is_empty();

        for (i, visit) in layer.tools.visits.iter().enumerate() {
            let filament = visit.filament;
            let turn = Turn::new(input.tower.as_deref(), layer, i);
            if probes && input.tower.is_none() {
                self.probe_for_clumps(layer)?;
                probes = false;
            }
            used_tower |= turn.is_some();
            if turn.is_some() || self.writer.nozzle.filament() != Some(filament.index()) {
                let last = self.writer.nozzle.filament().map(FilamentId::from_index);
                let from_camera =
                    last.is_some_and(|f| self.input.tools.tool(f).index() == self.most_used_tool);
                let leaves_view = if input.tools.nozzles().len() == 2 { from_camera } else { turn.is_some() };
                if !has_picture && leaves_view {
                    self.take_picture(layer, prepared)?;
                    has_picture = true;
                }
                if probes && turn.is_some() {
                    self.probe_for_clumps(layer)?;
                    probes = false;
                }
                let change = visit.change.as_ref();
                if self.writer.nozzle.filament() != Some(filament.index()) {
                    self.writer.flushed_for = self.objects_to_flush_for(layer, prepared, i);
                }
                match turn {
                    Some(turn) => self.visit_tower(filament, change, turn, layer)?,
                    None => self.change_filament(filament, change, layer.tools.z, Some(layer), None)?,
                }
            }
            for skirt in 0..self.input.skirts.len() {
                if self.input.skirts[skirt].copies.is_empty() {
                    self.skirt(skirt, layer, prepared, filament)?;
                }
            }
            for stop in self.stops(i, layer, prepared, filament) {
                self.stop(i, &stop, layer, prepared, filament, &mut has_picture)?;
            }
        }
        if !has_picture || self.writer.picture.is_some() {
            self.take_picture(layer, prepared)?;
        }
        self.writer.nozzle.layer_mut().spiral = is_vase && self.changes == changes && !used_tower;
        Ok(())
    }

    /// Whether the layer is one rising line.
    fn is_vase(&self, layer: &PrintLayer<'_>) -> bool {
        let print = &self.input.config;
        let [part] = layer.tools.parts[..] else { return false };
        let Some(id) = part.layer.filter(|_| print.spiral.spiral_mode && part.support.is_none()) else {
            return false;
        };
        let object = &self.input.objects[part.object as usize];
        let has_shield = print.skirt.draft_shield == DraftShield::Enabled;
        let number = i64::from(id.0);
        if number == 0 && !self.input.brims.is_empty()
            || has_shield
            || number < i64::from(print.skirt.skirt_height)
            || toolpaths(object, &part, Source::Fills).is_some_and(|t| !t.is_empty())
        {
            return false;
        }
        let mut walls = vec![0; object.context.regions.len()];
        for group in toolpaths(object, &part, Source::Walls).into_iter().flat_map(Toolpaths::groups) {
            walls[group.info().region.index()] += group.chains().len();
        }
        let is_closed =
            |r: usize| i64::from(object.context.regions[r].config.shells.bottom_shell_layers) > number;
        walls.iter().enumerate().all(|(r, &n)| n <= 1 && !(n > 0 && is_closed(r)))
    }

    // Orca: GCode.cpp::GCode::change_layer and what surrounds its call
    fn change_layer(&mut self, layer: &PrintLayer<'_>) -> Result<(), SliceError> {
        let input = self.input;
        let print = &*input.config;
        let templates = &print.templates;
        let (tools, z) = (layer.tools, layer.tools.z);
        let index = self.writer.layer + 1;
        let height = if layer.is_first { z } else { z - self.last_z };
        self.last_z = z;
        self.writer.layer_z = z;
        self.writer.max_layer_z = self.writer.max_layer_z.max(z);
        self.writer.is_first_layer = layer.is_first;
        let max_layer_z = self.writer.max_layer_z;
        {
            let out = self.writer.nozzle.layer_mut();
            (out.z, out.height, out.below, out.joins_next) =
                (z, height as f32, layer.below, layer.joins_next);
        }

        let start = self.writer.nozzle.layer_mut().ops.len();
        let rise = |kind| if kind == LiftType::Auto { LiftType::Spiral } else { kind };
        if self.writer.is_in_object() && !templates.before_layer_change_gcode.is_empty() {
            let kind = rise(self.writer.nozzle.motion().lift_kind);
            self.writer.retract(&self.settings_of(Some(layer)), Purpose::Travel, kind, false, None);
            self.writer.write_labels();
        }
        let event = BeforeLayerChange { layer_num: index, layer_z: z, max_layer_z };
        self.writer.custom("before_layer_change_gcode", &templates.before_layer_change_gcode, &event)?;

        self.writer.layer = index;
        let settings = self.settings_of(Some(layer));
        let motion = self.writer.nozzle.motion();
        let to = mm_to_units(z + print.first_layer.z_offset);
        if motion.retract_at_layer_change && self.writer.nozzle.would_move_to(to) {
            let kind = rise(motion.lift_kind);
            self.writer.retract(&settings, Purpose::Travel, kind, false, None);
        }
        self.writer.write_labels();
        // From above the finished objects only the next travel goes down, once it is there.
        if print.spiral.spiral_mode && self.writer.nozzle.state().z < to {
            self.writer.nozzle.go_to_z(to);
        }
        self.writer.nozzle.enter_layer(to, layer.is_first);

        if !self.takes_picture_between_lines() && !self.bambu {
            let event = self.picture_event(z);
            self.writer.custom("time_lapse_gcode", &templates.time_lapse_gcode, &event)?;
        }
        let event = self.layer_change_event(z);
        self.writer.custom("layer_change_gcode", &templates.layer_change_gcode, &event)?;
        // Marlin adds up relative positions too, and gets less precise the longer it does. Most templates start over by
        // themselves. The reference refuses to slice with those that do not.
        // Orca: Print.cpp::Print::validate
        if print.output.use_relative_e_distances
            && matches!(print.output.gcode_flavor, GcodeFlavor::MarlinLegacy | GcodeFlavor::Marlin2)
            && !self.bambu
        {
            let ops = &self.writer.nozzle.layer_mut().ops[start..];
            if !ops.iter().any(|op| op.cmd() == Cmd::Mark(Mark::ResetE)) {
                self.writer.nozzle.push(Cmd::Mark(Mark::ResetE));
            }
        }

        let motion = &settings.object.motion;
        let n = settings.tool;
        let accelerations = [motion.default_acceleration.at(n), motion.initial_layer_acceleration.at(n)];
        let jerks = [motion.default_jerk.at(n), motion.initial_layer_jerk.at(n)];
        let either =
            |values: [f64; 2], i: usize| if values[0] > 0.0 && values[1] > 0.0 { values[i] } else { 0.0 };
        if layer.is_first {
            self.writer.nozzle.set_dynamics(either(accelerations, 1), either(jerks, 1), false);
            let deviation = motion.default_junction_deviation.at(n);
            if print.output.gcode_flavor == GcodeFlavor::Marlin2 && deviation > 0.0 {
                self.writer.nozzle.push(Cmd::Limit(Limit::JunctionDeviation, deviation as f32));
            }
        } else if !self.left_first_layer {
            self.left_first_layer = true;
            self.power_loss_recovery(print.output.enable_power_loss_recovery);
            if self.bambu && print.output.scan_first_layer {
                // Not a drop may fall on what the lidar looks at.
                self.writer.retract(&settings, Purpose::Travel, LiftType::Normal, false, None);
                self.writer.nozzle.layer_mut().push_text("M976 S1 P1 ; look at the first layer\nM400 P100");
                self.writer.nozzle.unretract();
            }
            self.writer.nozzle.set_dynamics(either(accelerations, 0), either(jerks, 0), false);
            self.leave_first_layer();
        }
        if let (None, Some(custom)) = (layer.only, tools.custom) {
            self.writer.insert(custom)?;
        }
        Ok(())
    }

    // Orca: GCodeWriter.cpp::GCodeWriter::enable_power_loss_recovery
    pub fn power_loss_recovery(&mut self, mode: PowerLossRecovery) {
        let on = match mode {
            PowerLossRecovery::PrinterConfiguration => return,
            PowerLossRecovery::Enable => 1,
            PowerLossRecovery::Disable => 0,
        };
        let layer = self.writer.nozzle.layer_mut();
        if self.bambu {
            layer.push_text(&format!("M1003 S{on}"));
        } else if self.input.config.output.gcode_flavor == GcodeFlavor::Marlin2 {
            layer.push_text(&format!("M413 S{on}"));
        }
    }

    // Orca: GCode.cpp::GCode::process_layer_change_gcode, mass_load_limited_machine_acceleration
    fn layer_change_event(&mut self, z: f64) -> LayerChange {
        let limits = &self.input.config.limits;
        let weight = self.writer.weight();
        let slowest = limits.machine_max_acceleration_y.iter().copied().fold(1e10, f64::min);
        let (force, bed) = (limits.machine_max_force_y, limits.machine_bed_mass_y);
        // Newtons to g mm/s².
        let loaded =
            if force > 0.0 && bed > 0.0 && weight > 0.0 { force * 1e6 / (bed + weight) } else { slowest };
        LayerChange {
            layer_num: self.writer.layer,
            layer_z: z,
            max_layer_z: self.writer.max_layer_z,
            most_used_physical_extruder_id: self.physical(self.most_used_tool),
            curr_y_acceleration_limit: loaded.min(slowest),
            curr_accumulated_mass: weight,
            previous_layer_mass: weight - std::mem::replace(&mut self.last_weight, weight),
        }
    }

    /// Lets the printer find out whether filament has wrapped around the nozzle. Its G-code knows on which layers.
    // Orca: GCode.cpp::GCode::process_layer, insert_wrapping_detection_gcode
    fn probe_for_clumps(&mut self, layer: &PrintLayer<'_>) -> Result<(), SliceError> {
        let settings = self.settings_of(Some(layer));
        self.writer.retract(&settings, Purpose::Travel, LiftType::Spiral, true, None);
        self.writer.write_labels();
        let tool = self.input.tools.tool(FilamentId::from_index(self.writer.filament())).index();
        let event = WrappingDetection {
            layer_num: self.writer.layer,
            layer_z: layer.tools.z,
            max_layer_z: self.writer.max_layer_z,
            most_used_physical_extruder_id: self.physical(self.most_used_tool),
            curr_physical_extruder_id: self.physical(tool),
        };
        let templates = &self.input.config.templates;
        self.writer.custom("wrapping_detection_gcode", &templates.wrapping_detection_gcode, &event)?;
        self.writer.nozzle.lose_position();
        Ok(())
    }

    pub(super) fn physical(&self, tool: usize) -> i32 {
        self.input.config.extruders.physical_extruder_map.at(tool)
    }

    /// The copies that a filament visits, and in which order it prints their islands.
    fn stops(
        &mut self,
        visit: usize,
        layer: &PrintLayer<'_>,
        prepared: &Prepared,
        filament: FilamentId,
    ) -> Vec<Stop> {
        let input = self.input;
        let parts = &layer.tools.parts;
        if goes_by_list(input) || layer.only.is_some() {
            let mut out = vec![];
            for (i, part) in parts.iter().enumerate() {
                for copy in 0..input.objects[part.object as usize].copies.len() {
                    let is_here = layer.only.is_none_or(|only| only == (part.object as usize, copy));
                    if is_here && !prepared.load(visit, i, copy).is_empty() {
                        out.push(Stop { part: i, copy, islands: vec![], first: true });
                    }
                }
            }
            return out;
        }

        let mut nodes = vec![];
        for (i, part) in parts.iter().enumerate() {
            let object = &input.objects[part.object as usize];
            for (copy, at) in object.copies.iter().enumerate() {
                let load = prepared.load(visit, i, copy);
                if load.is_empty() {
                    continue;
                }
                let first = nodes.len();
                for (k, island) in load.islands.iter().enumerate() {
                    if let Some(center) = center(input, part, island) {
                        nodes.push(Node {
                            part: i,
                            copy,
                            island: Some(k),
                            at: to_whole_mm(center + at.shift),
                        });
                    }
                }
                if nodes.len() == first {
                    let at = to_whole_mm(Point::ZERO + at.shift);
                    nodes.push(Node { part: i, copy, island: None, at });
                }
            }
        }
        let tour = self.tours.entry(filament).or_default();
        if tour.nodes != nodes {
            let points: Vec<Point> = nodes.iter().map(|n| n.at).collect();
            let tower = &input.config.tower;
            let has_tower = tower.enable_prime_tower && input.plan.filaments.len() > 1;
            // The reference mixes up units here and always ends near the origin, which is as good without a tower.
            let end = match has_tower {
                true => Point::from_mm(DVec2::new(tower.wipe_tower_x.at(0), tower.wipe_tower_y.at(0))),
                false => Point::ZERO,
            };
            let mut order = tour::order(&points, input.config.sequence.print_order, Some(end));
            // The layer ends where the tour starts.
            order.reverse();
            tour.stops = join_stops(&nodes, &order);
            tour.nodes = nodes;
        }
        // Lines that belong to no island are printed at the last visit of a copy.
        let mut stops = tour.stops.clone();
        for (i, _) in parts.iter().enumerate() {
            for copy in 0..input.objects[parts[i].object as usize].copies.len() {
                let load = prepared.load(visit, i, copy);
                let rest = load.islands.iter().rposition(|l| center(input, &parts[i], l).is_none());
                let stop = stops.iter_mut().rfind(|s| (s.part, s.copy) == (i, copy));
                if let (Some(rest), Some(stop)) = (rest, stop)
                    && !stop.islands.is_empty()
                {
                    stop.islands.push(rest);
                }
            }
        }
        stops
    }

    fn stop(
        &mut self,
        visit: usize,
        stop: &Stop,
        layer: &PrintLayer<'_>,
        prepared: &Prepared,
        filament: FilamentId,
        has_picture: &mut bool,
    ) -> Result<(), SliceError> {
        let input = self.input;
        let scene = Scene { input, prepared, layer: layer.tools, part: stop.part, copy: stop.copy, filament };
        let object = scene.part().object as usize;
        if stop.first {
            for (i, skirt) in input.skirts.iter().enumerate() {
                if skirt.copies.contains(&(object, stop.copy)) {
                    self.skirt(i, layer, prepared, filament)?;
                }
            }
            if layer.is_first {
                self.brims((object, stop.copy), layer, prepared, filament)?;
            }
        }
        let label = self.labels[object] + stop.copy as u32;
        self.writer.begin_object(label);
        let load = prepared.load(visit, stop.part, stop.copy);
        if stop.first {
            self.support(&scene, load)?;
        }
        let order: Vec<usize> = match stop.islands.is_empty() {
            true => self.islands_from_here(&scene, load),
            false => stop.islands.clone(),
        };
        for island in order {
            self.island(&scene, &load.islands[island], layer, has_picture)?;
        }
        self.writer.end_object(label);
        Ok(())
    }

    /// All islands of a copy, beginning at the nearest.
    fn islands_from_here(&self, scene: &Scene<'_>, load: &Load) -> Vec<usize> {
        let centers = load.islands.iter().map(|l| center(scene.input, scene.part(), l));
        let (with, without): (Vec<_>, Vec<_>) = centers.enumerate().partition(|(_, c)| c.is_some());
        let points: Vec<Point> = with.iter().filter_map(|(_, c)| *c).collect();
        let shift = scene.input.objects[scene.part().object as usize].copies[scene.copy].shift;
        let from = self.writer.nozzle.position().map(|p| p + Vector::new(-shift.x, -shift.y));
        let order = order_points(&points, from);
        order.into_iter().map(|i| with[i].0).chain(without.into_iter().map(|(i, _)| i)).collect()
    }

    fn support(&mut self, scene: &Scene<'_>, load: &Load) -> Result<(), SliceError> {
        let Some(toolpaths) = scene.toolpaths(Source::Support).filter(|_| !load.support.is_empty()) else {
            return Ok(());
        };
        let (ironing, lines): (Vec<&Unit>, _) =
            load.support.iter().partition(|unit| is_ironing(toolpaths, unit));
        for units in [lines, ironing] {
            self.at_heights(scene, &units, |printer, units| {
                let site = |unit: &Unit| scene.site(Source::Support, RegionId(0), unit.share);
                printer.writer.lines_by_distance(|source| scene.holder(source), units, site)
            })?;
        }
        Ok(())
    }

    // Orca: GCode.cpp::GCode::process_layer
    fn island(
        &mut self,
        scene: &Scene<'_>,
        load: &IslandLoad,
        layer: &PrintLayer<'_>,
        has_picture: &mut bool,
    ) -> Result<(), SliceError> {
        self.walls(scene, load, layer, WallPass::BeforeInfill)?;
        let moves_bed = self.input.config.output.printer_structure == PrinterStructure::I3;
        if !*has_picture && moves_bed && !load.fills.is_empty() {
            self.take_picture(layer, scene.prepared)?;
            *has_picture = true;
        }
        self.fills(scene, load, false)?;
        self.walls(scene, load, layer, WallPass::Hanging)?;
        self.walls(scene, load, layer, WallPass::AfterInfill)?;
        self.fills(scene, load, true)
    }

    // Orca: GCode.cpp::GCode::extrude_perimeters
    fn walls(
        &mut self,
        scene: &Scene<'_>,
        load: &IslandLoad,
        layer: &PrintLayer<'_>,
        pass: WallPass,
    ) -> Result<(), SliceError> {
        let Some(toolpaths) = scene.toolpaths(Source::Walls) else { return Ok(()) };
        let object = &self.input.objects[scene.part().object as usize].context;
        let region_of = |unit: &Unit| scene.region_of(unit);
        let units: Vec<&Unit> = load
            .walls
            .iter()
            .filter(|unit| {
                // On the bed, walls always go first, as they hold on better.
                let infill_first = !layer.is_first && object.region(region_of(unit)).infill.is_infill_first;
                infill_first == (pass == WallPass::AfterInfill)
            })
            .collect();
        self.at_heights(scene, &units, |printer, units| {
            let mut walls: Option<(RegionId, Neighbours<'_>)> = None;
            for unit in units {
                let region = region_of(unit);
                if walls.as_ref().is_none_or(|(of, _)| *of != region) {
                    let same = units.iter().filter(|u| region_of(u) == region);
                    let chains =
                        same.flat_map(|u| u.groups.clone()).flat_map(|g| toolpaths.group_at(g).chains());
                    walls = Some((region, Neighbours::new(chains.collect())));
                }
                let walls = walls.as_ref().map(|(_, walls)| walls);
                let site = scene.site(Source::Walls, region, unit.share);
                for chain in unit.groups.clone().flat_map(|g| toolpaths.group_at(g).chain_range()) {
                    let waits = toolpaths.chain_at(chain).info().after_infill;
                    if pass != WallPass::AfterInfill && waits != (pass == WallPass::Hanging) {
                        continue;
                    }
                    printer.writer.chain(toolpaths, chain, false, Source::Walls, walls, &site)?;
                }
            }
            Ok(())
        })
    }

    // Orca: GCode.cpp::GCode::extrude_infill
    fn fills(&mut self, scene: &Scene<'_>, load: &IslandLoad, ironing: bool) -> Result<(), SliceError> {
        let mut units: Vec<&Unit> =
            load.fills.iter().filter(|unit| is_ironing(scene.holder(unit.source), unit) == ironing).collect();
        units.sort_by_key(|unit| scene.region_of(unit));
        for units in units.chunk_by(|a, b| scene.region_of(a) == scene.region_of(b)) {
            self.at_heights(scene, units, |printer, units| {
                let site = |unit: &Unit| scene.site(unit.source, scene.region_of(unit), unit.share);
                printer.writer.lines_by_distance(|source| scene.holder(source), units, site)
            })?;
        }
        Ok(())
    }

    /// Prints units, each at the height that its share of the layer has.
    fn at_heights(
        &mut self,
        scene: &Scene<'_>,
        units: &[&Unit],
        mut print: impl FnMut(&mut Self, &[&Unit]) -> Result<(), SliceError>,
    ) -> Result<(), SliceError> {
        let top = self.writer.nozzle.layer_z();
        for units in units.chunk_by(|a, b| a.share == b.share) {
            let below = units[0].share.map_or(0.0, |[_, to]| (1.0 - f64::from(to)) * scene.layer.height);
            let z = top - mm_to_units(below);
            if z != self.writer.nozzle.layer_z() {
                self.writer.nozzle.set_layer_z(z);
            }
            print(self, units)?;
        }
        self.writer.nozzle.set_layer_z(top);
        Ok(())
    }

    /// What lines around the objects are printed with.
    fn plate_site<'s>(&self, layer: &PrintLayer<'_>, prepared: &'s Prepared, filament: FilamentId) -> Site<'s>
    where
        'a: 's,
    {
        let object = layer.tools.parts.first().map_or(0, |p| p.object as usize);
        let settings = settings(self.input, object, 0, filament);
        Site {
            settings: Settings { first_layer: layer.is_first, layer: layer.below, ..settings },
            prepared,
            shift: Vector::new(0, 0),
            object: None,
            layer: None,
            is_support: false,
            share: None,
        }
    }

    // Orca: GCode.cpp::GCode::generate_skirt
    fn skirt(
        &mut self,
        index: usize,
        layer: &PrintLayer<'_>,
        prepared: &Prepared,
        filament: FilamentId,
    ) -> Result<(), SliceError> {
        let print = &self.input.config.skirt;
        let Skirt { loops, .. } = &self.input.skirts[index];
        let (count, last) = self.skirts[index];
        let z = layer.tools.z;
        let is_high = print.draft_shield == DraftShield::Enabled;
        let is_wanted = match layer.is_first {
            true => count == 0,
            false => {
                count > 0
                    && last < z - rslicer_geometry::EPSILON_MM
                    && (i64::from(count) < i64::from(print.skirt_height) || is_high)
            }
        };
        if !layer.tools.skirt || !is_wanted || loops.is_empty() {
            return Ok(());
        }
        self.skirts[index] = (count + 1, z);
        let site = self.plate_site(layer, prepared, filament);
        let speed = Some(site.settings.object.support.support_speed.at(site.settings.tool));
        let skipped =
            if !layer.is_first && print.single_loop_draft_shield { loops.chain_count() - 1 } else { 0 };
        let mut buf = ChainBuf::default();
        for (i, chain) in loops.chains().enumerate().skip(skipped) {
            buf.clear();
            for path in chain.paths() {
                let mut style = path.style();
                let flow = Flow::new(f64::from(style.width), z - last, site.settings.nozzle_diameter);
                let flow = flow.map_err(|error| failed(None, format!("skirt: {error}")))?;
                (style.height, style.flow) = ((z - last) as f32, flow.area() as f32);
                if !buf.push_path(&style, path.points(), path.widths(), None) {
                    return Err(failed(None, "skirt: a loop has a gap"));
                }
            }
            buf.set_info(chain.info());
            let start =
                (layer.is_first && i == 0).then(|| start_towards(chain.points(), print.skirt_start_angle));
            let plan = RingPlan { supported: true, speed, start, ..RingPlan::default() };
            self.writer.ring(&mut buf, &plan, &site)?;
        }
        self.writer.goes_straight = layer.is_first;
        Ok(())
    }

    // Orca: GCode.cpp::GCode::generate_object_brim
    fn brims(
        &mut self,
        copy: (usize, usize),
        layer: &PrintLayer<'_>,
        prepared: &Prepared,
        filament: FilamentId,
    ) -> Result<(), SliceError> {
        for (i, brim) in self.input.brims.iter().enumerate() {
            let is_mine = brim.filament.is_none_or(|f| f == filament);
            if self.brims_done[i] || !is_mine || !brim.copies.contains(&copy) {
                continue;
            }
            self.brims_done[i] = true;
            let site = self.plate_site(layer, prepared, filament);
            let speed = Some(site.settings.object.support.support_speed.at(site.settings.tool));
            let mut buf = ChainBuf::default();
            for chain in brim.loops.chains() {
                buf.load(chain);
                if chain.is_closed() {
                    self.writer.ring(
                        &mut buf,
                        &RingPlan { supported: true, speed, ..RingPlan::default() },
                        &site,
                    )?;
                } else {
                    self.writer.line(&buf, speed, true, &site)?;
                }
            }
            self.writer.goes_straight = true;
        }
        Ok(())
    }
}

/// Middle of an island, relative to the object.
fn center(input: &Input, part: &Part, load: &IslandLoad) -> Option<Point> {
    let islands = input.objects[part.object as usize].layers.islands.as_ref()?.get(part.layer?)?;
    islands.areas().get(load.island?.index())?.contour().centroid()
}

/// Rounds coordinates, so that small changes from layer to layer do not change the tour.
fn to_whole_mm(p: Point) -> Point {
    let round = |v: i32| ((f64::from(v) / UNITS_PER_MM).round() * UNITS_PER_MM) as i32;
    Point::new(round(p.x), round(p.y))
}

/// Joins islands of the same copy that follow each other.
fn join_stops(nodes: &[Node], order: &[usize]) -> Vec<Stop> {
    let mut stops: Vec<Stop> = vec![];
    for &i in order {
        let Node { part, copy, island, .. } = nodes[i];
        match stops.last_mut().filter(|s| (s.part, s.copy) == (part, copy)) {
            Some(stop) => stop.islands.extend(island),
            None => {
                let first = !stops.iter().any(|s| (s.part, s.copy) == (part, copy));
                stops.push(Stop { part, copy, islands: island.into_iter().collect(), first });
            }
        }
    }
    stops
}
