//! Commands that change settings of the printer itself. What comes of them depends on the printer, but that they are there can
//! be seen.

use rslicer_config::enums::GcodeFlavor;

use crate::words::{Words, klipper_param};

/// What a command changes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Effect {
    /// Where places are: offsets of the home, the probe, tools or the workpiece, and corrections of the height.
    Offset,
    /// How far motors turn for a distance, and which way.
    Axes,
    /// Nothing stops moves at the ends of the axes any more, or later.
    Limits,
    /// What numbers for temperatures mean.
    Units,
    /// How temperatures are measured, and what is too hot.
    Sensors,
    /// How heaters are controlled.
    Heaters,
    /// Extrusion with a nozzle that is too cold for it.
    Cold,
    /// How much is extruded for a length of filament.
    Flow,
    /// Far more than the file says itself.
    Flood,
    /// How fast it prints.
    Speed,
    /// The current of motors.
    Motors,
    /// Settings are stored for later prints, or loaded.
    Stored,
    /// How it is reached.
    Network,
    /// Another firmware.
    Firmware,
    /// Writes, deletes or runs files that are on the printer.
    Files,
}

impl Effect {
    /// The printer can run into something or overheat afterwards.
    pub const fn is_dangerous(self) -> bool {
        matches!(
            self,
            Self::Offset
                | Self::Axes
                | Self::Limits
                | Self::Units
                | Self::Sensors
                | Self::Flood
                | Self::Firmware
                | Self::Files
        )
    }
}

/// A command that changes something, without its arguments.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Change {
    pub code: &'static str,
    pub effect: Effect,
}

/// The name of a command and what follows it. `M206Z-1` has no space, and `m0206` is the same.
pub(crate) fn split(code: &str) -> (String, &str) {
    let bytes = code.as_bytes();
    let digits = |from: usize| bytes[from..].iter().take_while(|b| b.is_ascii_digit()).count();
    let count = if matches!(bytes, [b'G' | b'g' | b'M' | b'm', ..]) { digits(1) } else { 0 };
    if count == 0 {
        let end = bytes.iter().position(u8::is_ascii_whitespace).unwrap_or(bytes.len());
        return (code[..end].to_ascii_uppercase(), &code[end..]);
    }
    let mut end = 1 + count;
    let number = code[1..end].trim_start_matches('0');
    let mut name = String::from(bytes[0].to_ascii_uppercase() as char);
    name.push_str(if number.is_empty() { "0" } else { number });
    if bytes.get(end) == Some(&b'.') {
        let part = 1 + digits(end + 1);
        if part > 1 {
            name.push_str(&code[end..end + part]);
        }
        end += part;
    }
    (name, &code[end..])
}

