//! Changes of filament, with their templates and temperatures.

use rslicer_config::enums::{BedType, LiftType, PrimeVolumeMode};
use rslicer_config::{List, keys};
use rslicer_gcode::variables::{ChangeFilament, FilamentSwitch, FilamentVariables};
use rslicer_gcode::{Cmd, Heater, Mark};
use rslicer_geometry::glam::DVec2;
use rslicer_geometry::{EPSILON_MM, MM_PER_UNIT};
use rslicer_print::{FilamentId, SliceError};

use super::Input;
use super::layers::Printer;
use super::schedule::PrintLayer;
use super::tower::Turn;
use crate::tools::Change;
use crate::travel::Purpose;

/// The least that is flushed for a tower that only primes, unless nothing is, in mm³.
const MIN_FLUSH: f64 = 100.0;
/// Filament for one round of flushing, in mm³, and the most rounds that templates know.
const FLUSH_ROUND: f64 = 135.0;
const MAX_ROUNDS: usize = 4;
/// Cross-section in mm² of 1.75 mm filament, by which `filament_change.grab_length` is meant.
const GRABBED_AREA: f64 = 2.4;
/// Extruder speed in mm/min where none is known, and if there was no filament before.
const SLOW_FLUSH: i32 = 100;
const FIRST_FLUSH: i32 = 200;

/// `N` in lines such as `M104 S200` or `T1` that begin with `letter`: the number behind it.
fn commands(text: &str, letter: char) -> impl Iterator<Item = u32> + '_ {
    text.lines().filter_map(move |line| {
        let rest = line.trim_start().strip_prefix(letter)?;
        let digits = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
        rest[..digits].parse().ok()
    })
}

/// Whether G-code contains one of two `M` commands, which set a temperature with and without waiting.
// Orca: GCode.cpp::DoExport::custom_gcode_sets_temperature
pub(super) fn sets_temperature(text: &str, set: u32, wait: u32) -> bool {
    commands(text, 'M').any(|m| m == set || m == wait)
}

/// The filament that G-code switches to last.
pub(super) fn last_tool(text: &str) -> Option<u32> {
    commands(text, 'T').last()
}

/// Bed temperatures by filament for the plate in use, on the first layer and later.
pub(super) fn bed_temperatures(input: &Input) -> [&List<i32>; 2] {
    let temperature = &input.config.temperature;
    match input.config.bed.r#type {
        BedType::Supertack => [&temperature.first_layer_bed.supertack, &temperature.bed.supertack],
        BedType::Cool => [&temperature.first_layer_bed.cool, &temperature.bed.cool],
        BedType::TexturedCool => [&temperature.first_layer_bed.textured_cool, &temperature.bed.textured_cool],
        BedType::Engineering => [&temperature.first_layer_bed.engineering, &temperature.bed.engineering],
        BedType::Default | BedType::HighTemp => {
            [&temperature.first_layer_bed.high_temperature, &temperature.bed.high_temperature]
        }
        BedType::TexturedPei => [&temperature.first_layer_bed.textured_pei, &temperature.bed.textured_pei],
    }
}

/// Volumetric speeds and temperatures for flushing, by filament.
pub(super) fn flushing(input: &Input) -> (Vec<f64>, Vec<i32>) {
    let (print, filaments) = (&input.config, 0..input.tools.filament_count());
    let is_fast = print.project.prime_volume_mode == PrimeVolumeMode::Fast;
    let list = if is_fast { &print.flush.fast_temperature } else { &print.flush.temperature };
    let speed = |f| match print.flush.volumetric_speed.at(f) {
        0.0 => print.flow.max_volumetric_speed.at(f),
        v => v,
    };
    let temperature = |f| match list.at(f) {
        0 => print.temperature.max_nozzle.at(f),
        t => t,
    };
    (filaments.clone().map(speed).collect(), filaments.map(temperature).collect())
}

