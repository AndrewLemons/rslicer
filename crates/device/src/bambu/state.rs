//! Turns the printer's reports into a [`PrinterStatus`].
//!
//! P1 and A1 printers only send what changed, so values are applied to the previous state. Only the values that are
//! shown are kept, not the JSON. Orca: DeviceManager.cpp::parse_json, DevFilaSystem.cpp::ParseV1_0

use std::time::Duration;

use serde_json::Value;

use super::model::Model;
use crate::status::{
    Activity, Fan, FanSpeed, Fault, FilamentSlot, FilamentUnit, Heater, Link, Nozzle, NozzleMaterial,
    PrintId, PrinterStatus, Severity, SlotId, UnitKind, device_text, number, parse_color, percent,
};

const MAX_UNITS: usize = 24;
const MAX_SLOTS: usize = 16;
const MAX_FAULTS: usize = 32;
const MAX_EXTRUDERS: usize = 8;

/// Bits of `fun`, the firmware's list of features.
const HOMING: u32 = 32;
const AXIS_CONTROL: u32 = 38;
const BED_CONTROL: u32 = 39;
const SKIP_OBJECTS: u32 = 49;
/// More than any printer lets the user skip.
const MAX_SKIPPED: usize = 1024;
/// Commands must be signed. Not in the reference, but documented by the Home Assistant integration.
const SIGNED_COMMANDS: u32 = 29;

pub struct State {
    model: Model,
    pub status: PrinterStatus,
    fun: u64,
    ams_exist: u64,
    tray_exist: u64,
    /// `tray_now`, the older way to tell which spool is in use.
    tray_now: Option<u16>,
    faults: Vec<Fault>,
    pub print_error: u64,
    pub subtask_id: String,
    /// The other numbers that change with every print, as far as the model reports them.
    job_id: String,
    task_id: String,
    start_time: String,
    pub air_duct: bool,
    lists_nozzles: bool,
    /// The printer has reported its state at least once.
    pub known: bool,
}

/// Numbers arrive as numbers or as text, depending on model and field.
fn float(value: &Value) -> Option<f64> {
    value.as_f64().or_else(|| value.as_str()?.trim().parse().ok())
}

fn integer(value: &Value) -> Option<u64> {
    float(value).filter(|value| (0.0..=u32::MAX as f64).contains(value)).map(|value| value as u64)
}

fn hex(value: &Value) -> Option<u64> {
    let text = value.as_str()?;
    u64::from_str_radix(text.trim_start_matches("0x"), 16).ok()
}

fn text(value: &Value) -> Option<String> {
    value.as_str().map(device_text)
}

fn bits(value: u64, start: u32, count: u32) -> u64 {
    value >> start & ((1 << count) - 1)
}

/// Current and target temperature share a number in newer reports.
fn packed(value: &Value) -> Option<Heater> {
    integer(value)
        .map(|value| Heater { current: bits(value, 0, 16) as f32, target: bits(value, 16, 16) as f32 })
}

fn heat(heater: &mut Heater, current: Option<&Value>, target: Option<&Value>) {
    if let Some(current) = current.and_then(float) {
        heater.current = number(current);
    }
    if let Some(target) = target.and_then(float) {
        heater.target = number(target);
    }
}

/// Orca: DevFan.cpp::ParseV1_0: fans report steps of 0 to 15.
fn fan_percent(steps: f64) -> u8 {
    percent((steps / 1.5).floor() * 10.0) as u8
}

impl State {
    pub fn new(model: Model) -> Self {
        Self {
            model,
            status: PrinterStatus { link: Link::Online, ..PrinterStatus::default() },
            fun: 0,
            ams_exist: 0,
            tray_exist: 0,
            tray_now: None,
            faults: Vec::new(),
            print_error: 0,
            subtask_id: String::new(),
            job_id: String::new(),
            task_id: String::new(),
            start_time: String::new(),
            air_duct: false,
            lists_nozzles: false,
            known: false,
        }
    }

    fn can(&self, feature: u32) -> bool {
        self.fun >> feature & 1 == 1
    }

    pub fn homes_by_command(&self) -> bool {
        self.can(HOMING)
    }

    pub fn jogs_by_command(&self) -> bool {
        self.can(AXIS_CONTROL)
    }

    pub fn heats_bed_by_command(&self) -> bool {
        self.can(BED_CONTROL)
    }

    pub fn skips_objects(&self) -> bool {
        self.can(SKIP_OBJECTS)
    }

    pub fn extruders(&self) -> usize {
        self.status.nozzles.len()
    }