/// What a command changes for good, if it is known for that. Asking for a value changes nothing.
pub(crate) fn change(name: &str, args: &str, flavor: GcodeFlavor) -> Option<Change> {
    use Effect::*;
    let args = args.split_once('*').map_or(args, |(args, _checksum)| args);
    let words = Words::parse(args);
    let is_reprap = flavor == GcodeFlavor::RepRapFirmware;
    let is_zero = |letter| words.get(letter) == Some(0.0);
    let is_set = |letters: &[u8]| letters.iter().any(|l| words.get(*l).is_some_and(|v| v != 0.0));
    let is_given = |key| {
        let value = klipper_param(args, key).and_then(rslicer_compat::parse_f64);
        value.is_some_and(|value| value != 0.0)
    };
    let has_args = !words.is_empty();
    let on_axis = words.has_any(b"XYZ");
    let (code, effect, is_there) = match name {
        "M206" => ("M206", Offset, has_args),
        "M851" => ("M851", Offset, has_args),
        "M428" => ("M428", Offset, true),
        "M218" => ("M218", Offset, on_axis),
        "M665" => ("M665", Offset, has_args),
        "M666" => ("M666", Offset, has_args),
        // The way back to the offsets of the factory, which are not those of this printer.
        "M502" => ("M502", Offset, true),
        "M290" => ("M290", Offset, is_set(b"XYZS")),
        "M421" => ("M421", Offset, words.has_any(b"ZQ")),
        "G10" => ("G10", Offset, words.has(b'L') || is_reprap && on_axis),
        "G52" => ("G52", Offset, is_set(b"XYZ")),
        "G55" => ("G55", Offset, true),
        "G56" => ("G56", Offset, true),
        "G57" => ("G57", Offset, true),
        "G58" => ("G58", Offset, true),
        "G59" | "G59.1" | "G59.2" | "G59.3" => ("G59", Offset, true),
        "G31" => ("G31", Offset, is_reprap && has_args),
        "SET_KINEMATIC_POSITION" => ("SET_KINEMATIC_POSITION", Offset, true),
        "SET_GCODE_OFFSET" => {
            let keys = ["X", "Y", "X_ADJUST", "Y_ADJUST"];
            ("SET_GCODE_OFFSET", Offset, keys.into_iter().any(is_given))
        }
        "Z_OFFSET_APPLY_PROBE" => ("Z_OFFSET_APPLY_PROBE", Offset, true),
        "Z_OFFSET_APPLY_ENDSTOP" => ("Z_OFFSET_APPLY_ENDSTOP", Offset, true),
        "M92" if on_axis => ("M92", Axes, true),
        "M92" => ("M92", Flow, has_args),
        "M350" => ("M350", Axes, has_args),
        "M569" => ("M569", Axes, is_reprap && words.has(b'P') && !words.only(b"P")),
        "M574" => ("M574", Axes, is_reprap && has_args),
        "M584" => ("M584", Axes, is_reprap && has_args),
        "M669" => ("M669", Axes, is_reprap && has_args),
        // Printers of Bambu Lab take axes.
        "M211" => ("M211", Limits, b"SXYZ".iter().any(|letter| is_zero(*letter))),
        "M208" => ("M208", Limits, is_reprap && on_axis),
        "M564" => ("M564", Limits, is_reprap && (is_zero(b'S') || is_zero(b'H'))),
        "FORCE_MOVE" => ("FORCE_MOVE", Limits, true),
        "M149" => ("M149", Units, words.has_any(b"FK")),
        "M305" => ("M305", Sensors, !words.only(b"P")),
        "M308" => ("M308", Sensors, is_reprap && !words.only(b"S")),
        "M143" => ("M143", Sensors, is_reprap && words.has(b'S')),
        "M570" => ("M570", Sensors, is_reprap && !words.only(b"H")),
        "M301" => ("M301", Heaters, has_args),
        "M304" => ("M304", Heaters, has_args),
        "M306" => ("M306", Heaters, has_args),
        "M307" => ("M307", Heaters, is_reprap && !words.only(b"H")),
        "PID_CALIBRATE" => ("PID_CALIBRATE", Heaters, true),
        "M302" => ("M302", Cold, words.has(b'S') || is_set(b"P")),
        "M200" => ("M200", Flow, is_set(b"D") || is_set(b"S")),
        "SET_EXTRUDER_ROTATION_DISTANCE" => ("SET_EXTRUDER_ROTATION_DISTANCE", Flow, true),
        // Some raise it by a few percent.
        "M221" if words.get(b'S').is_some_and(|s| s > 200.0) => ("M221", Flood, true),
        "M221" => ("M221", Flow, words.get(b'S').is_some_and(|s| s > 125.0)),
        "M220" => ("M220", Speed, words.get(b'S').is_some_and(|s| s > 200.0)),
        "M906" => ("M906", Motors, has_args),
        "M913" => ("M913", Motors, has_args),
        "M914" => ("M914", Motors, has_args),
        "SET_TMC_CURRENT" => ("SET_TMC_CURRENT", Motors, true),
        "M500" => ("M500", Stored, true),
        "M501" => ("M501", Stored, true),
        "SAVE_CONFIG" => ("SAVE_CONFIG", Stored, true),
        "M997" => ("M997", Firmware, true),
        "M23" => ("M23", Files, true),
        "M28" => ("M28", Files, true),
        "M30" => ("M30", Files, true),
        "M32" => ("M32", Files, true),
        "M98" => ("M98", Files, true),
        "M470" => ("M470", Files, is_reprap),
        "M471" => ("M471", Files, is_reprap),
        "M472" => ("M472", Files, is_reprap),
        "M505" => ("M505", Files, is_reprap),
        "M559" => ("M559", Files, true),
        "M560" => ("M560", Files, true),
        "M928" => ("M928", Files, true),
        "M929" => ("M929", Files, true),
        "SDCARD_PRINT_FILE" => ("SDCARD_PRINT_FILE", Files, true),
        "RUN_SHELL_COMMAND" => ("RUN_SHELL_COMMAND", Files, true),
        "M550" => ("M550", Network, is_reprap && has_args),
        "M551" => ("M551", Network, is_reprap && has_args),
        "M552" => ("M552", Network, has_args),
        "M586" => ("M586", Network, has_args),
        "M587" => ("M587", Network, has_args),
        "M588" => ("M588", Network, has_args),
        "M589" => ("M589", Network, has_args),
        _ => return None,
    };
    is_there.then_some(Change { code, effect })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_are_recognised_however_they_are_written() {
        use Effect::*;
        use GcodeFlavor::{Klipper, Marlin2, RepRapFirmware};
        let effect = |flavor, code| {
            let (name, args) = split(code);
            change(&name, args, flavor).map(|change| change.effect)
        };
        for (code, is) in [
            ("M206 Z-5", Some(Offset)),
            ("m0206Z-5", Some(Offset)),
            ("M206 Z-5*33", Some(Offset)),
            ("M206", None),
            ("M428", Some(Offset)),
            ("M851 Z-3", Some(Offset)),
            ("M502", Some(Offset)),
            ("G10 L2 P1 Z-5", Some(Offset)),
            ("G10 L20 P1 Z0", Some(Offset)),
            ("G10", None),
            ("G10 S1", None),
            ("G54", None),
            ("G59.2", Some(Offset)),
            ("G52 Z-3", Some(Offset)),
            ("G52 X0 Y0 Z0", None),
            ("M92 Z4000", Some(Axes)),
            ("M92 E400", Some(Flow)),
            ("M211 S0", Some(Limits)),
            ("M211 X0 Y0 Z0", Some(Limits)),
            ("M211 S1", None),
            ("M211 S", None),
            ("M149 K", Some(Units)),
            ("M149 C", None),
            ("M302 P1", Some(Cold)),
            ("M302 S0", Some(Cold)),
            ("M302", None),
            ("M301 P20 I1 D70", Some(Heaters)),
            ("M304 P20", Some(Heaters)),
            ("M500", Some(Stored)),
            ("M501", Some(Stored)),
            ("M5001", None),
            ("M50", None),
            ("M", None),
            ("G1 X5", None),
        ] {
            assert_eq!(effect(Marlin2, code), is, "{code}");
        }
        for (code, is) in [
            ("G10 P0 Z-5", Some(Offset)),
            ("G10 P0 S200", None),
            ("M564 S0", Some(Limits)),
            ("M564 S1", None),
            ("M208 Z-50 S1", Some(Limits)),
            ("M569 P0 S1", Some(Axes)),
            ("M143 H1 S500", Some(Sensors)),
            ("M307 H1", None),
        ] {
            assert_eq!(effect(RepRapFirmware, code), is, "{code}");
        }
        for (code, is) in [
            ("set_gcode_offset X=30", Some(Offset)),
            ("SET_GCODE_OFFSET Z=0.1", None),
            ("FORCE_MOVE STEPPER=stepper_z DISTANCE=-9 VELOCITY=5", Some(Limits)),
            ("SAVE_CONFIG", Some(Stored)),
        ] {
            assert_eq!(effect(Klipper, code), is, "{code}");
        }
    }
}