/// Three points on the way from the cutter to where filament is flushed that lead around all objects.
// Orca: GCode.cpp::get_path_of_change_filament
fn way_to_flush(input: &Input) -> [f64; 6] {
    let (points, area) = (&input.config.project.cutter_path, &input.config.bed.excluded_area);
    if points.len() != 2 || area.len() != 4 {
        return [54.0, 0.0, 54.0, 0.0, 54.0, 245.0];
    }
    let (start, end) = (points[0], points[1]);
    let cutter: DVec2 = area[2] + 2.0;
    let mut from_left = true;
    let mut taken: Vec<(f64, f64)> = vec![];
    for object in &input.objects {
        for copy in &object.copies {
            let bounds = object.context.bounds.translated(copy.shift);
            let (min, max) = (bounds.min.to_mm(), bounds.max.to_mm());
            from_left &= !(min.x < start.x && min.y < cutter.y);
            taken.push((min.x - 2.0, max.x + 2.0));
        }
    }
    taken.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut free = vec![];
    let mut from = 0.0;
    for (a, b) in taken {
        if a > from {
            free.push((from, a));
        }
        from = f64::max(from, b);
    }
    free.push((from, 255.0));
    let mut x: f64 = 255.0;
    for (a, b) in free {
        if a > end.x {
            if (end.x - x).abs() >= a - end.x {
                x = a;
            }
            break;
        }
        if b >= end.x {
            x = end.x;
            break;
        }
        if from_left || b >= start.x {
            x = b;
        }
    }
    if x < start.x { [start.x, cutter.y, x, cutter.y, x, end.y] } else { [x, 0.0, x, 0.0, x, end.y] }
}

