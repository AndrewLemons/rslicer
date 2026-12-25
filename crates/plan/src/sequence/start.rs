//! What comes before the first layer, between objects and after the last layer.

use rslicer_config::PrintConfig;
use rslicer_config::enums::{BedTemperatureFormula, GcodeFlavor, LiftType, PowerLossRecovery};
use rslicer_gcode::variables::{MachineEnd, PrintVariables};
use rslicer_gcode::{Cmd, Fan, Feature, Heater, Line, LineFlags, ObjectLabel, emit};
use rslicer_geometry::glam::DVec2;
use rslicer_geometry::{
    AreaOps, MultiPolygon, Point, ROUND, Rect, UNITS_PER_MM, Vector, convex_hull, mm_to_units,
};
use rslicer_print::{FilamentId, Flow, LayerId, SliceError, StrokeWidth, Toolpaths, coverage};

use super::Input;
use super::filaments::{bed_temperatures, flushing, last_tool, sets_temperature};
use super::layers::Printer;
use super::schedule::PrintLayer;
use super::tower::wait_place;
use crate::tower::shared_area;
use crate::travel::Purpose;

/// Lists in templates have at least as many items as printers can have extruders.
// Orca: libslic3r.h::MAXIMUM_EXTRUDER_NUMBER
const MAX_EXTRUDERS: usize = 64;
/// A print lower than this many mm and larger than this many mm² tends to warp, so the chamber should stay warm.
const FLAT_HEIGHT: f64 = 0.3;
const FLAT_AREA: f64 = 40_000.0;

/// What touches the bed.
struct Footprint {
    /// mm
    hull: Vec<DVec2>,
    bounds: [DVec2; 2],
    /// Middle of the objects alone.
    center: DVec2,
    /// mm²
    area: f64,
}

impl Footprint {
    // Orca: Print.cpp::Print::finalize_first_layer_convex_hull
    fn new(input: &Input) -> Self {
        let (mut points, mut bounds, mut area) = (vec![], Rect::EMPTY, 0.0);
        let mut add = |areas: &MultiPolygon, shift: Vector| {
            points.extend(areas.iter().flat_map(|a| a.contour().iter()).map(|&p| p + shift));
            areas.bounds().translated(shift)
        };
        let mm2 = rslicer_geometry::MM_PER_UNIT * rslicer_geometry::MM_PER_UNIT;
        for object in &input.objects {
            let layers = &object.layers;
            let support = layers.support.as_ref().and_then(|s| s.first());
            let support = support.filter(|s| s.print_z - s.height < rslicer_geometry::EPSILON_MM);
            let islands = layers.islands.as_ref().and_then(|i| i.get(LayerId::FIRST));
            let islands = islands.filter(|_| object.context.is_on_bed(LayerId::FIRST));
            for copy in &object.copies {
                for areas in islands.map(|i| i.areas()).into_iter().chain(support.map(|s| &s.islands)) {
                    if !areas.is_empty() {
                        bounds = bounds.union(add(areas, copy.shift));
                        area += areas.area() * mm2;
                    }
                }
            }
        }
        let cover = |toolpaths: &Toolpaths| {
            coverage(toolpaths.paths().flat_map(|p| p.strokes(StrokeWidth::Spacing).collect::<Vec<_>>()))
        };
        for brim in &input.brims {
            let covered = cover(&brim.loops);
            area += covered.area() * mm2;
            add(&covered, Vector::new(0, 0));
        }
        points.extend(input.tower.iter().flat_map(|t| t.shape.footprint.iter().copied()));
        // Skirts count with their outermost line.
        for outer in input.skirts.iter().filter_map(|s| s.loops.paths().next()) {
            let covered = coverage(outer.strokes(StrokeWidth::Spacing));
            points.extend(covered.points());
        }
        let mut hull = convex_hull(points.iter().copied());
        let skirt = &input.config.skirt;
        if skirt.skirt_height > 0 && input.skirts.is_empty() {
            // Room for a skirt without loops. Probing the bed a little beyond the print does no harm.
            let around = hull.offset_with(skirt.skirt_distance * UNITS_PER_MM, ROUND);
            hull = convex_hull(around.points().iter().copied());
        }
        let all = if points.is_empty() { Rect::new(Point::ZERO, Point::ZERO) } else { hull.bounds() };
        let center = if bounds == Rect::EMPTY { DVec2::ZERO } else { bounds.center().to_mm() };
        Self {
            hull: hull.iter().map(|p| p.to_mm()).collect(),
            bounds: [all.min.to_mm(), all.max.to_mm()],
            center,
            area,
        }
    }
}

