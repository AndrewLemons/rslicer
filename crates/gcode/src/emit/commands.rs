//! How each firmware spells its commands.

use std::fmt::Write;

use rslicer_compat::{fixed, gcode, general, general_with};
use rslicer_config::enums::{GcodeFlavor as F, InputShaper, PowerLossRecovery};
use rslicer_config::{ConfigEnum, List, PrintConfig};

use crate::interpreter::{extruder_of, is_bambu};
use crate::{Cmd, Fan, Heater, Limit, ObjectLabel};

/// Writes commands other than moves.
pub(super) struct Commands {
    pub flavor: F,
    pub bambu: bool,
    pub absolute_e: bool,
    /// `gcode_comments`: explain each command.
    comments: bool,
    /// The file chooses tools, as there is more than one or the filament is changed by hand.
    has_tools: bool,
    has_extruders: bool,
    /// Temperatures name the tool they are for.
    heats_tools: bool,
    manual_change: bool,
    /// The chamber is heated with the help of the auxiliary fan.
    auxiliary_fan: bool,
    /// The lowest speed at which the part fan turns, in percent.
    min_fan: f32,
    /// Klipper's cruise ratio in percent, if it is set along with the acceleration.
    decel_factor: Option<f64>,
    /// Jerk in Z and E, which Bambu printers forget otherwise.
    jerk_ze: [f64; 2],
    /// By filament.
    extruders: Vec<usize>,
}

/// Index of a limit in normal mode, for an extruder.
fn limit(list: &List<f64>, extruder: usize) -> f64 {
    // Each extruder has a value for normal and one for silent mode.
    if list.len() > 2 * extruder { list.at(2 * extruder) } else { list.at(0) }
}

impl Commands {
    pub fn new(config: &PrintConfig) -> Self {
        let filaments = config.filament.filament_diameter.len().max(1);
        let change = &config.filament_change;
        let bambu = is_bambu(config);
        let has_tools = filaments > 1 || change.manual_filament_change;
        Self {
            flavor: config.output.gcode_flavor,
            bambu,
            absolute_e: !config.output.use_relative_e_distances,
            comments: config.output.gcode_comments,
            has_tools,
            has_extruders: config.extruders.nozzle_diameter.len() > 1,
            heats_tools: has_tools && !change.single_extruder_multi_material,
            manual_change: change.manual_filament_change,
            auxiliary_fan: config.cooling.auxiliary_fan,
            min_fan: config.cooling.part_cooling_fan_min_pwm.max(0) as f32,
            decel_factor: config
                .travel
                .accel_to_decel_enable
                .then_some(config.travel.accel_to_decel_factor.0),
            jerk_ze: [&config.limits.machine_max_jerk_z, &config.limits.machine_max_jerk_e]
                .map(|l| limit(l, 0)),
            extruders: (0..filaments).map(|f| extruder_of(config, f)).collect(),
        }
    }

    fn end(&self, out: &mut String, comment: &str) {
        if self.comments {
            out.push_str(" ; ");
            out.push_str(comment);
        }
        out.push('\n');
    }

    /// Whether the extruder's coordinate starts over after a command, for absolute extrusion.
    pub fn resets_e(&self, cmd: Cmd) -> bool {
        match cmd {
            Cmd::Mark(crate::Mark::ResetE) => true,
            Cmd::Tool(_) => self.has_tools,
            // A skipped object leaves the coordinate where it was.
            Cmd::Object { start, .. } => !start,
            _ => false,
        }
    }

    // Orca: GCodeWriter.cpp::GCodeWriter::reset_e
    pub fn reset_e(&self, out: &mut String) {
        if self.absolute_e && !matches!(self.flavor, F::Mach3 | F::MakerWare | F::Sailfish) {
            out.push_str("G92 E0");
            self.end(out, "reset extrusion distance");
        }
    }

    // Orca: GCodeWriter.cpp::GCodeWriter::toolchange
    pub fn tool(&self, tool: u16, out: &mut String) {
        if !self.has_tools {
            return;
        }
        let _ = match (self.manual_change, self.bambu, self.flavor) {
            (true, ..) => write!(out, "; MANUAL_TOOL_CHANGE T{tool}"),
            // The nozzle is left to the printer. Prints that care use a template.
            (_, true, _) if self.has_extruders => write!(out, "M1020 S{tool} H-1"),
            (_, _, F::MakerWare) => write!(out, "M135 T{tool}"),
            (_, _, F::Sailfish) => write!(out, "M108 T{tool}"),
            _ => write!(out, "T{tool}"),
        };
        self.end(out, "change extruder");
    }

