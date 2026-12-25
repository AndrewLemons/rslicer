//! Turns one layer into text.

use std::fmt::Write;

use rslicer_compat::{general, push_gcode};
use rslicer_geometry::glam::DVec2;
use rslicer_geometry::{MM_PER_UNIT, Point};

use super::Emitter;
use super::progress::{Clock, Meter};
use crate::interpreter::is_bambu;
use crate::{Cmd, Feature, Layer, LayerTimes, Line, Mark, MoveKind, ObjectLabel, Section, State};
use rslicer_config::PrintConfig;
use rslicer_config::enums::GcodeFlavor;

/// What the text of a layer depends on besides the layer.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Before {
    /// Coordinate of the extruder, if it is absolute.
    pub e: f64,
    pub clock: Clock,
}

/// How objects are marked for the firmware.
pub(super) struct Labels {
    comments: bool,
    style: Option<Style>,
    /// Numbers of all objects in order, for Bambu printers.
    pub numbers: Vec<u32>,
}

#[derive(Clone, Copy)]
enum Style {
    Klipper,
    Marlin,
    Bambu,
}

/// Whether the printer can leave out single objects of `count`, so that nothing may depend on what is said between their
/// marks. With a single one, nothing else follows.
pub fn can_skip_objects(config: &PrintConfig, count: usize) -> bool {
    count > 1 && Labels::new(config, &[]).style.is_some()
}

impl Labels {
    pub fn new(config: &PrintConfig, objects: &[ObjectLabel]) -> Self {
        let style = if is_bambu(config) {
            Some(Style::Bambu)
        } else {
            match config.output.gcode_flavor {
                _ if !config.output.exclude_object => None,
                GcodeFlavor::Klipper => Some(Style::Klipper),
                GcodeFlavor::MarlinLegacy | GcodeFlavor::Marlin2 | GcodeFlavor::RepRapFirmware => {
                    Some(Style::Marlin)
                }
                _ => None,
            }
        };
        let mut numbers: Vec<u32> = objects.iter().map(|o| o.number).collect();
        numbers.sort_unstable();
        numbers.dedup();
        Self { comments: config.output.gcode_label_objects, style, numbers }
    }

    // Orca: GCode.cpp::GCode::process_layer, GCodeWriter.cpp::GCodeWriter::set_object_start_str
    fn write(&self, object: &ObjectLabel, start: bool, out: &mut String) {
        if self.comments && !object.comment.is_empty() {
            let stop = if start { "" } else { "stop " };
            let _ = writeln!(out, "; {stop}printing object {}", object.comment);
        }
        let ObjectLabel { name, number, .. } = object;
        let _ = match (self.style, start) {
            (Some(Style::Klipper), _) if name.is_empty() => Ok(()),
            (Some(Style::Klipper), true) => writeln!(out, "EXCLUDE_OBJECT_START NAME={name}"),
            (Some(Style::Klipper), false) => writeln!(out, "EXCLUDE_OBJECT_END NAME={name}"),
            (Some(Style::Marlin), true) => writeln!(out, "M486 S{number}"),
            (Some(Style::Marlin), false) => writeln!(out, "M486 S-1"),
            (Some(Style::Bambu), _) => match self.numbers.binary_search(number) {
                Ok(i) if i < 64 && start => {
                    let set = object_set([i].into_iter());
                    writeln!(out, "; start printing object, unique label id: {number}\nM624 {set}")
                }
                Ok(i) if i < 64 => {
                    writeln!(out, "; stop printing object, unique label id: {number}\nM625")
                }
                _ => Ok(()),
            },
            (None, _) => Ok(()),
        };
    }
}

/// Objects by their place among the numbers of all, up to 64, for `M624` of Bambu printers.
// Orca: GCode.cpp::_encode_label_ids_to_base64
pub fn object_set(places: impl Iterator<Item = usize>) -> String {
    use base64::Engine;
    let bits = places.filter(|i| *i < 64).fold(0u64, |bits, i| bits | 1 << i);
    base64::prelude::BASE64_STANDARD.encode(bits.to_le_bytes())
}

/// Line tags as far as they are written.
#[derive(Clone, Copy, Default)]
struct Tags {
    feature: Option<Feature>,
    width: f32,
    height: f32,
}

struct Writer<'a> {
    emitter: &'a Emitter<'a>,
    out: &'a mut String,
    state: State,
    offset: DVec2,
    e: f64,
    /// Rounding error of relative extrusion lengths so far.
    e_error: f64,
    /// Speed that the printer knows of.
    speed: f32,
    /// Whether it may be at another height.
    forgot_height: bool,
    tags: Tags,
    wiping: bool,
    /// Klipper sets acceleration and jerk with one command.
    acceleration: Option<f32>,
}