    /// Applies the content of a `push_status` message.
    pub fn apply(&mut self, report: &Value) {
        let get = |name: &str| report.get(name);
        // P1 and A1 printers number their partial reports; 0 or nothing marks a complete one. A partial report may
        // arrive before it and must not pass for the whole state.
        self.known |= get("gcode_state").is_some() && get("msg").is_none_or(|kind| *kind == 0);
        if let Some(fun) = get("fun").and_then(hex) {
            self.fun = fun;
            self.status.commands_locked = self.can(SIGNED_COMMANDS);
        }
        self.apply_job(report);
        self.apply_heat(report);
        self.apply_nozzles(report);
        self.apply_fans(report);
        if let Some(lights) = get("lights_report").and_then(Value::as_array) {
            let chamber = lights.iter().find(|light| light["node"] == "chamber_light");
            if let Some(mode) = chamber.and_then(|light| light["mode"].as_str()) {
                self.status.chamber_light = Some(mode != "off");
            }
        }
        if let Some(signal) = get("wifi_signal").and_then(Value::as_str) {
            self.status.wifi_dbm = signal.trim_end_matches("dBm").trim().parse().ok();
        }
        // 0 no card, 1 good, 2 damaged, 3 read-only
        let card = get("aux").and_then(hex).map(|aux| bits(aux, 12, 2));
        let card = card.or_else(|| get("home_flag")?.as_i64().map(|flag| bits(flag as u32 as u64, 8, 2)));
        if let Some(card) = card {
            self.status.storage_ready = Some(card == 1);
        }
        if let Some(ams) = get("ams") {
            self.apply_ams(ams);
        }
        self.apply_external(report);
        self.apply_active(report);
        self.apply_faults(report);
    }

    fn apply_job(&mut self, report: &Value) {
        let get = |name: &str| report.get(name);
        if let Some(state) = get("gcode_state").and_then(Value::as_str) {
            self.status.activity = match state {
                "IDLE" => Activity::Idle,
                "PREPARE" | "SLICING" | "INIT" => Activity::Preparing,
                "RUNNING" => Activity::Printing,
                "PAUSE" => Activity::Paused,
                "FINISH" => Activity::Finished,
                "FAILED" => Activity::Failed,
                _ => Activity::Unknown,
            };
        }
        for (name, id) in [
            ("job_id", &mut self.job_id),
            ("task_id", &mut self.task_id),
            ("subtask_id", &mut self.subtask_id),
            ("gcode_start_time", &mut self.start_time),
        ] {
            match get(name) {
                Some(Value::String(text)) => *id = device_text(text),
                Some(Value::Number(number)) => *id = number.to_string(),
                _ => {}
            }
        }
        let job = self.status.job.get_or_insert_default();
        if let Some(skipped) = get("s_obj").and_then(Value::as_array) {
            let numbers = skipped.iter().filter_map(integer).filter_map(|n| u32::try_from(n).ok());
            job.skipped = numbers.take(MAX_SKIPPED).collect();
        }
        if let Some(name) = get("subtask_name").and_then(text).filter(|name| !name.is_empty()) {
            if job.name != name && get("s_obj").is_none() {
                job.skipped.clear();
            }
            job.name = name;
        } else if let Some(file) = get("gcode_file").and_then(text)
            && (job.name.is_empty() || get("subtask_name").is_some())
        {
            job.name = file.rsplit('/').next().unwrap_or_default().to_owned();
        }
        if let Some(done) = get("mc_percent").and_then(float) {
            job.percent = percent(done);
        }
        if let Some(minutes) = get("mc_remaining_time").and_then(integer) {
            job.remaining = Some(Duration::from_secs(minutes * 60));
        }
        if let Some(layer) = get("layer_num").and_then(integer) {
            job.layer = Some(layer as u32);
        }
        if let Some(layers) = get("total_layer_num").and_then(integer) {
            job.layers = Some(layers as u32).filter(|layers| *layers > 0);
        }
        let numbers = [&self.job_id, &self.task_id, &self.subtask_id, &self.start_time];
        // Prints that were started over the local network have the number 0 on some models.
        let is_known = numbers.iter().any(|number| !matches!(number.as_str(), "" | "0"));
        job.id = self.status.activity.is_busy().then(|| {
            if is_known {
                PrintId::unique(numbers.map(String::as_str).join("/"))
            } else {
                PrintId::by_name(&job.name)
            }
        });
        if job.name.is_empty() || self.status.activity == Activity::Idle {
            self.status.job = None;
        }
        // `spd_mag` is exact; the level is all that older firmware sends.
        let level = get("spd_lvl").and_then(integer).and_then(|level| match level {
            1 => Some(50),
            2 => Some(100),
            3 => Some(124),
            4 => Some(166),
            _ => None,
        });
        let speed = get("spd_mag").and_then(integer).filter(|speed| (1..=1000).contains(speed)).or(level);
        self.status.speed_percent = speed.map(|speed| speed as u16).or(self.status.speed_percent);
    }