    // Orca: GCodeWriter.cpp::GCodeWriter::set_acceleration_internal
    pub fn acceleration(&self, print: f32, travel: f32, out: &mut String) {
        let (separate, prefixes) = match self.flavor {
            F::Repetier => (true, ["M201", "M202"]),
            F::RepRapFirmware | F::Marlin2 => (true, ["M204 P", "M204 T"]),
            _ => (false, ["M204 S", ""]),
        };
        if !separate {
            let _ = write!(out, "{}{}", prefixes[0], gcode(print.max(travel).into(), 0));
            return self.end(out, "adjust acceleration");
        }
        for (value, prefix) in [(print, prefixes[0]), (travel, prefixes[1])] {
            if value <= 0.0 {
                continue;
            }
            let value = gcode(value.into(), 0);
            let _ = match self.flavor {
                F::Repetier => write!(out, "{prefix} X{value} Y{value}"),
                _ => write!(out, "{prefix}{value}"),
            };
            self.end(out, "adjust acceleration");
        }
    }

    // Orca: GCodeWriter.cpp::GCodeWriter::set_accel_and_jerk
    pub fn velocity_limit(&self, acceleration: Option<f32>, corner: Option<f32>, out: &mut String) {
        out.push_str("SET_VELOCITY_LIMIT");
        if let Some(a) = acceleration {
            let _ = write!(out, " ACCEL={}", gcode(a.into(), 0));
            if let Some(factor) = self.decel_factor {
                let decel = general(f64::from(a) * factor * 0.01);
                let _ = write!(
                    out,
                    " ACCEL_TO_DECEL={decel} MINIMUM_CRUISE_RATIO={}",
                    general(1.0 - factor * 0.01)
                );
            }
        }
        if let Some(v) = corner {
            let _ = write!(out, " SQUARE_CORNER_VELOCITY={}", general(v.into()));
        }
        self.end(out, "adjust VELOCITY_LIMIT(accel/jerk)");
    }

    // Orca: GCodeWriter.cpp::GCodeWriter::set_jerk_xy
    pub fn jerk(&self, x: f32, y: f32, out: &mut String) {
        let _ = match self.flavor {
            F::Repetier => write!(out, "M207 X{}", general(x.min(y).into())),
            _ => write!(out, "M205 X{} Y{}", general(x.into()), general(y.into())),
        };
        if self.bambu {
            let [z, e] = self.jerk_ze.map(|v| general_with(v, 2));
            let _ = write!(out, " Z{z} E{e}");
        }
        self.end(out, "adjust jerk");
    }

    pub fn limit(&self, limit: Limit, value: f32, out: &mut String) {
        use Limit as L;
        let klipper = self.flavor == F::Klipper;
        let rrf = self.flavor == F::RepRapFirmware;
        let per_minute = if rrf { 60.0 } else { 1.0 };
        let speed = general(f64::from(value) * per_minute);
        let plain = general(value.into());
        let _ = match limit {
            L::MaxSpeedX if klipper => write!(out, "SET_VELOCITY_LIMIT VELOCITY={plain}"),
            // The limit for X holds for both.
            L::MaxSpeedY if klipper => return,
            L::CruiseRatio if klipper => write!(out, "SET_VELOCITY_LIMIT MINIMUM_CRUISE_RATIO={plain}"),
            L::AccelToDecel if klipper => write!(out, "SET_VELOCITY_LIMIT ACCEL_TO_DECEL={plain}"),
            _ if klipper => return,
            L::MaxSpeedX => write!(out, "M203 X{speed}"),
            L::MaxSpeedY => write!(out, "M203 Y{speed}"),
            L::MaxSpeedZ => write!(out, "M203 Z{speed}"),
            L::MaxSpeedE => write!(out, "M203 E{speed}"),
            L::MaxAccelerationX => write!(out, "M201 X{plain}"),
            L::MaxAccelerationY => write!(out, "M201 Y{plain}"),
            L::MaxAccelerationZ => write!(out, "M201 Z{plain}"),
            L::MaxAccelerationE => write!(out, "M201 E{plain}"),
            // Bambu printers get these along with X and Y.
            L::JerkZ | L::JerkE if self.bambu => return,
            L::JerkZ if rrf => write!(out, "M566 Z{speed}"),
            L::JerkE if rrf => write!(out, "M566 E{speed}"),
            L::JerkZ => write!(out, "M205 Z{plain}"),
            L::JerkE => write!(out, "M205 E{plain}"),
            L::MinExtrudeSpeed => write!(out, "M205 S{plain}"),
            L::MinTravelSpeed => write!(out, "M205 T{plain}"),
            L::JunctionDeviation => write!(out, "M205 J{}", fixed(value.into(), 3)),
            L::CruiseRatio | L::AccelToDecel => return,
        };
        self.end(out, "adjust limit");
    }

