//! The JSON of every command. Orca: DeviceManager.cpp::command_*, DeviceCore/*Ctrl.cpp

use serde_json::{Value, json};

use super::model::Model;
use super::state::State;
use crate::error::{Error, Result};
use crate::printer::{Axis, Command, PrintOptions, SpeedLevel};
use crate::status::{Fan, SlotId};

/// A message without its sequence number: the section it belongs to and the content.
pub type Message = (&'static str, Value);

fn print(command: &str, mut fields: Value) -> Message {
    fields["command"] = command.into();
    ("print", fields)
}

fn gcode(lines: String) -> Message {
    print("gcode_line", json!({"param": lines}))
}

fn finite(mm: f32) -> Result<f32> {
    if mm.is_finite() { Ok(mm) } else { Err(Error::InvalidConfig("the distance is not a number".into())) }
}

pub fn build(command: &Command, state: &State, model: Model) -> Result<Message> {
    Ok(match command {
        Command::Pause => print("pause", json!({"param": ""})),
        Command::Resume => print("resume", json!({"param": ""})),
        Command::Stop => print("stop", json!({"param": ""})),
        Command::Nozzle { extruder, celsius } if state.extruders() > 1 => {
            print("set_nozzle_temp", json!({"extruder_index": extruder, "target_temp": celsius}))
        }
        Command::Nozzle { celsius, .. } => gcode(format!("M104 S{celsius}\n")),
        Command::Bed { celsius } if state.heats_bed_by_command() => {
            print("set_bed_temp", json!({"temp": celsius}))
        }
        Command::Bed { celsius } => gcode(format!("M140 S{celsius}\n")),
        Command::Chamber { celsius } => match model.chamber_max() {
            0 => return Err(Error::Unsupported("a chamber temperature")),
            max => print("set_ctt", json!({"ctt_val": celsius.min(&max)})),
        },
        Command::Fan { fan, percent } => {
            let (index, percent) = (fan_index(*fan), (*percent).min(100) as u32);
            if *fan != Fan::Part && !model.extra_fans() {
                return Err(Error::Unsupported("this fan"));
            }
            if state.air_duct {
                print("set_fan", json!({"fan_index": index, "speed": percent}))
            } else {
                gcode(format!("M106 P{index} S{} \n", percent * 255 / 100))
            }
        }
        Command::ChamberLight(on) => {
            let mode = if *on { "on" } else { "off" };
            let light = json!({
                "command": "ledctrl", "led_node": "chamber_light", "led_mode": mode,
                "led_on_time": 500, "led_off_time": 500, "loop_times": 1, "interval_time": 1000,
            });
            ("system", light)
        }
        Command::Home if state.homes_by_command() => print("back_to_center", json!({})),
        Command::Home => gcode("G28 \n".into()),
        Command::Jog { axis, mm, mm_per_min } => jog(*axis, finite(*mm)?, *mm_per_min, state, model),
        Command::Extrude { mm, mm_per_min, .. } => {
            gcode(format!("M83 \nG0 E{:.1} F{mm_per_min}\n", finite(*mm)?))
        }
        Command::SpeedLevel(level) => {
            let level = match level {
                SpeedLevel::Silent => "1",
                SpeedLevel::Standard => "2",
                SpeedLevel::Sport => "3",
                SpeedLevel::Ludicrous => "4",
            };
            print("print_speed", json!({"param": level}))
        }
        Command::SpeedPercent(_) => return Err(Error::Unsupported("a speed in percent")),
        Command::Gcode(lines) => {
            let end = if lines.ends_with('\n') { "" } else { "\n" };
            gcode(format!("{lines}{end}"))
        }
        Command::LoadFilament { slot, celsius } => {
            let unit = if slot.is_external() { 255 } else { slot.unit };
            // Orca: DeviceManager.cpp::command_ams_change_filament
            let target = if unit < 16 { tray(*slot) } else { unit as i32 };
            change_filament(
                state,
                json!({"target": target, "ams_id": unit, "slot_id": slot.slot, "tar_temp": celsius}),
            )
        }
        Command::UnloadFilament => {
            let unit =
                state.status.active_slot.map_or(255, |slot| if slot.is_external() { 255 } else { slot.unit });
            let hot = state.status.nozzles.first().map_or(0, |nozzle| nozzle.target as u32);
            change_filament(state, json!({"target": 255, "ams_id": unit, "slot_id": 255, "tar_temp": hot}))
        }
        Command::RetryFilament => print("ams_control", json!({"param": "resume"})),
        Command::EditSlot { slot, filament } => {
            let [r, g, b, a] = filament.color;
            let tray = if slot.is_external() { 254 } else { slot.slot };
            print(
                "ams_filament_setting",
                json!({
                    "ams_id": slot.unit, "slot_id": slot.slot, "tray_id": tray,
                    "tray_info_idx": filament.preset_id, "setting_id": filament.setting_id,
                    "tray_color": format!("{r:02X}{g:02X}{b:02X}{a:02X}"),
                    "nozzle_temp_min": filament.nozzle_range.0, "nozzle_temp_max": filament.nozzle_range.1,
                    "tray_type": filament.material,
                }),
            )
        }
        Command::ReadSlot(slot) => print("ams_get_rfid", json!({"ams_id": slot.unit, "slot_id": slot.slot})),
        // Orca: DevFilaSystemCtrl.cpp; mode 1 dries for a time, 0 stops.
        Command::StartDrying { unit, celsius, hours, rotate } => print(
            "ams_filament_drying",
            json!({
                "ams_id": unit, "mode": 1, "filament": "", "temp": celsius, "duration": hours, "humidity": 0,
                "rotate_tray": rotate, "cooling_temp": 0, "close_power_conflict": false,
            }),
        ),
        Command::StopDrying { unit } => print(
            "ams_filament_drying",
            json!({
                "ams_id": unit, "mode": 0, "filament": "", "temp": 0, "duration": 0, "humidity": 0,
                "rotate_tray": false, "cooling_temp": 0, "close_power_conflict": false,
            }),
        ),
        Command::SkipObjects(objects) => print("skip_objects", json!({"obj_list": objects})),
        Command::DismissError => print(
            "clean_print_error",
            json!({"subtask_id": state.subtask_id, "print_error": state.print_error}),
        ),
        // Orca: DeviceManager.cpp::command_start_calibration
        Command::Calibrate { bed, vibration } => match u32::from(*bed) << 1 | u32::from(*vibration) << 2 {
            0 => return Err(Error::InvalidConfig("nothing was chosen to calibrate".into())),
            option => print("calibration", json!({"option": option})),
        },
        Command::MotorsOff | Command::RestartFirmware | Command::EmergencyStop => {
            return Err(Error::Unsupported("this command"));
        }
    })
}

fn change_filament(state: &State, mut fields: Value) -> Message {
    fields["curr_temp"] = state.status.nozzles.first().map_or(0, |nozzle| nozzle.target as u32).into();
    print("ams_change_filament", fields)
}

fn fan_index(fan: Fan) -> u8 {
    match fan {
        Fan::Part => 1,
        Fan::Auxiliary => 2,
        Fan::Chamber => 3,
    }
}

/// Orca: DevAxisCtrl.cpp::Ctrl_Axis
fn jog(axis: Axis, mm: f32, speed: u32, state: &State, model: Model) -> Message {
    let mm = if model.moves_bed() && axis != Axis::X { -mm } else { mm };
    let axis = axis.letter();
    if state.jogs_by_command() {
        // The printer knows two step sizes only.
        let direction = if mm > 0.0 { 1 } else { -1 };
        return print(
            "xyz_ctrl",
            json!({"axis": axis.to_string(), "dir": direction, "mode": i32::from(mm.abs() >= 10.0)}),
        );
    }
    gcode(format!(
        "M211 S \nM211 X1 Y1 Z1\nM1002 push_ref_mode\nG91 \nG1 {axis}{mm:.1} F{speed}\nM1002 pop_ref_mode\nM211 R\n"
    ))
}

/// The number older firmware gives a slot; -1 for the spool holder.
fn tray(slot: SlotId) -> i32 {
    match slot.unit {
        0..16 => slot.unit as i32 * 4 + slot.slot as i32,
        16..254 => slot.unit as i32,
        _ => -1,
    }
}

/// Starts a sliced bundle. The fields are those the Home Assistant integration and OpenBambuAPI document for
/// prints from the local network; the reference leaves this message to Bambu's plugin.
pub fn project(path: &str, url: &str, member: &str, options: &PrintOptions) -> Message {
    let name = path.rsplit('/').next().unwrap_or_default();
    let name = name.strip_suffix(".3mf").unwrap_or(name);
    let name = name.strip_suffix(".gcode").unwrap_or(name);
    let mut fields = json!({
        "param": member, "url": url, "subtask_name": name,
        "project_id": "0", "profile_id": "0", "task_id": "0", "subtask_id": "0",
        "bed_type": "auto", "bed_leveling": options.level_bed, "flow_cali": options.calibrate_flow,
        "vibration_cali": options.calibrate_vibration, "layer_inspect": options.inspect_first_layer,
        "timelapse": options.timelapse, "use_ams": options.spools.iter().any(|spool| !spool.slot.is_external()),
    });
    if !options.spools.is_empty() {
        // One entry per filament of the G-code, also for those that are not used.
        // Orca: SelectMachine.cpp::get_ams_mapping_result
        let count = options.spools.iter().map(|spool| spool.tool as usize + 1).max().unwrap_or(0);
        let mut old = vec![-1; count];
        let mut new = vec![json!({"ams_id": 255, "slot_id": 255}); count];
        for spool in &options.spools {
            old[spool.tool as usize] = tray(spool.slot);
            new[spool.tool as usize] = json!({"ams_id": spool.slot.unit, "slot_id": spool.slot.slot});
        }
        fields["ams_mapping"] = old.into();
        fields["ams_mapping2"] = new.into();
    }
    print("project_file", fields)
}

/// The message for the second light that some models have. The others ignore it. Orca: DevLampCtrl.cpp
pub fn second_light((section, message): &Message) -> Option<Message> {
    (message["command"] == "ledctrl").then(|| {
        let mut message = message.clone();
        message["led_node"] = "chamber_light2".into();
        (*section, message)
    })
}

/// Whether a command makes sense now, for models that would ignore it silently.
pub fn check(command: &Command, state: &State) -> Result<()> {
    command.check(state.status.activity)?;
    if matches!(command, Command::SkipObjects(_)) && !state.skips_objects() {
        return Err(Error::Unsupported("skipping objects"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::printer::{SlotFilament, SpoolChoice};

    fn state(model: &str, report: Value) -> State {
        let mut state = State::new(Model::new(model));
        state.apply(&report);
        state
    }

    fn param(command: Command, model: &str, report: Value) -> String {
        let (section, message) = build(&command, &state(model, report), Model::new(model)).unwrap();
        assert_eq!((section, &message["command"]), ("print", &json!("gcode_line")));
        message["param"].as_str().unwrap().to_owned()
    }

    #[test]
    fn older_firmware_gets_gcode() {
        let old = || json!({"gcode_state": "IDLE"});
        assert_eq!(param(Command::Bed { celsius: 60 }, "C12", old()), "M140 S60\n");
        assert_eq!(param(Command::Nozzle { extruder: 0, celsius: 200 }, "C12", old()), "M104 S200\n");
        assert_eq!(
            param(Command::Fan { fan: Fan::Auxiliary, percent: 100 }, "C12", old()),
            "M106 P2 S255 \n"
        );
        assert_eq!(param(Command::Home, "C12", old()), "G28 \n");
        let paused = state("C12", json!({"gcode_state": "PAUSE"}));
        assert!(matches!(check(&Command::Home, &paused), Err(Error::NotNow { .. })));
        assert!(check(&Command::UnloadFilament, &paused).is_ok());
        let jog = Command::Jog { axis: Axis::Y, mm: 10.0, mm_per_min: 3000 };
        assert_eq!(
            param(jog.clone(), "C12", old()),
            "M211 S \nM211 X1 Y1 Z1\nM1002 push_ref_mode\nG91 \nG1 Y10.0 F3000\nM1002 pop_ref_mode\nM211 R\n"
        );
        assert!(param(jog, "N1", old()).contains("G1 Y-10.0 F3000"));
        assert_eq!(
            param(Command::Extrude { extruder: 0, mm: -5.0, mm_per_min: 300 }, "N1", old()),
            "M83 \nG0 E-5.0 F300\n"
        );
        assert_eq!(param(Command::Gcode("M400".into()), "N1", old()), "M400\n");
    }

    #[test]
    fn newer_firmware_gets_commands() {
        let fun = format!("{:X}", 1_u64 << 32 | 1 << 38 | 1 << 39);
        let state = state(
            "O1D",
            json!({"fun": fun, "device": {"airduct": {"parts": []},
            "extruder": {"info": [{"id": 0, "temp": 0}, {"id": 1, "temp": 0}]}}}),
        );
        for (command, expected) in [
            (Command::Home, json!({"command": "back_to_center"})),
            (Command::Bed { celsius: 60 }, json!({"command": "set_bed_temp", "temp": 60})),
            (
                Command::Nozzle { extruder: 1, celsius: 220 },
                json!({"command": "set_nozzle_temp", "extruder_index": 1, "target_temp": 220}),
            ),
            (Command::Chamber { celsius: 99 }, json!({"command": "set_ctt", "ctt_val": 65})),
            (
                Command::Fan { fan: Fan::Chamber, percent: 40 },
                json!({"command": "set_fan", "fan_index": 3, "speed": 40}),
            ),
            (
                Command::Jog { axis: Axis::Z, mm: -1.0, mm_per_min: 900 },
                json!({"command": "xyz_ctrl", "axis": "Z", "dir": -1, "mode": 0}),
            ),
        ] {
            assert_eq!(build(&command, &state, Model::new("O1D")).unwrap(), ("print", expected));
        }
    }

    #[test]
    fn filament_commands_address_slots_both_ways() {
        let state = state("C12", json!({"nozzle_target_temper": 200, "ams": {"tray_now": "5"}}));
        let build = |command| build(&command, &state, Model::new("C12")).unwrap().1;
        let slot = |unit, slot| SlotId { unit, slot };
        assert_eq!(
            build(Command::LoadFilament { slot: slot(1, 2), celsius: 220 }),
            json!({"command": "ams_change_filament", "target": 6, "ams_id": 1, "slot_id": 2, "curr_temp": 200, "tar_temp": 220})
        );
        assert_eq!(build(Command::LoadFilament { slot: slot(128, 0), celsius: 220 })["target"], 128);
        assert_eq!(
            build(Command::UnloadFilament),
            json!({"command": "ams_change_filament", "target": 255, "ams_id": 1, "slot_id": 255, "curr_temp": 200, "tar_temp": 200})
        );
        let filament = SlotFilament {
            material: "PLA".into(),
            color: [255, 0, 1, 255],
            preset_id: "GFL99".into(),
            setting_id: "GFSL99".into(),
            nozzle_range: (190, 240),
        };
        let edit = build(Command::EditSlot { slot: SlotId::EXTERNAL, filament });
        assert_eq!((&edit["tray_id"], &edit["tray_color"]), (&json!(254), &json!("FF0001FF")));
        assert!(check(&Command::SkipObjects(vec![1]), &state).is_err());
    }

    #[test]
    fn calibrations_are_chosen_by_bits() {
        let idle = state("C12", json!({"gcode_state": "IDLE"}));
        let build = |bed, vibration| build(&Command::Calibrate { bed, vibration }, &idle, Model::new("C12"));
        assert_eq!(build(true, true).unwrap(), ("print", json!({"command": "calibration", "option": 6})));
        assert_eq!(build(true, false).unwrap().1["option"], 2);
        assert_eq!(build(false, true).unwrap().1["option"], 4);
        assert!(build(false, false).is_err());
        let printing = state("C12", json!({"gcode_state": "RUNNING"}));
        assert!(check(&Command::Calibrate { bed: true, vibration: false }, &printing).is_err());
    }

    #[test]
    fn prints_name_the_spool_of_every_filament() {
        let spool = |tool, slot| SpoolChoice {
            tool,
            slot,
            material: String::new(),
            color: [0; 4],
            slot_material: String::new(),
            slot_color: [0; 4],
            slot_preset_id: String::new(),
        };
        let options = PrintOptions {
            level_bed: true,
            spools: vec![spool(2, SlotId { unit: 1, slot: 0 }), spool(0, SlotId::EXTERNAL)],
            ..PrintOptions::default()
        };
        let (_, message) =
            project("/a/cube.gcode.3mf", "ftp:///a/cube.gcode.3mf", "Metadata/plate_1.gcode", &options);
        assert_eq!(message["subtask_name"], "cube");
        assert_eq!((&message["use_ams"], &message["bed_leveling"]), (&json!(true), &json!(true)));
        assert_eq!(message["ams_mapping"], json!([-1, -1, 4]));
        assert_eq!(
            message["ams_mapping2"],
            json!([{"ams_id": 255, "slot_id": 0}, {"ams_id": 255, "slot_id": 255}, {"ams_id": 1, "slot_id": 0}])
        );
        let (_, message) = project("cube.3mf", "", "", &PrintOptions::default());
        assert_eq!((&message["use_ams"], message.get("ams_mapping")), (&json!(false), None));
    }
}