    fn apply_heat(&mut self, report: &Value) {
        let (get, device) = (|name: &str| report.get(name), &report["device"]);
        let status = &mut self.status;
        if let Some(extruders) = device["extruder"]["info"].as_array() {
            for extruder in extruders {
                let (Some(id), Some(heater)) = (extruder["id"].as_u64(), packed(&extruder["temp"])) else {
                    continue;
                };
                let id = id as usize;
                if id < MAX_EXTRUDERS {
                    if status.nozzles.len() <= id {
                        status.nozzles.resize(id + 1, Heater::default());
                    }
                    status.nozzles[id] = heater;
                }
            }
        } else if status.nozzles.len() < 2 && get("nozzle_temper").or(get("nozzle_target_temper")).is_some() {
            status.nozzles.resize(1, Heater::default());
            heat(&mut status.nozzles[0], get("nozzle_temper"), get("nozzle_target_temper"));
        }
        if get("bed_temper").or(get("bed_target_temper")).is_some() {
            heat(status.bed.get_or_insert_default(), get("bed_temper"), get("bed_target_temper"));
        }
        if let Some(bed) = packed(&device["bed_temp"]) {
            status.bed = Some(bed);
        }
        // Models without a sensor report a constant.
        if self.model.chamber_sensor() {
            if get("chamber_temper").or(get("ctt")).is_some() {
                heat(status.chamber.get_or_insert_default(), get("chamber_temper"), get("ctt"));
            }
            if let Some(chamber) = packed(&device["ctc"]["info"]["temp"]) {
                status.chamber = Some(chamber);
            }
        }
    }

    /// Orca: DevNozzleSystem.cpp::ParseV1_0 and ParseV2_0
    fn apply_nozzles(&mut self, report: &Value) {
        let nozzles = &mut self.status.nozzle_info;
        if let Some(items) = report["device"]["nozzle"]["info"].as_array() {
            nozzles.clear();
            for item in items {
                let Some(id) = item["id"].as_u64() else { continue };
                // Those with a second digit wait in a rack.
                let index = bits(id, 0, 4) as usize;
                if id > 0xf || index >= MAX_EXTRUDERS {
                    continue;
                }
                if nozzles.len() <= index {
                    nozzles.resize(index + 1, Nozzle::default());
                }
                nozzles[index] = Nozzle::of_diameter(float(&item["diameter"]));
                describe_nozzle(&mut nozzles[index], item["type"].as_str().unwrap_or_default());
            }
            self.lists_nozzles = true;
        }
        // Newer models send both, and only the list tells about a second nozzle.
        if self.lists_nozzles {
            return;
        }
        let (diameter, kind) =
            (report.get("nozzle_diameter").and_then(float), report["nozzle_type"].as_str());
        if diameter.is_none() && kind.is_none() {
            return;
        }
        nozzles.resize(1, Nozzle::default());
        if diameter.is_some() {
            nozzles[0].diameter = Nozzle::of_diameter(diameter).diameter;
        }
        if let Some(kind) = kind {
            describe_nozzle(&mut nozzles[0], kind);
        }
    }

    fn apply_fans(&mut self, report: &Value) {
        let mut set = |fan: Fan, percent: u8| {
            let fans = &mut self.status.fans;
            match fans.iter_mut().find(|speed| speed.fan == fan) {
                Some(speed) => speed.percent = percent,
                None => fans.push(FanSpeed { fan, percent }),
            }
        };
        if let Some(parts) = report["device"]["airduct"]["parts"].as_array() {
            self.air_duct = true;
            for part in parts {
                let (Some(id), Some(state)) = (part["id"].as_u64(), part["state"].as_u64()) else { continue };
                let fan = match bits(id, 4, 8) {
                    1 => Fan::Part,
                    2 => Fan::Auxiliary,
                    3 => Fan::Chamber,
                    _ => continue,
                };
                set(fan, bits(state, 0, 8).min(100) as u8);
            }
            return;
        }
        if self.air_duct {
            return;
        }
        let names = [
            ("cooling_fan_speed", Fan::Part),
            ("big_fan1_speed", Fan::Auxiliary),
            ("big_fan2_speed", Fan::Chamber),
        ];
        let count = if self.model.extra_fans() { 3 } else { 1 };
        let gear = report.get("fan_gear").and_then(integer);
        for (index, (name, fan)) in names.into_iter().enumerate().take(count) {
            if let Some(gear) = gear {
                set(fan, (bits(gear, 8 * index as u32, 8) * 100 / 255) as u8);
            } else if let Some(steps) = report.get(name).and_then(float) {
                set(fan, fan_percent(steps));
            }
        }
    }