    // Orca: GCodeWriter.cpp::GCodeWriter::set_pressure_advance
    pub fn pressure_advance(&self, value: f32, tool: u16, out: &mut String) {
        const NOTE: &str = "; Override pressure advance value\n";
        let k = general_with(value.into(), 4);
        let _ = match self.flavor {
            _ if self.bambu => write!(out, "M900 K{k} L1000 M10 {NOTE}"),
            F::Klipper => write!(out, "SET_PRESSURE_ADVANCE ADVANCE={k}{NOTE}"),
            F::RepRapFirmware => {
                let drive = self.extruders.get(usize::from(tool)).copied().unwrap_or(0);
                write!(out, "M572 D{drive} S{k}{NOTE}")
            }
            F::Repetier => write!(out, "M233 X{k} Y{k} {NOTE}"),
            _ => write!(out, "M900 K{k}{NOTE}"),
        };
    }

    // Orca: GCodeWriter.cpp::GCodeWriter::set_fan
    pub fn fan(&self, fan: Fan, percent: f32, out: &mut String) {
        // Rounded down, after making up for percentages that were divided and are a hair too small.
        let level = |full: f64, percent: f32| (full * f64::from(percent) * 0.01 + 1e-4) as u32;
        let _ = match fan {
            Fan::Part if percent <= 0.0 => {
                out.push_str(if matches!(self.flavor, F::MakerWare | F::Sailfish) {
                    "M127"
                } else {
                    "M106 S0"
                });
                return self.end(out, "disable fan");
            }
            Fan::Part => {
                let level = level(255.5, percent.max(self.min_fan)).min(255);
                let _ = match self.flavor {
                    F::MakerWare | F::Sailfish => write!(out, "M126"),
                    F::Mach3 | F::Machinekit => write!(out, "M106 P{level}"),
                    _ => write!(out, "M106 S{level}"),
                };
                return self.end(out, "enable fan");
            }
            Fan::Auxiliary => write!(out, "M106 P2 S{}", level(255.0, percent)),
            Fan::Exhaust => write!(out, "M106 P3 S{}", level(255.0, percent)),
        };
        let name = if fan == Fan::Auxiliary { "additional" } else { "exhaust" };
        self.end(out, &format!("{} {name} fan", if percent > 0.0 { "enable" } else { "disable" }));
    }

    pub fn temperature(&self, heater: Heater, tool: u16, celsius: f32, wait: bool, out: &mut String) {
        let celsius = gcode(celsius.into(), 0);
        // Orca: GCodeWriter.cpp::GCodeWriter::set_bed_temperature, set_chamber_temperature
        let _ = match (heater, wait) {
            (Heater::Nozzle, _) => return self.nozzle(tool, &celsius.to_string(), wait, out),
            (Heater::Bed, false) => writeln!(out, "M140 S{celsius} ; set bed temperature"),
            (Heater::Bed, true) => {
                writeln!(out, "M190 S{celsius} ; set bed temperature and wait for it to be reached")
            }
            (Heater::Chamber, false) => writeln!(out, "M141 S{celsius};set chamber_temperature"),
            (Heater::Chamber, true) => {
                let [on, off] = if self.auxiliary_fan { ["M106 P2 S255\n", "M106 P2 S0\n"] } else { [""; 2] };
                let note = "set chamber_temperature and wait for it to be reached";
                write!(out, "{on}M191 S{celsius} ;{note}\n{off}")
            }
        };
    }