/// Appends the text of a layer. Each layer states its speed and line anew, so it can be read by itself. `starts` gets
/// the position in the text at which each op begins.
pub(super) fn write(
    emitter: &Emitter,
    layer: &Layer,
    times: Option<&LayerTimes>,
    before: Before,
    out: &mut String,
    mut starts: Option<&mut Vec<u32>>,
) {
    let mut w = Writer {
        emitter,
        offset: emitter.dialect.offset(layer.start.tool),
        state: layer.start.clone(),
        e: before.e,
        e_error: 0.0,
        speed: f32::NAN,
        forgot_height: false,
        tags: Tags::default(),
        wiping: false,
        acceleration: None,
        out,
    };
    let mut meter = times.map(|times| Meter::new(&emitter.progress, before.clock, times));
    // Fans are set between layers, as the first thing.
    let fans = layer.ops.iter().take_while(|op| matches!(op.cmd(), Cmd::Fan(..))).count();
    let mut effects = 0;
    for (i, &op) in layer.ops.iter().enumerate() {
        if i == fans && layer.section == Section::Layer {
            w.layer_tags(layer);
        }
        if let Some(starts) = &mut starts {
            starts.push(w.out.len() as u32);
        }
        let cmd = op.cmd();
        let is_effect = effects > 0;
        if is_effect {
            effects -= 1;
            w.effect(cmd);
        } else {
            if let Cmd::Raw { effects: n, .. } = cmd {
                effects = n;
            }
            w.write(layer, cmd);
        }
        w.state.apply(op);
        if let Some(meter) = &mut meter {
            meter.advance(i);
            let moved = matches!(cmd, Cmd::Move { .. } | Cmd::Filament { .. }) || is_effect;
            if moved && effects == 0 {
                meter.write(w.out);
            }
        }
    }
    if fans == layer.ops.len() && layer.section == Section::Layer {
        w.layer_tags(layer);
    }
    w.flush_acceleration();
    w.end_wipe();
}