    fn apply_ams(&mut self, ams: &Value) {
        self.ams_exist = ams.get("ams_exist_bits").and_then(hex).unwrap_or(self.ams_exist);
        self.tray_exist = ams.get("tray_exist_bits").and_then(hex).unwrap_or(self.tray_exist);
        if let Some(tray) = ams.get("tray_now").and_then(integer) {
            self.tray_now = Some(tray as u16);
        }
        if let Some(reports) = ams.get("ams").and_then(Value::as_array) {
            let known = std::mem::take(&mut self.status.filaments);
            let (external, mut known): (Vec<_>, Vec<_>) =
                known.into_iter().partition(|unit| unit.kind == UnitKind::ExternalSpool);
            let mut units = Vec::new();
            for report in reports.iter().take(MAX_UNITS) {
                let Some(id) = report.get("id").and_then(integer).and_then(|id| u8::try_from(id).ok()) else {
                    continue;
                };
                let old = known.iter().position(|unit| unit.id == id).map(|index| known.swap_remove(index));
                units.extend(self.unit(id, report, old));
            }
            units.sort_by_key(|unit| unit.id);
            units.extend(external);
            self.status.filaments = units;
        }
        for unit in &mut self.status.filaments {
            if unit.kind != UnitKind::ExternalSpool {
                for slot in &mut unit.slots {
                    let bit = if unit.id < 16 {
                        unit.id as u32 * 4 + slot.index as u32
                    } else {
                        16 + (unit.id - 16) as u32 % 16
                    };
                    slot.loaded = bit < 64 && self.tray_exist >> bit & 1 == 1;
                }
            }
        }
    }

    fn unit(&self, id: u8, report: &Value, old: Option<FilamentUnit>) -> Option<FilamentUnit> {
        let mut unit = old.unwrap_or_else(|| FilamentUnit::new(id, UnitKind::Ams));
        if let Some(info) = report.get("info").and_then(hex) {
            unit.kind = match bits(info, 0, 4) {
                2 | 5 => UnitKind::AmsLite,
                3 => UnitKind::Ams2Pro,
                4 => UnitKind::AmsHt,
                _ => UnitKind::Ams,
            };
            unit.extruder = match bits(info, 8, 4) {
                // Not set up yet, unless a track switch feeds both extruders from it.
                0xe if bits(info, 24, 4) > 1 => return None,
                0xe => None,
                extruder => Some(extruder as u8),
            };
        } else if self.model.moves_bed() {
            unit.kind = UnitKind::AmsLite;
        }
        let exists = match unit.kind {
            UnitKind::AmsHt => 4 + id.saturating_sub(128) as u32,
            _ => id as u32,
        };
        if self.ams_exist != 0 && exists < 64 && self.ams_exist >> exists & 1 == 0 {
            return None;
        }
        if let Some(celsius) = report.get("temp").and_then(float) {
            // The AMS lite has no sensor and reports 0.
            unit.celsius = Some(number(celsius)).filter(|celsius| *celsius != 0.0);
        }
        if let Some(humidity) = report.get("humidity_raw").and_then(integer) {
            unit.humidity_percent = Some(humidity.min(100) as u8).filter(|humidity| *humidity > 0);
        }
        if let Some(minutes) = report.get("dry_time").and_then(integer) {
            unit.drying_left = Some(Duration::from_secs(minutes * 60)).filter(|left| !left.is_zero());
        }
        if let Some(trays) = report.get("tray").and_then(Value::as_array) {
            unit.slots = trays.iter().take(MAX_SLOTS).filter_map(slot).collect();
        }
        Some(unit)
    }

    fn apply_external(&mut self, report: &Value) {
        let holders: Vec<&Value> =
            match (report.get("vir_slot").and_then(Value::as_array), report.get("vt_tray")) {
                (Some(slots), _) => slots.iter().take(2).collect(),
                (None, Some(tray)) => vec![tray],
                (None, None) => return,
            };
        let two = holders.len() > 1;
        self.status.filaments.retain(|unit| unit.kind != UnitKind::ExternalSpool);
        for holder in holders {
            let Some(mut slot) = slot(holder) else { continue };
            let mut unit =
                FilamentUnit::new(if slot.index == 254 && two { 254 } else { 255 }, UnitKind::ExternalSpool);
            unit.extruder = two.then_some(if unit.id == 255 { 0 } else { 1 });
            slot.index = 0;
            // There is no sensor; a chosen material is the best sign of a spool.
            slot.loaded = !slot.material.is_empty();
            unit.slots.push(slot);
            self.status.filaments.push(unit);
        }
    }