    // Orca: GCodeWriter.cpp::GCodeWriter::set_temperature
    fn nozzle(&self, tool: u16, celsius: &str, wait: bool, out: &mut String) {
        const SET: &str = " ; set nozzle temperature";
        if wait && matches!(self.flavor, F::MakerWare | F::Sailfish) {
            return;
        }
        let rrf = self.flavor == F::RepRapFirmware;
        let waits_itself = wait && !matches!(self.flavor, F::Teacup | F::RepRapFirmware);
        out.push_str(if rrf {
            "G10 "
        } else if waits_itself {
            "M109 "
        } else {
            "M104 "
        });
        out.push(if matches!(self.flavor, F::Mach3 | F::Machinekit) { 'P' } else { 'S' });
        out.push_str(celsius);
        if tool != Cmd::CURRENT_TOOL && self.heats_tools {
            let _ = write!(out, " {}{tool}", if rrf { 'P' } else { 'T' });
        }
        out.push_str(SET);
        if waits_itself {
            out.push_str(" and wait for it to be reached");
        }
        out.push('\n');
        if wait && !waits_itself {
            out.push_str("M116 ; wait for temperature to be reached\n");
        }
    }

    // Orca: GCodeWriter.cpp::GCodeWriter::_retract
    pub fn firmware_retract(&self, on: bool, out: &mut String) {
        out.push_str(match (self.flavor == F::Machinekit, on) {
            (false, true) => "G10 ; retract\n",
            (false, false) => "G11 ; unretract\n",
            (true, true) => "G22 ; retract\n",
            (true, false) => "G23 ; unretract\n",
        });
    }
}

/// Tells the firmware which objects there are, so that it can skip some. Goes to the very start of the print. Bambu
/// printers find them elsewhere.
// Orca: GCode.cpp::GCode::set_object_info
pub fn object_definitions(config: &PrintConfig, objects: &[ObjectLabel]) -> String {
    let mut out = String::new();
    if !config.output.exclude_object || is_bambu(config) {
        return out;
    }
    let n = |v: f64| general_with(v, 6);
    for o in objects.iter().filter(|o| !o.name.is_empty()) {
        let (name, number) = (&o.name, o.number);
        let _ = match config.output.gcode_flavor {
            F::Klipper => {
                let _ = write!(
                    out,
                    "EXCLUDE_OBJECT_DEFINE NAME={name} CENTER={},{} POLYGON=[",
                    n(o.center.x),
                    n(o.center.y)
                );
                for (i, p) in o.outline.iter().chain(o.outline.first()).enumerate() {
                    let _ = write!(out, "{}[{},{}]", if i > 0 { "," } else { "" }, n(p.x), n(p.y));
                }
                writeln!(out, "]")
            }
            F::MarlinLegacy | F::Marlin2 => writeln!(out, "M486 S{number}\nM486 A{name}\nM486 S-1"),
            F::RepRapFirmware => writeln!(out, "M486 S{number} A\"{name}\"\nM486 S-1"),
            _ => Ok(()),
        };
    }
    out
}