impl Writer<'_> {
    fn number(&mut self, letter: char, v: f64, decimals: usize) {
        self.out.push(' ');
        self.out.push(letter);
        push_gcode(self.out, v, decimals);
    }

    fn layer_tags(&mut self, layer: &Layer) {
        let (z, height) = (general(layer.z), general(layer.height.into()));
        let _ = if self.emitter.commands.bambu {
            writeln!(self.out, "; CHANGE_LAYER\n; Z_HEIGHT: {z}\n; LAYER_HEIGHT: {height}")
        } else {
            writeln!(self.out, ";LAYER_CHANGE\n;Z:{z}\n;HEIGHT:{height}")
        };
        self.tags.height = layer.height;
    }

    /// Follows what raw text does.
    fn effect(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Feedrate(v) => self.speed = v,
            Cmd::Move { e, .. } | Cmd::Filament { e } => self.e += f64::from(e),
            Cmd::Tool(tool) => self.offset = self.emitter.dialect.offset(tool),
            Cmd::Mark(Mark::ResetE) => self.e = 0.0,
            _ => {}
        }
    }

    fn write(&mut self, layer: &Layer, cmd: Cmd) {
        // What a wipe consists of. Everything else ends it.
        let goes_on = matches!(
            cmd,
            Cmd::Move { kind: MoveKind::Wipe, .. } | Cmd::Arc { .. } | Cmd::Feedrate(_) | Cmd::Fan(..)
        );
        if !goes_on {
            self.end_wipe();
        }
        if !matches!(cmd, Cmd::Jerk { .. } | Cmd::Limit(..)) {
            self.flush_acceleration();
        }
        let commands = &self.emitter.commands;
        match cmd {
            Cmd::Move { kind, to, dz, e } => self.go(kind, to, dz, e),
            Cmd::Filament { e } => {
                self.out.push_str("G1");
                self.extrude(e, false);
                self.speed_word();
                self.out.push('\n');
            }
            Cmd::Line(line) => self.line_tags(line),
            Cmd::FirmwareRetract(on) => commands.firmware_retract(on, self.out),
            Cmd::Tool(tool) => {
                commands.tool(tool, self.out);
                self.offset = self.emitter.dialect.offset(tool);
            }
            Cmd::Acceleration { print, travel, .. } => {
                if commands.flavor == GcodeFlavor::Klipper {
                    self.acceleration = Some(print.max(travel)).filter(|a| *a > 0.0);
                } else {
                    commands.acceleration(print, travel, self.out);
                }
            }
            Cmd::Jerk { x, y } => {
                if commands.flavor == GcodeFlavor::Klipper {
                    commands.velocity_limit(self.acceleration.take(), Some(x.min(y)), self.out);
                } else {
                    commands.jerk(x, y, self.out);
                }
            }
            // The acceleration comes with a ratio of its own.
            Cmd::Limit(crate::Limit::CruiseRatio | crate::Limit::AccelToDecel, _)
                if self.acceleration.is_some() => {}
            Cmd::Limit(limit, value) => {
                self.flush_acceleration();
                commands.limit(limit, value, self.out);
            }
            Cmd::PressureAdvance(value) => commands.pressure_advance(value, self.state.tool, self.out),
            Cmd::Fan(fan, percent) => commands.fan(fan, percent, self.out),
            Cmd::Temperature { heater, tool, celsius, wait } => {
                commands.temperature(heater, tool, celsius, wait, self.out);
            }
            Cmd::Dwell(seconds) => {
                if seconds > 0.0 {
                    let _ = writeln!(self.out, "G4 P{}", (f64::from(seconds) * 1000.0).round());
                } else if commands.flavor == GcodeFlavor::Klipper {
                    self.out.push_str("M400\n");
                } else {
                    self.out.push_str("G4 S0\n");
                }
            }
            Cmd::FlowFactor(factor) => {
                let _ = writeln!(self.out, "M221 S{}", general(f64::from(factor) * 100.0));
            }
            Cmd::Object { id, start } => {
                if let Some(object) = self.emitter.objects.get(id as usize) {
                    self.emitter.labels.write(object, start, self.out);
                }
            }
            Cmd::Mark(mark) => self.mark(mark),
            Cmd::Raw { start, len, .. } => self.raw(layer.raw_text(start, len)),
            // Come with the next move, or are up to the printer.
            Cmd::Feedrate(_) | Cmd::Arc { .. } | Cmd::Purge(_) => {}
        }
        if commands.resets_e(cmd) {
            self.e = 0.0;
            if cmd != Cmd::Mark(Mark::ResetE) {
                commands.reset_e(self.out);
            }
        }
    }

    /// Goes to where the nozzle should be already.
    fn restate(&mut self, place: bool) {
        self.out.push_str("G1");
        if place {
            let at = self.state.pos.to_mm() - self.offset;
            self.number('X', at.x, self.emitter.decimals);
            self.number('Y', at.y, self.emitter.decimals);
        }
        if std::mem::take(&mut self.forgot_height) {
            self.number('Z', f64::from(self.state.z) * MM_PER_UNIT, self.emitter.decimals);
        }
        self.speed_word();
        self.out.push('\n');
    }

    fn raw(&mut self, text: &str) {
        if self.forgot_height {
            self.restate(false);
        }
        if text.contains('@') {
            let mut text = text.to_owned();
            for (tag, value) in &self.emitter.deferred {
                text = text.replace(tag, value);
            }
            self.out.push_str(&text);
        } else {
            self.out.push_str(text);
        }
        // The text may have line tags of its own.
        if text.contains("TYPE:") || text.contains("FEATURE:") || text.contains("WIDTH:") {
            self.tags = Tags::default();
        }
    }

    fn mark(&mut self, mark: Mark) {
        let bambu = self.emitter.commands.bambu;
        match mark {
            Mark::RestateSpeed => self.speed = f32::NAN,
            Mark::RestateHeight => self.forgot_height = true,
            Mark::RestatePlace => self.restate(true),
            _ => {}
        }
        if mark == Mark::ColorChange {
            let _ = writeln!(self.out, ";{}COLOR_CHANGE,T{}", if bambu { " " } else { "" }, self.state.tool);
            return;
        }
        self.out.push_str(match (mark, bambu) {
            (Mark::Pause, false) => ";PAUSE_PRINT\n",
            (Mark::Pause, true) => "; PAUSE_PRINTING\n",
            (Mark::CustomGcode, false) => ";CUSTOM_GCODE\n",
            (Mark::CustomGcode, true) => "; CUSTOM_GCODE\n",
            (Mark::FlushStart, _) => "; FLUSH_START\n",
            (Mark::FlushEnd, _) => "; FLUSH_END\n",
            (Mark::TowerStart, _) => "; WIPE_TOWER_START\n",
            (Mark::TowerEnd, _) => "; WIPE_TOWER_END\n",
            (Mark::Unload, _) => "M702 C\n",
            (Mark::ResetE, _) => "G92 E0\n",
            _ => "",
        });
    }

    fn line_tags(&mut self, line: Line) {
        let bambu = self.emitter.commands.bambu;
        let [feature, width, height] = if bambu {
            ["; FEATURE: ", "; LINE_WIDTH: ", "; LAYER_HEIGHT: "]
        } else {
            [";TYPE:", ";WIDTH:", ";HEIGHT:"]
        };
        if self.tags.feature != Some(line.feature) {
            self.tags.feature = Some(line.feature);
            let _ = writeln!(self.out, "{feature}{}", line.feature.name());
        }
        if line.feature == Feature::Custom {
            return;
        }
        for (name, new, old) in
            [(width, line.width, &mut self.tags.width), (height, line.height, &mut self.tags.height)]
        {
            if new > 0.0 && (new - *old).abs() > 1e-6 {
                *old = new;
                let _ = writeln!(self.out, "{name}{}", general(new.into()));
            }
        }
    }

    fn flush_acceleration(&mut self) {
        if let Some(a) = self.acceleration.take() {
            self.emitter.commands.velocity_limit(Some(a), None, self.out);
        }
    }

    fn end_wipe(&mut self) {
        if std::mem::take(&mut self.wiping) {
            self.out.push_str(if self.emitter.commands.bambu { "; WIPE_END\n" } else { ";WIPE_END\n" });
        }
    }

    /// Adds the length of filament. Rounding errors of lines are carried on to the next, as they would add up.
    fn extrude(&mut self, e: f32, carry: bool) {
        let decimals = self.emitter.e_decimals;
        let e = f64::from(e);
        self.e += e;
        if self.emitter.commands.absolute_e {
            self.number('E', self.e, decimals);
        } else if carry {
            let scale = 10f64.powi(decimals as i32);
            let wanted = e + self.e_error;
            let written = (wanted * scale).round() / scale;
            self.e_error = wanted - written;
            self.number('E', written, decimals);
        } else {
            self.number('E', e, decimals);
        }
    }

    fn speed_word(&mut self) {
        if self.state.feedrate != self.speed && self.state.feedrate > 0.0 {
            self.speed = self.state.feedrate;
            self.number('F', self.speed.into(), 3);
        }
    }

    // Orca: GCodeWriter.cpp::GCodeWriter::travel_to_xyz, extrude_to_xyz, extrude_arc_to_xy, _spiral_travel_to_z
    fn go(&mut self, kind: MoveKind, to: Point, dz: i32, e: f32) {
        let arc = self.state.arc_to(to);
        let is_flat = arc.is_some() || to != self.state.pos;
        if !is_flat && dz == 0 && e == 0.0 {
            return;
        }
        if kind != MoveKind::Travel {
            if kind == MoveKind::Extrude
                && self.tags.feature.is_none()
                && self.state.line.feature != Feature::Unknown
            {
                self.line_tags(self.state.line);
            }
            if kind == MoveKind::Wipe && !std::mem::replace(&mut self.wiping, true) {
                self.out.push_str(if self.emitter.commands.bambu {
                    "; WIPE_START\n"
                } else {
                    ";WIPE_START\n"
                });
            }
            // Lines are easier to read, and to change by other programs, with the speed of the path in front.
            if self.state.feedrate != self.speed && self.state.feedrate > 0.0 {
                self.out.push_str("G1");
                self.speed_word();
                self.out.push('\n');
            }
        }
        let is_travel = kind == MoveKind::Travel && arc.is_none() && is_flat;
        if self.forgot_height && !is_travel && dz == 0 {
            self.restate(false);
        }
        let names_height = std::mem::take(&mut self.forgot_height) || dz != 0;
        let decimals = self.emitter.decimals;
        let mut is_circle = false;
        match &arc {
            Some(arc) => {
                is_circle = to == self.state.pos;
                if dz != 0 {
                    self.out.push_str("G17\n");
                }
                self.out.push_str(if arc.is_ccw() { "G3" } else { "G2" });
            }
            None => self.out.push_str("G1"),
        }
        if is_flat && !is_circle {
            let at = to.to_mm() - self.offset;
            self.number('X', at.x, decimals);
            self.number('Y', at.y, decimals);
        }
        if names_height {
            self.number('Z', f64::from(self.state.z + dz) * MM_PER_UNIT, decimals);
        }
        if let Some(arc) = &arc {
            let center = arc.center.to_mm() - self.state.pos.to_mm();
            self.number('I', center.x, decimals);
            self.number('J', center.y, decimals);
            if is_circle && dz != 0 {
                self.out.push_str(" P1");
            }
        }
        if e != 0.0 {
            self.extrude(e, kind == MoveKind::Extrude);
        }
        self.speed_word();
        self.out.push('\n');
    }
}