    fn apply_active(&mut self, report: &Value) {
        // Orca: DeviceManager.cpp::MachineObject::_parse_ams_status
        if let Some(status) = report.get("ams_status").and_then(integer) {
            self.status.is_changing_filament = bits(status, 8, 8) == 1;
        }
        let extruder = &report["device"]["extruder"];
        if let Some(state) = extruder["state"].as_u64() {
            let current = bits(state, 4, 4);
            let mut extruders = extruder["info"].as_array().into_iter().flatten();
            if let Some(slot) = extruders
                .find(|info| info["id"].as_u64() == Some(current))
                .and_then(|info| info["snow"].as_u64())
            {
                let id = SlotId { unit: bits(slot, 8, 8) as u8, slot: bits(slot, 0, 8) as u8 };
                self.status.active_slot = (id.slot != 255).then_some(id);
                self.tray_now = None;
            }
        }
        if let Some(tray) = self.tray_now {
            self.status.active_slot = match tray {
                254 => Some(SlotId::EXTERNAL),
                255.. => None,
                128.. => Some(SlotId { unit: tray as u8, slot: 0 }),
                _ => Some(SlotId { unit: (tray / 4) as u8, slot: (tray % 4) as u8 }),
            };
        }
    }

    fn apply_faults(&mut self, report: &Value) {
        if let Some(error) = report.get("print_error").and_then(integer) {
            self.print_error = error;
        }
        if let Some(items) = report.get("hms").and_then(Value::as_array) {
            self.faults = items.iter().take(MAX_FAULTS).filter_map(health).collect();
        }
        let mut faults = self.faults.clone();
        if self.print_error != 0 {
            let code = format!("{:04X}-{:04X}", self.print_error >> 16, self.print_error & 0xffff);
            faults.insert(0, Fault { code, message: None, severity: Severity::Serious });
        }
        self.status.faults = faults;
    }
}

/// Reads `hardened_steel` or a part number like `HS01`: flow in the second letter, material in the digits.
/// Orca: DevNozzleSystem.cpp::s_parse_nozzle_type
fn describe_nozzle(nozzle: &mut Nozzle, kind: &str) {
    let by_name = match kind {
        "hardened_steel" => Some(NozzleMaterial::HardenedSteel),
        "stainless_steel" => Some(NozzleMaterial::StainlessSteel),
        "tungsten_carbide" => Some(NozzleMaterial::TungstenCarbide),
        "brass" => Some(NozzleMaterial::Brass),
        _ => None,
    };
    (nozzle.material, nozzle.high_flow) = match by_name {
        Some(material) => (Some(material), None),
        None => (
            match kind.get(2..4) {
                Some("00") => Some(NozzleMaterial::StainlessSteel),
                Some("01") => Some(NozzleMaterial::HardenedSteel),
                Some("05") => Some(NozzleMaterial::TungstenCarbide),
                _ => None,
            },
            match kind.get(1..2).filter(|_| kind.len() >= 4) {
                Some("H" | "E" | "U" | "B") => Some(true),
                Some("S" | "A" | "X") => Some(false),
                _ => None,
            },
        ),
    };
}

/// Orca: DevHMS.cpp::parse_hms_info and get_long_error_code
fn health(item: &Value) -> Option<Fault> {
    let (attribute, code) = (item["attr"].as_u64()? as u32, item["code"].as_u64()? as u32);
    let severity = match code >> 16 {
        1 => Severity::Fatal,
        2 => Severity::Serious,
        3 => Severity::Warning,
        _ => Severity::Info,
    };
    let attribute = attribute & 0xffff_ff00;
    let code = format!(
        "{:04X}-{:04X}-{:04X}-{:04X}",
        attribute >> 16,
        attribute & 0xffff,
        code >> 16,
        code & 0xffff
    );
    Some(Fault { code, message: None, severity })
}