/// Sets the limits of the machine to those of the settings, with input shaping and recovery from power loss. Goes
/// before the start G-code. `filaments` are those in use.
// Orca: GCode.cpp::GCode::print_machine_envelope
pub fn machine_limits(config: &PrintConfig, filaments: &[usize]) -> String {
    let mut out = String::new();
    let flavor = config.output.gcode_flavor;
    let l = &config.limits;
    if l.emit_machine_limits_to_gcode && matches!(flavor, F::MarlinLegacy | F::Marlin2 | F::RepRapFirmware) {
        let rrf = flavor == F::RepRapFirmware;
        let max = |list: &List<f64>| {
            let used = filaments.iter().map(|&f| limit(list, extruder_of(config, f)));
            used.reduce(f64::max).unwrap_or_else(|| limit(list, 0))
        };
        let whole = |list: &List<f64>| (max(list) + 0.5) as u64;
        let per_minute = if rrf { 60.0 } else { 1.0 };
        let speed = |list: &List<f64>| (max(list) * per_minute + 0.5) as u64;
        let jerk = |list: &List<f64>| fixed(max(list) * per_minute, 2);
        let _ = writeln!(
            out,
            "M201 X{} Y{} Z{} E{}",
            whole(&l.machine_max_acceleration_x),
            whole(&l.machine_max_acceleration_y),
            whole(&l.machine_max_acceleration_z),
            whole(&l.machine_max_acceleration_e)
        );
        let _ = writeln!(
            out,
            "M203 X{} Y{} Z{} E{}",
            speed(&l.machine_max_speed_x),
            speed(&l.machine_max_speed_y),
            speed(&l.machine_max_speed_z),
            speed(&l.machine_max_speed_e)
        );
        let print = whole(&l.machine_max_acceleration_extruding);
        let retract = whole(&l.machine_max_acceleration_retracting);
        let travel = whole(&l.machine_max_acceleration_travel);
        let _ = match flavor {
            F::RepRapFirmware => {
                writeln!(out, "M204 P{print} T{travel} ; sets acceleration (P, T), mm/sec^2")
            }
            F::Marlin2 => writeln!(
                out,
                "M204 P{print} R{retract} T{travel} ; sets acceleration (P, T) and retract acceleration (R), mm/sec^2"
            ),
            // The older firmware has no limit of its own for travel.
            _ => writeln!(out, "M204 P{print} R{retract} T{print}"),
        };
        let _ = writeln!(
            out,
            "{} X{} Y{} Z{} E{} ; sets the jerk limits, mm/{}",
            if rrf { "M566" } else { "M205" },
            jerk(&l.machine_max_jerk_x),
            jerk(&l.machine_max_jerk_y),
            jerk(&l.machine_max_jerk_z),
            jerk(&l.machine_max_jerk_e),
            if rrf { "min" } else { "sec" }
        );
        let deviation = max(&l.machine_max_junction_deviation);
        if flavor == F::Marlin2 && deviation > 0.0 {
            let _ = writeln!(out, "M205 J{}", fixed(deviation, 3));
        }
        if l.input_shaping_emit {
            input_shaping(config, &mut out);
        }
    }
    let recovery = match config.output.enable_power_loss_recovery {
        PowerLossRecovery::PrinterConfiguration => return out,
        PowerLossRecovery::Enable => 1,
        PowerLossRecovery::Disable => 0,
    };
    if is_bambu(config) {
        let _ = writeln!(out, "M1003 S{recovery}");
    } else if flavor == F::Marlin2 {
        let _ = writeln!(out, "M413 S{recovery}");
    }
    out
}

// Orca: GCodeWriter.cpp::GCodeWriter::set_input_shaping
fn input_shaping(config: &PrintConfig, out: &mut String) {
    let rrf = config.output.gcode_flavor == F::RepRapFirmware;
    if !rrf && config.output.gcode_flavor != F::Marlin2 {
        return;
    }
    let l = &config.limits;
    if l.input_shaping_type == InputShaper::Disable {
        let _ = writeln!(out, "M593 F0.00 {}0.000", if rrf { 'S' } else { 'D' });
        return;
    }
    let mut axes = vec![('X', l.input_shaping_freq_x, l.input_shaping_damp_x)];
    // RepRapFirmware shapes both axes alike.
    if !rrf {
        axes.push(('Y', l.input_shaping_freq_y, l.input_shaping_damp_y));
    }
    for (axis, frequency, damping) in axes {
        let mut args = String::new();
        if !rrf {
            let _ = write!(args, " {axis}");
        } else if !matches!(l.input_shaping_type, InputShaper::Default | InputShaper::Daa) {
            let _ = write!(args, " P\"{}\"", l.input_shaping_type.name());
        }
        if frequency > 0.0 {
            let _ = write!(args, " F{}", fixed(frequency, 2));
        }
        if damping > 0.0 {
            let _ = write!(args, " {}{}", if rrf { 'S' } else { 'D' }, fixed(damping, 3));
        }
        if !args.is_empty() {
            let _ = writeln!(out, "M593{args}");
        }
    }
}

/// Sets the modes that the rest of the file relies on. Goes after the start G-code, which may have changed them.
// Orca: GCodeWriter.cpp::GCodeWriter::preamble
pub fn preamble(config: &PrintConfig) -> String {
    let flavor = config.output.gcode_flavor;
    let mut out = String::new();
    if flavor != F::MakerWare {
        out.push_str("G90\nG21\n");
    }
    if matches!(flavor, F::Mach3 | F::MakerWare | F::Sailfish | F::Machinekit | F::NoExtrusion) {
        return out;
    }
    if config.output.use_relative_e_distances {
        out.push_str("M83 ; use relative distances for extrusion\n");
    } else {
        out.push_str("M82 ; use absolute distances for extrusion\n");
        Commands::new(config).reset_e(&mut out);
    }
    out
}

/// Ends the program. Goes after the end G-code.
pub fn postamble(config: &PrintConfig) -> &'static str {
    if config.output.gcode_flavor == F::Machinekit { "M2 ; end of program\n" } else { "" }
}