impl Printer<'_> {
    /// The number by which templates know the nozzle of a filament: that of the printer's extruder, or `hotend`.
    fn hotend(&self, filament: FilamentId) -> i32 {
        // Bambu firmware takes a number for a request to use its filament switcher.
        if self.bambu { -1 } else { i32::from(self.input.tools.tool(filament).0) }
    }

    fn nozzle_id(&self, filament: FilamentId) -> i32 {
        let plan = &self.input.plan;
        let grouped = plan.nozzle_of.get(filament.index()).filter(|_| self.bambu).copied().map(i32::from);
        grouped.unwrap_or(i32::from(self.input.tools.tool(filament).0))
    }

    /// Whether two filaments print with different nozzles.
    pub fn has_other_nozzle(&self, a: Option<FilamentId>, b: FilamentId) -> bool {
        a.is_some_and(|a| self.nozzle_id(a) != self.nozzle_id(b))
    }

    /// Whether the print uses more than the first filament.
    pub fn has_changes(&self) -> bool {
        self.input.plan.filaments.last().is_some_and(|f| f.0 > 0)
    }

    pub fn filament_variables(&self, filament: FilamentId) -> FilamentVariables {
        let (r, f) = (&self.input.config.retraction, filament.index());
        FilamentVariables {
            current_filament_id: i32::from(filament.0),
            current_extruder_id: i32::from(self.input.tools.tool(filament).0),
            current_nozzle_id: self.nozzle_id(filament),
            current_hotend: self.hotend(filament),
            retraction_distance_when_cut: r.cut.length.at(f),
            long_retraction_when_cut: r.cut.enabled.at(f),
            retraction_distance_when_ec: r.extruder_change.length.at(f),
            long_retraction_when_ec: r.extruder_change.enabled.at(f),
        }
    }

    pub fn switch_event(&self, filament: FilamentId) -> FilamentSwitch {
        let z = f64::from(self.writer.nozzle.z()) * MM_PER_UNIT;
        FilamentSwitch {
            layer_num: self.writer.layer,
            layer_z: z - self.input.config.bed.z_offset,
            max_layer_z: self.writer.max_layer_z,
            filament_extruder_id: i32::from(filament.0),
            ..FilamentSwitch::default()
        }
    }

    pub fn set_temperature(&mut self, filament: FilamentId, celsius: i32, wait: bool) {
        self.heated.insert(self.input.tools.tool(filament).0);
        let (heater, tool) = (Heater::Nozzle, filament.0);
        self.writer.nozzle.push(Cmd::Temperature { heater, tool, celsius: celsius as f32, wait });
    }

    /// The printing temperature of a filament now.
    fn temperature(&self, filament: FilamentId) -> i32 {
        let first = self.input.config.temperature.first_layer_nozzle.at(filament.index());
        match self.input.config.temperature.nozzle.at(filament.index()) {
            other if self.writer.layer > 0 && !self.writer.is_first_layer && other != 0 => other,
            _ => first,
        }
    }

    /// Nozzles may cool while others print.
    pub fn prevents_ooze(&self) -> bool {
        self.input.config.ooze_prevention.enabled && !self.input.config.multi_material.single_extruder
    }

    /// Lets the nozzle of the filament in use cool until its next turn.
    // Orca: GCode.cpp::OozePrevention::pre_toolchange
    fn cool_down(&mut self, filament: FilamentId, z: f64) {
        let ooze_prevention = &self.input.config.ooze_prevention;
        let tool = self.input.tools.tool(filament);
        let mates = self.input.plan.filaments.iter().filter(|f| self.input.tools.tool(**f) == tool);
        let is_done = mates.map(|f| self.last_use[f.index()]).fold(0.0, f64::max) <= z + EPSILON_MM;
        let celsius = match self.input.config.temperature.idle_nozzle.at(filament.index()) {
            _ if is_done && self.input.plan.passes.len() == 1 => 0,
            0 if ooze_prevention.temperature_change == 0 => return,
            0 => self.temperature(filament) + ooze_prevention.temperature_change,
            idle => idle,
        };
        self.set_temperature(filament, celsius, false);
    }

    /// Switches to a filament. `z` is the height in mm at which it prints next, and `turn` says what the tower does
    /// around the change.
    // Orca: GCode.cpp::GCode::set_extruder
    pub fn change_filament(
        &mut self,
        filament: FilamentId,
        change: Option<&Change>,
        z: f64,
        layer: Option<&PrintLayer<'_>>,
        turn: Option<Turn<'_>>,
    ) -> Result<(), SliceError> {
        let input = self.input;
        // The tower has pulled the old filament out.
        let is_out = turn.is_some_and(|t| t.stop.swaps);
        let print = &*input.config;
        let gcode = &print.gcode;
        let f = filament.index();
        let old = self.writer.nozzle.filament().map(FilamentId::from_index);
        let mut switched = false;
        let flushed_for = self.writer.flushed_for.take().filter(|_| old.is_some());
        let changes = self.has_changes();
        if changes {
            self.changes += 1;
            let settings = self.settings_of(layer);
            if let Some(old) = old {
                let kind = self.writer.nozzle.motion().lift_kind;
                if is_out {
                    self.writer.lift(kind);
                } else {
                    if self.writer.is_in_object() {
                        self.writer.retract(&settings, Purpose::Travel, kind, false, None);
                        self.writer.write_labels();
                    }
                    self.writer.retract(&settings, Purpose::FilamentChange, kind, false, None);
                }
                self.writer.nozzle.set_wipe([]);
                if let Some(objects) = &flushed_for {
                    self.writer.write_labels();
                    self.writer.nozzle.layer_mut().push_text(&format!("M624 {objects}"));
                }
                let event = FilamentSwitch {
                    filament_extruder_id: i32::from(input.tools.tool(old).0),
                    ..self.switch_event(old)
                };
                self.writer.custom(
                    keys::GCODE_FILAMENT_END.id,
                    &gcode.filament_end.at(old.index()),
                    &event,
                )?;
                if self.prevents_ooze() {
                    self.cool_down(old, layer.map_or(0.0, |l| l.tools.z));
                }
                if is_out {
                    self.writer.nozzle.lift(LiftType::Spiral, true);
                } else {
                    self.writer.retract(&settings, Purpose::Travel, LiftType::Spiral, true, None);
                }
            }
            // The user puts in the first filament before the print starts.
            let by_hand = print.filament_change.manual && self.changes == 1;
            if !by_hand && !gcode.filament_change.is_empty() {
                let loaded = self.loaded.take();
                let old = old.or(loaded);
                let mut event = self.change_event(old, filament, change, z, turn);
                if let Some(turn) = turn {
                    self.describe_turn(turn, old, &mut event);
                }
                let text =
                    self.writer.render(keys::GCODE_FILAMENT_CHANGE.id, &gcode.filament_change, &event)?;
                self.writer.nozzle.custom(&text);
                self.writer.nozzle.push(Cmd::Mark(Mark::ResumeFan));
                switched = last_tool(&text) == Some(u32::from(filament.0));
            }
            if print.multi_material.single_extruder && !print.output.relative_extrusion {
                self.writer.nozzle.push(Cmd::Mark(Mark::ResetE));
            }
        }
        self.writer.nozzle.set_filament(f);
        // With a single filament the file never names it, and choosing it must not count as loading it.
        let has_choice = input.tools.filament_count() > 1 || print.filament_change.manual;
        if !switched && has_choice {
            self.writer.nozzle.push(Cmd::Tool(filament.0));
        }
        let writes_tool = changes || input.tools.filament_count() > 1 && !self.bambu;
        // Start G-code heats only the nozzle that begins.
        let is_cold = changes && self.bambu && !self.heated.contains(&input.tools.tool(filament).0);
        if is_cold {
            self.set_temperature(filament, self.temperature(filament), true);
        }
        // Firmware may change the temperature along with the tool.
        if !is_cold && writes_tool && print.multi_material.single_extruder && input.tower.is_none() {
            let temperature = &print.temperature;
            let list = match self.writer.layer <= 0 {
                true => &temperature.first_layer_nozzle,
                false => &temperature.nozzle,
            };
            self.set_temperature(filament, list.at(f), false);
        }
        let variables = self.filament_variables(filament);
        self.writer.templates.set_filament(&variables);
        let event = self.switch_event(filament);
        self.writer.custom(keys::GCODE_FILAMENT_START.id, &gcode.filament_start.at(f), &event)?;
        if flushed_for.is_some() && changes {
            self.writer.nozzle.layer_mut().push_text("M625");
        }
        if changes && self.prevents_ooze() && print.ooze_prevention.temperature_change != 0 {
            let celsius = self.temperature(filament);
            let waits_later = turn.is_some_and(|t| t.stop.wait.is_some());
            self.set_temperature(filament, celsius, !waits_later);
        }
        self.set_pressure_advance(filament);
        if changes {
            // Firmware of tool changers may have moved the nozzle.
            self.writer.nozzle.lose_position();
        }
        self.writer.forget_role();
        Ok(())
    }

    pub fn set_pressure_advance(&mut self, filament: FilamentId) {
        let pressure_advance = &self.input.config.pressure_advance;
        if pressure_advance.enabled.at(filament.index()) {
            let value = pressure_advance.value.at(filament.index());
            self.writer.nozzle.push(Cmd::PressureAdvance(value as f32));
        }
    }

    fn change_event(
        &self,
        old: Option<FilamentId>,
        new: FilamentId,
        change: Option<&Change>,
        z: f64,
        turn: Option<Turn<'_>>,
    ) -> ChangeFilament {
        let print = &*self.input.config;
        let (r, t, interface) = (&print.retraction, &print.temperature, &print.prime_tower.interface);
        let n = new.index();
        let tool = |f: FilamentId| self.input.tools.tool(f).index();
        let area = self.writer.nozzle.motion_of(n).cross_section;
        let speed = |f: usize| match (60.0 * print.flow.max_volumetric_speed.at(f) / area) as i32 {
            0 => SLOW_FLUSH,
            speed => speed,
        };
        let temperature = |f: usize| match self.writer.is_first_layer || z.abs() < EPSILON_MM {
            true => t.first_layer_nozzle.at(f),
            false => t.nozzle.at(f),
        };
        // The printer pulls some filament through anyway to see whether it is there.
        let grabbed = print.filament_change.grab_length.at(tool(new)) * GRABBED_AREA;
        // Orca: GCode.cpp::WipeTowerIntegration::append_tcr, GCode::set_extruder
        let volume = match change {
            Some(change) if turn.is_some() && self.primes_only() => {
                let volume = f64::from(change.rest) - grabbed;
                if volume < EPSILON_MM { 0.0 } else { volume.max(MIN_FLUSH) }
            }
            Some(change) => (f64::from(change.needed) - grabbed).max(0.0),
            None => 0.0,
        };
        let length = volume / area;
        let rounds = ((volume / FLUSH_ROUND).round() as usize).min(MAX_ROUNDS);
        let mut flush_lengths = [0.0; MAX_ROUNDS];
        flush_lengths[..rounds].fill(length / rounds.max(1) as f64);
        let variant = |f: Option<FilamentId>| {
            let list = &print.bookkeeping.printer_variants;
            f.and_then(|f| list.get(tool(f))).map_or(String::new(), |v| v.to_string())
        };
        let interface_temperature = match interface.temperature.at(n) {
            -1 => t.max_nozzle.at(n),
            t => t,
        };
        let at = self.writer.nozzle.last_position().to_mm();
        let of_old = |list: &List<f64>| old.map_or(0.0, |f| list.at(f.index()));
        ChangeFilament {
            layer_num: self.writer.layer,
            layer_z: z,
            max_layer_z: self.writer.max_layer_z,
            toolchange_count: self.changes,
            toolchange_z: z,
            previous_extruder: old.map_or(-1, |f| i32::from(f.0)),
            next_extruder: i32::from(new.0),
            next_nozzle_id: self.nozzle_id(new),
            next_hotend: self.hotend(new),
            old_extruder_variant: variant(old),
            new_extruder_variant: variant(Some(new)),
            old_retract_length: of_old(&r.length),
            new_retract_length: r.length.at(n),
            old_retract_length_toolchange: of_old(&r.tool_change.length),
            new_retract_length_toolchange: r.tool_change.length.at(n),
            new_extruder_retracted_length: self.writer.nozzle.pulled(n),
            old_filament_temp: old.map_or(0, |f| temperature(f.index())),
            new_filament_temp: temperature(n),
            old_filament_e_feedrate: old.map_or(FIRST_FLUSH, |f| speed(f.index())),
            new_filament_e_feedrate: speed(n),
            relative_e_axis: print.output.relative_extrusion,
            after_toolchange: [at.x, at.y, f64::from(self.writer.nozzle.z()) * MM_PER_UNIT],
            travel_points: way_to_flush(self.input),
            wipe_avoid_perimeter: false,
            wipe_avoid_pos_x: 110.0,
            first_flush_volume: length / 2.0,
            second_flush_volume: length / 2.0,
            flush_length: length,
            flush_lengths,
            fan_speed: 0.0,
            is_prime_tower_interface: false,
            filament_tower_interface_purge_volume: interface.purge_length.at(n),
            filament_tower_interface_print_temp: interface_temperature,
            filament_retract_length_nc: of_old(&print.retraction.hotend_change.length),
            filament_cooling_before_tower: vec![0.0; self.input.tools.filament_count()],
            deretraction_from_wipe_tower_generator: None,
            restore_layer_z_before_toolchange: None,
            wipe_tower_wait: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_commands_at_the_start_of_lines() {
        let text = "; M104 S200\nM1040 S1\n  M109 S210 T0\nT1 ; T2\n";
        assert!(sets_temperature(text, 104, 109));
        assert!(!sets_temperature(text, 140, 190));
        assert_eq!(last_tool(text), Some(1));
        assert_eq!(last_tool("TURN_ON\n"), None);
    }
}