fn slot(tray: &Value) -> Option<FilamentSlot> {
    let index = u8::try_from(tray.get("id").and_then(integer)?).ok()?;
    let field = |name: &str| tray.get(name).and_then(text).unwrap_or_default();
    let preset_id = field("tray_info_idx");
    let material = match preset_id.as_str() {
        // Bambu's support filaments call themselves PLA and PA.
        "GFS00" => "PLA-S".into(),
        "GFS01" => "PA-S".into(),
        _ => field("tray_type"),
    };
    let mut colors: Vec<_> = tray["cols"]
        .as_array()
        .into_iter()
        .flatten()
        .take(16)
        .filter_map(|color| parse_color(color.as_str()?))
        .collect();
    if colors.is_empty() && !material.is_empty() {
        colors.extend(parse_color(&field("tray_color")));
    }
    let whole = |name: &str| tray.get(name).and_then(integer).and_then(|value| u16::try_from(value).ok());
    let range = whole("nozzle_temp_min").zip(whole("nozzle_temp_max")).filter(|(_, max)| *max > 0);
    let known_amount = field("tag_uid").chars().any(|digit| digit != '0');
    // Negative means unknown, and spools without a tag always report 0.
    let remaining = tray.get("remain").and_then(integer).filter(|_| known_amount);
    Some(FilamentSlot {
        index,
        loaded: false,
        brand: field("tray_sub_brands"),
        colors,
        preset_id,
        nozzle_range: range,
        bed_celsius: whole("bed_temp").filter(|celsius| *celsius > 0),
        remaining_percent: remaining.map(|remaining| remaining.min(100) as u8),
        // As text, in grams.
        full_grams: whole("tray_weight").filter(|grams| *grams > 0),
        pressure_advance: tray.get("k").and_then(float).map(number).filter(|_| !material.is_empty()),
        material,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn p1s() -> State {
        State::new(Model::new("C12"))
    }

    #[test]
    fn tells_when_filament_is_changed() {
        let mut state = State::new(Model::new("C12"));
        let changes = [(json!({"ams_status": 0x0104}), true), (json!({"mc_percent": 3}), true)];
        for (report, is_changing) in changes.into_iter().chain([(json!({"ams_status": 0x0300}), false)]) {
            state.apply(&report);
            assert_eq!(state.status.is_changing_filament, is_changing, "{report}");
        }
    }

    #[test]
    fn a_full_report_and_partial_updates_are_merged() {
        let mut state = p1s();
        state.apply(&json!({"command": "push_status", "msg": 1, "gcode_state": "RUNNING"}));
        assert!(!state.known, "a partial report is not the whole state");
        state.apply(&json!({
            "command": "push_status", "msg": 0, "gcode_state": "RUNNING", "mc_percent": 42, "mc_remaining_time": 90,
            "layer_num": 10, "total_layer_num": 200, "subtask_name": "cube", "gcode_file": "/sdcard/cube.gcode.3mf",
            "nozzle_temper": 219.5, "nozzle_target_temper": 220, "bed_temper": 60.0, "bed_target_temper": 60,
            "chamber_temper": 5, "cooling_fan_speed": "15", "big_fan1_speed": "8", "big_fan2_speed": "0",
            "spd_lvl": 3, "spd_mag": 124, "wifi_signal": "-52dBm", "home_flag": 256, "print_error": 0,
            "lights_report": [{"node": "chamber_light", "mode": "on"}], "hms": [], "s_obj": [12, 15],
        }));
        assert!(state.known);
        let status = &state.status;
        assert_eq!(status.job.as_ref().unwrap().skipped, [12, 15]);
        assert_eq!(status.activity, Activity::Printing);
        let job = status.job.as_ref().unwrap();
        assert_eq!(
            (job.name.as_str(), job.percent, job.layer, job.layers),
            ("cube", 42.0, Some(10), Some(200))
        );
        assert_eq!(job.remaining, Some(Duration::from_secs(5400)));
        assert_eq!(status.nozzles, [Heater { current: 219.5, target: 220.0 }]);
        assert_eq!(status.chamber, None, "the P1S has no sensor");
        assert_eq!(status.fans.iter().map(|fan| fan.percent).collect::<Vec<_>>(), [100, 50, 0]);
        assert_eq!(
            (status.speed_percent, status.wifi_dbm, status.storage_ready),
            (Some(124), Some(-52), Some(true))
        );
        assert_eq!(status.chamber_light, Some(true));

        state.apply(&json!({"nozzle_temper": 200.0, "mc_percent": 43, "gcode_state": "PAUSE", "print_error": 50348044}));
        let status = &state.status;
        assert_eq!(status.activity, Activity::Paused);
        assert_eq!(status.nozzles, [Heater { current: 200.0, target: 220.0 }]);
        assert_eq!(status.job.as_ref().unwrap().name, "cube");
        assert_eq!(status.faults[0].code, "0300-400C");
        state.apply(&json!({"gcode_state": "IDLE", "print_error": 0}));
        assert!(state.status.job.is_none() && state.status.faults.is_empty());
    }

    #[test]
    fn spools_are_read() {
        let mut state = p1s();
        state.apply(&json!({
            "ams": {
                "ams_exist_bits": "3", "tray_exist_bits": "11", "tray_now": "4",
                "ams": [
                    {"id": "0", "temp": "23.5", "humidity": "4", "humidity_raw": "31", "dry_time": 0, "tray": [
                        {"id": "0", "tray_info_idx": "GFA00", "tray_type": "PLA", "tray_sub_brands": "PLA Basic",
                         "tray_color": "FF8000FF", "cols": ["FF8000FF"], "tray_weight": "1000", "remain": 75, "nozzle_temp_min": "190",
                         "nozzle_temp_max": "230", "tag_uid": "A1B2", "k": 0.02},
                        {"id": "1"},
                    ]},
                    {"id": "1", "info": "1003", "tray": [{"id": "0", "tray_info_idx": "GFS00", "tray_type": "PLA",
                         "tray_color": "FFFFFFFF", "remain": 0, "tag_uid": "0000"}]},
                    {"id": "x"}, 5
                ]
            },
            "vt_tray": {"id": "254", "tray_type": "PETG", "tray_color": "00000000"},
        }));
        let units = &state.status.filaments;
        assert_eq!(
            units.iter().map(|unit| (unit.id, unit.kind)).collect::<Vec<_>>(),
            [(0, UnitKind::Ams), (1, UnitKind::Ams2Pro), (255, UnitKind::ExternalSpool)]
        );
        assert_eq!(
            (units[0].humidity_percent, units[0].celsius, units[0].drying_left),
            (Some(31), Some(23.5), None)
        );
        let slot = &units[0].slots[0];
        assert!(
            slot.loaded && !units[0].slots[1].loaded && units[1].slots[0].loaded && units[2].slots[0].loaded
        );
        assert_eq!(
            (slot.material.as_str(), slot.brand.as_str(), slot.remaining_percent),
            ("PLA", "PLA Basic", Some(75))
        );
        assert_eq!(slot.grams_left(), Some(750.0));
        assert_eq!(
            (slot.colors.as_slice(), slot.nozzle_range),
            (&[[255, 128, 0, 255]][..], Some((190, 230)))
        );
        assert_eq!(
            (units[1].slots[0].material.as_str(), units[1].slots[0].remaining_percent),
            ("PLA-S", None)
        );
        assert_eq!(state.status.active_slot, Some(SlotId { unit: 1, slot: 0 }));

        // The second unit was unplugged; the spool holder is not part of this update.
        state.apply(&json!({"ams": {"ams_exist_bits": "1", "tray_exist_bits": "0", "tray_now": "254",
            "ams": [{"id": "0"}]}}));
        let units = &state.status.filaments;
        assert_eq!((units.len(), units[0].slots.len(), units[0].slots[0].loaded), (2, 2, false));
        assert_eq!(state.status.active_slot, Some(SlotId::EXTERNAL));
    }

    #[test]
    fn printers_with_two_nozzles_are_read() {
        let mut state = State::new(Model::new("O1D"));
        state.apply(&json!({
            "gcode_state": "PREPARE", "fun": "0x20000000", "nozzle_temper": 1,
            "device": {
                "bed_temp": 60 << 16 | 58,
                "ctc": {"state": 1, "info": {"temp": 45 << 16 | 40}},
                "extruder": {"state": 0x12, "info": [
                    {"id": 0, "temp": 220 << 16 | 30, "snow": 0xffff}, {"id": 1, "temp": 25, "snow": 0x8000}
                ]},
                "airduct": {"parts": [{"id": 16, "state": 70, "range": 6553600, "func": 0}, {"id": 0xa0, "state": 1}]},
            },
            "ams": {"ams_exist_bits": "10", "tray_exist_bits": "10000", "ams": [
                {"id": "128", "info": "0104", "tray": [{"id": "0", "tray_type": "PA"}]}
            ]},
            "vir_slot": [{"id": "254"}, {"id": "255"}],
        }));
        let status = &state.status;
        assert_eq!(
            status.nozzles,
            [Heater { current: 30.0, target: 220.0 }, Heater { current: 25.0, target: 0.0 }]
        );
        assert_eq!((status.bed.unwrap().target, status.chamber.unwrap().current), (60.0, 40.0));
        assert_eq!(status.active_slot, Some(SlotId { unit: 128, slot: 0 }));
        assert_eq!(status.fans, [FanSpeed { fan: Fan::Part, percent: 70 }]);
        assert!(status.commands_locked && state.air_duct);
        assert_eq!((status.filaments[0].kind, status.filaments[0].extruder), (UnitKind::AmsHt, Some(1)));
        assert!(status.filaments[0].slots[0].loaded);
        assert_eq!(status.filaments.iter().map(|unit| unit.id).collect::<Vec<_>>(), [128, 254, 255]);
    }

    #[test]
    fn nozzles_are_read_in_both_forms() {
        let mut state = p1s();
        state.apply(&json!({"nozzle_diameter": "0.4", "nozzle_type": "hardened_steel"}));
        state.apply(&json!({"nozzle_diameter": "0.6"}));
        let expected =
            Nozzle { diameter: Some(0.6), material: Some(NozzleMaterial::HardenedSteel), high_flow: None };
        assert_eq!(state.status.nozzle_info, [expected]);
        state.apply(&json!({"nozzle_diameter": "0.0", "nozzle_type": "N/A"}));
        assert_eq!(state.status.nozzle_info, [Nozzle::default()], "nothing was entered at the printer");

        let mut state = State::new(Model::new("O1D"));
        state.apply(&json!({"nozzle_diameter": "0.4", "nozzle_type": "HS00", "device": {"nozzle": {"info": [
            {"id": 1, "diameter": 0.8, "type": "HH01"}, {"id": 0, "diameter": 0.4, "type": "HS00"},
            {"id": 16, "diameter": 0.2, "type": "HS00"}, {"id": "x"}, 5
        ]}}}));
        state.apply(&json!({"nozzle_diameter": "0.2"}));
        let nozzle = |diameter, material, high_flow| Nozzle {
            diameter: Some(diameter),
            material: Some(material),
            high_flow: Some(high_flow),
        };
        assert_eq!(
            state.status.nozzle_info,
            [
                nozzle(0.4, NozzleMaterial::StainlessSteel, false),
                nozzle(0.8, NozzleMaterial::HardenedSteel, true)
            ]
        );
    }

    #[test]
    fn prints_are_told_apart() {
        let mut state = p1s();
        let id = |state: &State| state.status.job.clone().and_then(|job| job.id);
        state.apply(
            &json!({"gcode_state": "RUNNING", "subtask_name": "cube", "task_id": "0", "subtask_id": "0"}),
        );
        let local = id(&state).unwrap();
        assert_eq!(local, PrintId::by_name("cube"));
        state.apply(&json!({"job_id": 9_876_543_210_u64, "subtask_id": "77"}));
        let first = id(&state).unwrap();
        assert!(first.is_unique);
        state.apply(&json!({"gcode_state": "PAUSE", "mc_percent": 5}));
        assert_eq!(id(&state).as_ref(), Some(&first));
        state.apply(&json!({"subtask_id": "78"}));
        assert_ne!(id(&state).unwrap(), first);
        state.apply(&json!({"gcode_state": "FINISH"}));
        assert_eq!(id(&state), None);
    }

    #[test]
    fn developer_mode_is_recognized() {
        let mut state = p1s();
        // Published values of one printer with Developer Mode switched off and on.
        for (fun, locked) in [("3EC1AFFF9CFF", true), ("3EC18FFF9CFF", false)] {
            state.apply(&json!({"fun": fun}));
            assert_eq!(state.status.commands_locked, locked);
        }
    }

    #[test]
    fn health_codes_look_like_on_the_display() {
        let fault = health(&json!({"attr": 0x0300_0100_u32, "code": 0x0001_0007})).unwrap();
        assert_eq!((fault.code.as_str(), fault.severity), ("0300-0100-0001-0007", Severity::Fatal));
        assert_eq!(health(&json!({"attr": "x"})), None);
    }

    #[test]
    fn nonsense_does_not_panic() {
        let mut state = p1s();
        for report in [
            json!(null),
            json!([1]),
            json!({"ams": 1, "device": [], "hms": {}, "vir_slot": [null], "fan_gear": -1, "home_flag": -5, "fun": "zz"}),
            json!({"device": {"extruder": {"state": u64::MAX, "info": [{"id": u64::MAX, "temp": 1}, {"id": 1}]}}}),
            json!({"ams": {"tray_now": "99999999", "ams": [{"id": "255", "info": "ffffffff", "tray": [{"id": "300"}]}]}}),
            json!({"mc_remaining_time": 1e300, "nozzle_temper": "nan", "mc_percent": -7}),
        ] {
            state.apply(&report);
        }
    }
}