/// Everything about the print that templates can use.
// Orca: GCode.cpp::GCode::_do_export
pub(super) fn variables(input: &Input, layers: &[PrintLayer<'_>]) -> PrintVariables {
    let print = &*input.config;
    let (t, bed, plan) = (&print.temperature, &print.bed, &*input.plan);
    let count = input.tools.filament_count();
    let bambu = print.output.printer_model.starts_with("Bambu Lab");
    let used = &plan.filaments;
    let is_support = |f: &FilamentId| print.filament.filament_is_support.at(f.index());
    let initial = plan.first_filament().unwrap_or_default();
    let mut order = plan.visits().map(|v| v.filament);
    let plain = order.find(|f| !is_support(f)).unwrap_or(initial);
    let hotend = |f: FilamentId| if bambu { -1 } else { i32::from(input.tools.tool(f).0) };
    let firsts = |keep: &dyn Fn(&FilamentId) -> bool| -> Vec<i32> {
        let by_tool: Vec<i32> = (0..input.tools.nozzles().len())
            .map(|tool| {
                let mut visits = plan.visits().map(|v| v.filament);
                visits
                    .find(|f| input.tools.tool(*f).index() == tool && keep(f))
                    .map_or(-1, |f| i32::from(f.0))
            })
            .collect();
        // Firmware may number extruders in another way.
        let mut physical = vec![0; by_tool.len()];
        for (tool, &first) in by_tool.iter().enumerate() {
            let to = usize::try_from(print.extruders.physical_extruder_map.at(tool)).ok();
            if let Some(slot) = to.and_then(|to| physical.get_mut(to)) {
                *slot = first;
            }
        }
        physical
    };
    let first_tools = firsts(&|_| true);
    let plain_tools = firsts(&|f| !is_support(f));
    let mut is_extruder_used = vec![false; MAX_EXTRUDERS.max(count)];
    used.iter().for_each(|f| is_extruder_used[f.index()] = true);

    let footprint = Footprint::new(input);
    let [min, max] = footprint.bounds;
    let area = &bed.printable_area;
    let (bed_min, bed_max) = match area.first() {
        Some(&first) => area.iter().fold((first, first), |(a, b), p| (a.min(*p), b.max(*p))),
        None => (DVec2::ZERO, DVec2::ZERO),
    };
    let margin = bed.adaptive_bed_mesh_margin;
    let (mesh_min, mesh_max) = (bed.bed_mesh_min.max(min - margin), bed.bed_mesh_max.min(max + margin));
    let probes = ((mesh_max - mesh_min) / bed.bed_mesh_probe_distance.max(DVec2::ONE)).ceil();
    let mut probes = [probes.x, probes.y].map(|n| (n as i32 + 1).max(3));
    let mesh = if probes[0] * probes[1] <= 6 { "lagrange" } else { "bicubic" };
    if mesh == "bicubic" && print.output.gcode_flavor == GcodeFlavor::Klipper {
        // Klipper interpolates between four points on each axis.
        probes = probes.map(|n| n.max(4));
    }

    let top = |object: &super::Object| object.context.plan.layers().last().map_or(0.0, |l| l.print_z);
    let max_z = input.objects.iter().map(top).fold(0.0, f64::max);
    let first_layer: Vec<FilamentId> = layers.first().map_or(vec![], |l| l.tools.filaments().collect());
    let [bed_first, bed_other] = bed_temperatures(input);
    let list = |list: &rslicer_config::List<i32>| list.as_slice().to_vec();
    let highest =
        |list: &rslicer_config::List<i32>| used.iter().map(|f| list.at(f.index())).max().unwrap_or(0);
    let (flush_volumetric_speeds, flush_temperatures) = flushing(input);
    let (pull, filaments) = (&print.retraction, || 0..input.tools.filament_count());
    let fan = &print.cooling;
    let head_zone = {
        let zone: Vec<Point> = bed.head_wrap_detect_zone.iter().map(|&p| Point::from_mm(p)).collect();
        let objects =
            input.objects.iter().flat_map(|o| o.copies.iter().map(|c| o.context.bounds.translated(c.shift)));
        zone.len() >= 3 && objects.into_iter().any(|b| b.intersects(Rect::from_points(zone.iter().copied())))
    };
    let nozzles = &plan.nozzles;
    PrintVariables {
        num_objects: input.objects.len() as i32,
        num_instances: input.objects.iter().map(|o| o.copies.len()).sum::<usize>() as i32,
        num_extruders: input.tools.nozzles().len() as i32,
        num_filaments: count as i32,
        total_layer_count: layers.len() as i32,
        total_toolchanges: plan.stats.changes as i32,
        has_wipe_tower: input.tower.is_some(),
        wipe_tower_center: (input.tower.as_deref())
            .map(|tower| wait_place(tower, &shared_area(&input.config)))
            .unwrap_or_default(),
        has_single_extruder_multi_material_priming: (input.tower.as_ref())
            .is_some_and(|tower| !tower.priming.is_empty()),
        is_extruder_used,
        initial_tool: i32::from(initial.0),
        initial_no_support_tool: i32::from(plain.0),
        initial_no_support_hotend: hotend(plain),
        initial_nozzle_id: plan
            .nozzle_of
            .get(initial.index())
            .filter(|_| bambu)
            .map_or(i32::from(input.tools.tool(initial).0), |n| i32::from(*n)),
        first_tools,
        first_non_support_hotend: plain_tools
            .iter()
            .map(|&f| FilamentId::from_config(f + 1).map_or(-1, hotend))
            .collect(),
        first_non_support_tools: plain_tools,
        nozzle_diameter_at_nozzle_id: nozzles
            .iter()
            .map(|n| input.tools.nozzles().get(n.tool.index()).map_or(0.0, |n| n.diameter))
            .collect(),
        nozzle_volume_types: nozzles
            .iter()
            .map(|n| rslicer_config::ConfigEnum::name(n.volume).to_owned())
            .collect(),
        curr_bed_type: rslicer_config::ConfigEnum::name(bed.curr_bed_type).to_owned(),
        bed_temperature: list(bed_other),
        bed_temperature_initial_layer: list(bed_first),
        bed_temperature_initial_layer_single: bed_temperature(input, bed_first, &first_layer, initial),
        first_layer_temperature: list(&t.nozzle_temperature_initial_layer),
        temperature: list(&t.nozzle_temperature),
        chamber_temperature: list(&t.chamber_temperature),
        chamber_minimal_temperature: list(&t.chamber_minimal_temperature),
        overall_chamber_temperature: highest(&t.chamber_temperature),
        min_vitrification_temperature: used
            .iter()
            .map(|f| t.temperature_vitrification.at(f.index()))
            .min()
            .unwrap_or(i32::MAX),
        hold_chamber_temp_for_flat_print: max_z > 0.0 && max_z < FLAT_HEIGHT && footprint.area > FLAT_AREA,
        is_all_bbl_filament: used
            .iter()
            .all(|f| &*print.filament.filament_vendor.at(f.index()) == "Bambu Lab"),
        has_tpu_in_first_layer: first_layer
            .iter()
            .any(|f| &*print.filament.filament_type.at(f.index()) == "TPU"),
        max_additional_fan: highest(&fan.additional_cooling_fan_speed),
        during_print_exhaust_fan_speed_num: fan
            .during_print_exhaust_fan_speed
            .iter()
            .map(|&v| (f64::from(v) / 100.0 * 255.0) as i32)
            .collect(),
        retract_length: print.retraction.retraction_length.as_slice().to_vec(),
        outer_wall_volumetric_speed: outer_wall_flow(input, plain),
        flush_volumetric_speeds,
        flush_temperatures,
        long_retractions_when_cut: filaments().map(|f| pull.long_retractions_when_cut.at(f)).collect(),
        retraction_distances_when_cut: filaments()
            .map(|f| pull.retraction_distances_when_cut.at(f))
            .collect(),
        long_retractions_when_ec: filaments().map(|f| pull.long_retractions_when_ec.at(f)).collect(),
        retraction_distances_when_ec: filaments().map(|f| pull.retraction_distances_when_ec.at(f)).collect(),
        first_layer_height: print.first_layer.initial_layer_print_height,
        max_print_height: bed.printable_height as i32,
        max_print_z: max_z.ceil() as i32,
        print_bed_min: bed_min,
        print_bed_max: bed_max,
        print_bed_size: bed_max - bed_min,
        first_layer_print_convex_hull: footprint.hull,
        first_layer_print_min: min,
        first_layer_print_max: max,
        first_layer_print_size: max - min,
        first_layer_center_no_wipe_tower: footprint.center,
        in_head_wrap_detect_zone: head_zone,
        adaptive_bed_mesh_min: mesh_min,
        adaptive_bed_mesh_max: mesh_max,
        bed_mesh_probe_count: probes.to_vec(),
        bed_mesh_algo: mesh.to_owned(),
        imex_mode: if print.imex.is_imex { PRIMARY.to_owned() } else { String::new() },
        imex_mode_index: primary_mode(print).map_or(0, |(index, _)| index as i32),
        imex_mode_gcode: primary_mode(print).map(|(_, gcode)| gcode.to_owned()).unwrap_or_default(),
        ..input.variables.clone()
    }
}

/// The mode of printers with several toolheads in which they do not copy each other.
const PRIMARY: &str = "primary";

/// The number of that mode and the G-code that switches to it, which matters if the last print used another one.
// Orca: IMEXHelpers.cpp::find_imex_mode
fn primary_mode(print: &PrintConfig) -> Option<(usize, &str)> {
    let imex = Some(&print.imex).filter(|imex| imex.is_imex)?;
    let index = imex.imex_mode_names.iter().position(|name| **name == *PRIMARY)?;
    Some((index, imex.imex_mode_gcodes.get(index).map_or("", |gcode| gcode)))
}

/// mm³/s for outer walls with the settings of the first object.
// Orca: GCode.cpp::DoExport::get_outer_wall_volumetric_speed
fn outer_wall_flow(input: &Input, filament: FilamentId) -> f64 {
    let Some(context) = input.objects.first().map(|o| &o.context) else { return 0.0 };
    let (region, nozzle) = (&context.regions[0].config, input.tools.nozzle(filament).diameter);
    let width = match region.walls.outer_wall_line_width.over(nozzle) {
        0.0 => context.config.slicing.line_width.over(nozzle),
        width => width,
    };
    let width = if width == 0.0 { nozzle } else { width };
    let area = Flow::new(width, context.config.slicing.layer_height, nozzle).map_or(0.0, |f| f.area());
    let speed = region.speed.outer_wall_speed.at(input.tools.tool(filament).index());
    (speed * area).min(input.config.filament.filament_max_volumetric_speed.at(filament.index()))
}

fn bed_temperature(
    input: &Input,
    list: &rslicer_config::List<i32>,
    used: &[FilamentId],
    first: FilamentId,
) -> i32 {
    match input.config.temperature.bed_temperature_formula {
        BedTemperatureFormula::HighestTemperature => {
            used.iter().map(|f| list.at(f.index())).max().unwrap_or(0).max(0)
        }
        BedTemperatureFormula::FirstFilament => list.at(first.index()),
    }
}

impl Printer<'_> {
    fn custom_line(&mut self) {
        let line = Line { feature: Feature::Custom, width: 0.0, height: 0.0, flags: LineFlags::NONE };
        self.writer.nozzle.push(Cmd::Line(line));
        self.writer.forget_role();
    }

    fn heat_bed(&mut self, first_layer: &PrintLayer<'_>, filament: FilamentId, text: &str, wait: bool) {
        let used: Vec<FilamentId> = first_layer.tools.filaments().collect();
        let celsius = bed_temperature(self.input, bed_temperatures(self.input)[0], &used, filament);
        if sets_temperature(text, 140, 190) {
            self.bed = Some(celsius);
        } else {
            self.set_bed(celsius, wait);
        }
    }

    // Orca: GCodeWriter.cpp::GCodeWriter::set_bed_temperature
    fn set_bed(&mut self, celsius: i32, wait: bool) {
        if self.bed.replace(celsius) == Some(celsius) && !wait {
            return;
        }
        let (heater, tool) = (Heater::Bed, Cmd::CURRENT_TOOL);
        self.writer.nozzle.push(Cmd::Temperature { heater, tool, celsius: celsius as f32, wait });
    }

    // Orca: GCode.cpp::GCode::_print_first_layer_extruder_temperatures
    fn heat_nozzles(&mut self, first: FilamentId, text: &str, wait: bool) {
        let sets = sets_temperature(text, 104, 109)
            || self.input.config.output.gcode_flavor == GcodeFlavor::RepRapFirmware
                && text.lines().any(|l| l.trim_start().starts_with("G10 ") && l.contains('S'));
        if sets {
            self.heated.insert(self.input.tools.tool(first).0);
            return;
        }
        let t = &self.input.config.temperature;
        let single = self.input.config.filament_change.single_extruder_multi_material;
        for &filament in &self.input.plan.filaments {
            if single && filament != first {
                continue;
            }
            let mut celsius = t.nozzle_temperature_initial_layer.at(filament.index());
            if self.prevents_ooze() && filament != first {
                celsius = match t.idle_temperature.at(filament.index()) {
                    0 => celsius + t.standby_temperature_delta,
                    idle => idle,
                };
            }
            if celsius > 0 {
                self.set_temperature(filament, celsius, wait);
            }
        }
    }

    /// Sets the temperatures for the rest of the print.
    // Orca: GCode.cpp::GCode::process_layer
    pub fn leave_first_layer(&mut self) {
        let input = self.input;
        let t = &input.config.temperature;
        let one_by_one = input.config.filament_change.single_extruder_multi_material || self.prevents_ooze();
        for &filament in &input.plan.filaments {
            if one_by_one && filament.index() != self.writer.filament() {
                continue;
            }
            let celsius = t.nozzle_temperature.at(filament.index());
            if celsius > 0 && celsius != t.nozzle_temperature_initial_layer.at(filament.index()) {
                self.set_temperature(filament, celsius, false);
            }
        }
        let first = input.plan.first_filament().unwrap_or_default();
        let on_bed: Vec<_> = input.plan.on_bed().collect();
        let celsius = bed_temperature(input, bed_temperatures(input)[1], &on_bed, first);
        // Macros of Klipper can heat to anything.
        let is_klipper = input.config.output.gcode_flavor == GcodeFlavor::Klipper;
        if is_klipper || self.writer.nozzle.state().bed != celsius as f32 {
            self.set_bed(celsius, false);
        }
    }

    /// The fan that cleans the air, at the highest speed that a filament asks for. `done` is after the print.
    fn filter_air(&mut self, done: bool) {
        let fan = &self.input.config.cooling;
        let (on, speeds) = match done {
            false => (&fan.activate_air_filtration_during_print, &fan.during_print_exhaust_fan_speed),
            true => (&fan.activate_air_filtration_on_completion, &fan.complete_print_exhaust_fan_speed),
        };
        let used = self.input.plan.filaments.iter().map(|f| f.index());
        let wanted = used.filter(|&f| fan.activate_air_filtration.at(f) && on.at(f)).map(|f| speeds.at(f));
        if let Some(speed) = wanted.max().filter(|_| fan.support_air_filtration) {
            self.writer.nozzle.push(Cmd::Fan(Fan::Exhaust, speed as f32));
        }
    }

    /// Highest temperature that the filaments want for the chamber, if they and the printer control it.
    fn chamber_temperature(&self) -> Option<i32> {
        let t = &self.input.config.temperature;
        let used = || self.input.plan.filaments.iter().map(|f| f.index());
        let controls =
            t.support_chamber_temp_control && used().any(|f| t.activate_chamber_temp_control.at(f));
        used().map(|f| t.chamber_temperature.at(f)).max().filter(|&c| controls && c > 0)
    }

    fn set_chamber(&mut self, celsius: i32, wait: bool) {
        let (heater, tool) = (Heater::Chamber, Cmd::CURRENT_TOOL);
        self.writer.nozzle.push(Cmd::Temperature { heater, tool, celsius: celsius as f32, wait });
    }

    /// Gets the machine ready to print.
    // Orca: GCode.cpp::GCode::_do_export
    pub fn start(&mut self, first_layer: &PrintLayer<'_>, labels: &[ObjectLabel]) -> Result<(), SliceError> {
        let input = self.input;
        let print = &*input.config;
        let filaments: Vec<usize> = input.plan.filaments.iter().map(|f| f.index()).collect();
        let first = input.plan.first_filament().unwrap_or_default();
        for text in [emit::object_definitions(print, labels), emit::machine_limits(print, &filaments)] {
            self.writer.nozzle.custom(&text);
        }
        let variables = self.filament_variables(first);
        self.writer.templates.set_filament(&variables);
        if print.cooling.auxiliary_fan && print.cooling.close_fan_the_first_x_layers.at(first.index()) != 0 {
            self.writer.nozzle.push(Cmd::Fan(Fan::Part, 0.0));
            self.writer.nozzle.push(Cmd::Fan(Fan::Auxiliary, 0.0));
        }
        let templates = &print.templates;
        self.writer.nozzle.set_filament(first.index());
        let text = self.writer.render("machine_start_gcode", &templates.machine_start_gcode, &())?;
        if print.output.gcode_flavor != GcodeFlavor::Klipper {
            self.heat_bed(first_layer, first, &text, true);
            self.heat_nozzles(first, &text, false);
        }
        self.custom_line();
        let chamber = self.chamber_temperature().filter(|_| !sets_temperature(&text, 141, 191));
        if let Some(celsius) = chamber {
            self.set_chamber(celsius, true);
        }
        if let Some((_, gcode)) = primary_mode(print).filter(|(_, gcode)| !gcode.is_empty()) {
            let text = self.writer.render("imex_mode_gcode", gcode, &())?;
            self.writer.nozzle.custom(&text);
        }
        self.writer.nozzle.custom(&text);
        if print.temperature.enable_pre_heating {
            self.writer.nozzle.custom("; MACHINE_START_GCODE_END");
        }
        self.writer.nozzle.lose_position();
        self.loaded = last_tool(&text)
            .map(|t| FilamentId(t as u16))
            .filter(|f| f.index() < input.tools.filament_count());

        if self.bambu {
            let is_support = |f: FilamentId| print.filament.filament_is_support.at(f.index());
            let mut order = input.plan.visits().map(|v| v.filament);
            let plain = order.find(|f| !is_support(*f)).unwrap_or(first);
            self.writer.nozzle.set_filament(plain.index());
            let event = self.switch_event(plain);
            let source = templates.filament_start_gcode.at(plain.index());
            self.writer.custom("filament_start_gcode", &source, &event)?;
            self.writer.nozzle.layer_mut().push_text(&format!(";VT{}", first.0));
            self.set_pressure_advance(plain);
            self.heat_nozzles(first, &text, true);
        }
        self.filter_air(false);
        self.writer.nozzle.custom(&emit::preamble(print));
        self.writer.nozzle.start_at(mm_to_units(print.first_layer.z_offset));
        if !self.bambu || self.writer.nozzle.filament() != Some(first.index()) {
            self.writer.nozzle.unload();
            match input.tower.as_deref().filter(|t| !t.priming.is_empty()) {
                Some(tower) => self.prime(tower, first_layer.tools.z)?,
                None => self.change_filament(first, None, 0.0, None, None)?,
            }
        }
        if self.bambu {
            self.writer.nozzle.layer_mut().push_text("M981 S1 P20000 ;open spaghetti detector");
        }
        Ok(())
    }

    /// Goes over the finished objects to the next one, which starts on the bed again.
    // Orca: GCode.cpp::GCode::_do_export
    pub fn next_object(&mut self, index: usize, first_layer: &PrintLayer<'_>) -> Result<(), SliceError> {
        let input = self.input;
        let print = &*input.config;
        let Some(visit) = first_layer.tools.visits.first() else { return Ok(()) };
        let filament = visit.filament;
        if print.output.enable_power_loss_recovery == PowerLossRecovery::Enable && self.left_first_layer {
            self.power_loss_recovery(PowerLossRecovery::Disable);
        }
        self.left_first_layer = false;
        let settings = self.settings_of(Some(first_layer));
        if self.writer.nozzle.filament() == Some(filament.index()) {
            let kind = self.writer.nozzle.motion().lift_kind;
            self.writer.retract(&settings, Purpose::Travel, kind, false, None);
        } else {
            self.writer.write_labels();
            if let Some((object, copy)) = first_layer.only.filter(|_| self.names_flushes()) {
                let mut here = vec![input.objects[object].copies[copy].label.number];
                if first_layer.tools.visits.len() == 1 {
                    here.extend(&self.ahead);
                }
                self.writer.flushed_for = Some(self.set_of(&here));
            }
            let z = print.first_layer.initial_layer_print_height;
            self.change_filament(filament, visit.change.as_ref(), z, None, None)?;
        }
        let above = self.writer.nozzle.safe_z().max(self.writer.nozzle.state().z);
        self.writer.write_labels();
        self.writer.nozzle.go_to_z(above);
        let (object, copy) = first_layer.only.unwrap_or_default();
        let to = Point::ZERO + input.objects[object].copies[copy].shift;
        self.writer.nozzle.enter_layer(above, true);
        self.writer.nozzle.travel(&[to], Some(above));
        self.writer.goes_straight = true;

        self.writer.templates.set_object(index as i32);
        let source = &print.templates.printing_by_object_gcode;
        let text = self.writer.render("printing_by_object_gcode", source, &())?;
        self.heat_bed(first_layer, filament, &text, false);
        self.heat_nozzles(filament, &text, false);
        self.writer.nozzle.custom(&text);
        Ok(())
    }

    /// Ends the print.
    // Orca: GCode.cpp::GCode::_do_export
    pub fn finish(&mut self) -> Result<(), SliceError> {
        let input = self.input;
        let print = &*input.config;
        if self.left_first_layer && print.output.enable_power_loss_recovery == PowerLossRecovery::Enable {
            self.power_loss_recovery(PowerLossRecovery::Disable);
        }
        let is_out = self.unload_at_tower();
        let settings = self.settings_of(None);
        let kind = match self.writer.nozzle.motion().lift_kind {
            LiftType::Auto => LiftType::Normal,
            kind => kind,
        };
        if is_out {
            self.writer.lift(kind);
        } else {
            self.writer.retract(&settings, Purpose::Travel, kind, false, None);
        }
        self.writer.write_labels();
        self.writer.nozzle.push(Cmd::Fan(Fan::Part, 0.0));
        if print.cooling.auxiliary_fan {
            self.writer.nozzle.push(Cmd::Fan(Fan::Auxiliary, 0.0));
        }
        if self.bambu {
            self.writer.nozzle.layer_mut().push_text("M981 S0 P20000 ; close spaghetti detector");
        }
        self.custom_line();
        if print.temperature.enable_pre_heating {
            // The time of what follows does not count, such as minutes of cleaning the air.
            self.writer.nozzle.custom("; MACHINE_END_GCODE_START");
        }

        let templates = &print.templates;
        let current = FilamentId::from_index(self.writer.filament());
        let ended: Vec<FilamentId> = match print.filament_change.single_extruder_multi_material {
            true => vec![current],
            false => (0..input.tools.filament_count()).map(FilamentId::from_index).collect(),
        };
        for filament in ended {
            let variables = self.filament_variables(filament);
            let mut event = self.switch_event(filament);
            event.current_filament_id = Some(variables.current_filament_id);
            event.current_extruder_id = Some(variables.current_extruder_id);
            event.current_nozzle_id = Some(variables.current_nozzle_id);
            self.writer.custom(
                "filament_end_gcode",
                &templates.filament_end_gcode.at(filament.index()),
                &event,
            )?;
        }
        let last = self.switch_event(current);
        let event = MachineEnd {
            layer_num: last.layer_num,
            layer_z: last.layer_z,
            max_layer_z: last.max_layer_z,
            filament_extruder_id: last.filament_extruder_id,
        };
        self.writer.custom("machine_end_gcode", &templates.machine_end_gcode, &event)?;
        self.writer.nozzle.custom(emit::postamble(print));
        tracing::debug!(bytes = self.writer.nozzle.custom_size(), "custom G-code");
        if self.chamber_temperature().is_some() {
            self.set_chamber(0, false);
        }
        self.filter_air(true);
        Ok(())
    }
}
