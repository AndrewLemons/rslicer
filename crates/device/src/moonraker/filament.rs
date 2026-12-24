//! What is loaded in the filament changers of Klipper printers. Every project publishes it in its own way.

use std::collections::HashMap;

use serde_json::{Map, Value};

use super::Moonraker;
use crate::error::{Error, Result};
use crate::printer::SpoolChoice;
use crate::status::{FilamentSlot, FilamentUnit, UnitKind, device_text, parse_color};

const MAX_SLOTS: usize = 64;

fn text(value: Option<&Value>) -> String {
    value.and_then(Value::as_str).map(device_text).unwrap_or_default()
}

/// Lane data is written by users' macros as well, so numbers arrive as text too.
fn integer(value: Option<&Value>) -> Option<i64> {
    let value = value?;
    value
        .as_i64()
        .or_else(|| value.as_f64().map(|number| number as i64))
        .or_else(|| value.as_str()?.trim().parse().ok())
}

fn celsius(value: Option<&Value>) -> Option<u16> {
    integer(value).filter(|celsius| (1..=1000).contains(celsius)).map(|celsius| celsius as u16)
}

fn slot(index: usize, material: String, color: &str) -> FilamentSlot {
    FilamentSlot {
        index: index as u8,
        loaded: !material.is_empty(),
        material,
        colors: parse_color(color).into_iter().collect(),
        ..FilamentSlot::default()
    }
}

/// AFC, and everything else that fills Moonraker's shared "lane_data" namespace.
/// Orca: MoonrakerPrinterAgent.cpp::fetch_moonraker_filament_data
fn parse_lanes(result: &Value) -> Option<FilamentUnit> {
    let lanes = result.get("value")?.as_object()?;
    let mut unit = FilamentUnit::new(0, UnitKind::Mmu);
    for lane in lanes.values().take(MAX_SLOTS) {
        let Some(index) =
            lane.get("lane").and_then(Value::as_str).and_then(|lane| lane.trim().parse::<usize>().ok())
        else {
            continue;
        };
        if index >= MAX_SLOTS || unit.slots.iter().any(|slot| slot.index as usize == index) {
            continue;
        }
        let nozzle = celsius(lane.get("nozzle_temp"));
        unit.slots.push(FilamentSlot {
            // Happy Hare stores a number here, which is Spoolman's record and not a filament id.
            preset_id: text(lane.get("filament_id")),
            nozzle_range: nozzle.map(|celsius| (celsius, celsius)),
            bed_celsius: celsius(lane.get("bed_temp")),
            ..slot(index, text(lane.get("material")), &text(lane.get("color")))
        });
    }
    unit.slots.sort_by_key(|slot| slot.index);
    (!unit.slots.is_empty()).then_some(unit)
}

/// Orca: MoonrakerPrinterAgent.cpp::fetch_hh_filament_info
fn parse_happy_hare(status: &Value) -> Option<FilamentUnit> {
    let mmu = status.get("mmu")?;
    let gates = usize::try_from(mmu.get("num_gates")?.as_i64()?).ok()?.min(MAX_SLOTS);
    let at = |name: &str, index: usize| mmu.get(name)?.get(index);
    let mut unit = FilamentUnit::new(0, UnitKind::Mmu);
    for index in 0..gates {
        let mut slot = slot(index, text(at("gate_material", index)), &text(at("gate_color", index)));
        // -1 is unknown, 0 empty, 1 and 2 loaded.
        slot.loaded &= integer(at("gate_status", index)).unwrap_or(0) > 0;
        slot.nozzle_range = celsius(at("gate_temperature", index)).map(|celsius| (celsius, celsius));
        unit.slots.push(slot);
    }
    unit.slots.iter().any(|slot| slot.loaded).then_some(unit)
}

/// Orca: CrealityCfs.cpp::parse_creality_cfs_response
fn parse_cfs(status: &Value) -> Vec<FilamentUnit> {
    let Some(cfs) = status.get("box") else { return Vec::new() };
    let generic = |id: &str| {
        Some(match id {
            "000001" => "PLA",
            "000002" => "ABS",
            "000003" => "PETG",
            "000004" => "TPU",
            "000005" => "ASA",
            "000006" => "PA",
            "000007" => "PC",
            "000008" => "PLA-CF",
            "000009" => "PETG-CF",
            "000010" => "PA-CF",
            _ => return None,
        })
    };
    // Branded spools have other ids, which are named in `[id, colour, [slots], type]` entries.
    let named = |id: &str| {
        let entries = cfs.get("same_material")?.as_array()?;
        let entry = entries.iter().find(|entry| entry.get(0).and_then(Value::as_str) == Some(id))?;
        entry.get(3)?.as_str()
    };
    let mut units = Vec::new();
    for number in 1..=4u8 {
        let Some(tray) = cfs.get(format!("T{number}")) else { continue };
        if tray.get("state").and_then(Value::as_str) != Some("connect") {
            continue;
        }
        let mut unit = FilamentUnit::new(number - 1, UnitKind::Cfs);
        for index in 0..4 {
            let id = text(tray.get("material_type").and_then(|ids| ids.get(index)));
            let material = generic(&id).or_else(|| named(&id)).map(device_text).unwrap_or_default();
            // Six-digit colours have a leading zero.
            let color = text(tray.get("color_value").and_then(|colors| colors.get(index)));
            let color = if color.len() == 7 { color.strip_prefix('0').unwrap_or(&color) } else { &color };
            unit.slots.push(slot(index, material, color));
        }
        units.push(unit);
    }
    units
}

/// Orca: SnapmakerPrinterAgent.cpp::combine_filament_type
fn snapmaker_material(base: &str, kind: &str) -> String {
    let (base, kind) = (base.trim().to_uppercase(), kind.trim().to_uppercase());
    if base.is_empty() {
        return "PLA".into();
    }
    match kind.as_str() {
        "CF" | "GF" => format!("{base}-{kind}"),
        "SNAPSPEED" | "HS" => format!("{base} HIGH SPEED"),
        "SILK" | "WOOD" | "MATTE" | "MARBLE" => format!("{base} {kind}"),
        // Brand names such as "Basic" do not change the material.
        _ => base,
    }
}

/// Orca: SnapmakerPrinterAgent.cpp::fetch_filament_info
fn parse_snapmaker(status: &Value) -> Result<FilamentUnit> {
    let config = status
        .get("print_task_config")
        .ok_or_else(|| Error::Malformed("no filament list in the answer".into()))?;
    let at = |name: &str, index: usize| text(config.get(name).and_then(|list| list.get(index)));
    let present = config.get("filament_exist").and_then(Value::as_array).filter(|list| !list.is_empty());
    let present = present.ok_or_else(|| Error::Malformed("no filament slots in the answer".into()))?;
    let mut unit = FilamentUnit::new(0, UnitKind::ToolHeads);
    for (index, present) in present.iter().take(MAX_SLOTS).enumerate() {
        if present.as_bool() != Some(true) {
            unit.slots.push(FilamentSlot { index: index as u8, ..FilamentSlot::default() });
            continue;
        }
        let material = snapmaker_material(&at("filament_type", index), &at("filament_sub_type", index));
        let mut slot = slot(index, material, &at("filament_color_rgba", index));
        slot.brand = at("filament_vendor", index);
        // Only spools with a tag know their temperatures.
        let tag = status.pointer(&format!("/filament_detect/info/{index}"));
        if let Some(tag) =
            tag.filter(|tag| !matches!(tag.get("VENDOR").and_then(Value::as_str), None | Some("" | "NONE")))
        {
            slot.bed_celsius = celsius(tag.get("BED_TEMP"));
            slot.nozzle_range = celsius(tag.get("FIRST_LAYER_TEMP")).map(|celsius| (celsius, celsius));
        }
        unit.slots.push(slot);
    }
    Ok(unit)
}

/// The numbers Qidi's firmware uses for colours and materials.
#[derive(Default)]
struct QidiTable {
    colors: HashMap<i64, String>,
    materials: HashMap<i64, String>,
}

impl QidiTable {
    /// Orca: QidiPrinterAgent.cpp::parse_ini_section, QidiPrinterAgent.cpp::parse_filament_sections
    fn parse(text: &str) -> Self {
        let mut table = Self::default();
        let mut section = "";
        for line in text.lines().map(str::trim).take(100_000) {
            if let Some(name) = line.strip_prefix('[').and_then(|line| line.strip_suffix(']')) {
                section = name;
                continue;
            }
            let Some((key, value)) = line.split_once('=').filter(|_| !line.starts_with(['#', ';'])) else {
                continue;
            };
            let (key, value) = (key.trim(), value.trim());
            if section == "colordict" {
                if let Ok(index) = key.parse() {
                    table.colors.insert(index, value.to_owned());
                }
            } else if key == "filament"
                && let Some(Ok(index)) = section.strip_prefix("fila").map(str::parse)
            {
                table.materials.insert(index, value.to_owned());
            }
        }
        table
    }
}

/// Orca: QidiPrinterAgent.cpp::normalize_filament_type
fn qidi_material(name: &str) -> String {
    let name = name.trim().to_uppercase();
    let known = ["PLA", "ABS", "PETG", "TPU", "ASA", "PA", "NYLON", "PC", "PVA"]
        .into_iter()
        .find(|kind| name.contains(kind));
    match known {
        Some("NYLON") => "PA".into(),
        Some(kind) => kind.into(),
        None => name,
    }
}

/// The part of a Qidi filament id that names the printer. Orca: QidiPrinterAgent.cpp::infer_series_id
fn qidi_series(model: &str) -> Option<String> {
    let model = model.trim();
    if !model.is_empty() && model.bytes().all(|byte| byte.is_ascii_digit()) {
        return Some(model.to_owned());
    }
    let key: String = model.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_lowercase();
    let series = if key.contains("q2") {
        "1"
    } else if key.contains("xmax") && key.contains('4') {
        "3"
    } else if key.contains("plus") && key.contains('4') {
        "0"
    } else {
        return None;
    };
    Some(series.into())
}

/// Orca: QidiPrinterAgent.cpp::fetch_slot_info
fn parse_qidi(status: &Value, table: &QidiTable, series: Option<&str>) -> Result<Vec<FilamentUnit>> {
    let variables = status.pointer("/save_variables/variables").and_then(Value::as_object);
    let variables = variables.ok_or_else(|| Error::Malformed("no filament slots in the answer".into()))?;
    let boxes =
        variables.get("box_count").map_or(1, |count| integer(Some(count)).unwrap_or(0)).clamp(0, 4) as u8;
    let mut units: Vec<_> = (0..boxes).map(|id| qidi_box(id, status, variables, table, series)).collect();
    // Older firmware does not report the external spool.
    if let Some(extra) = status.pointer("/multi_color_controller/extra") {
        let info = extra.get("filament_info");
        let field = |name: &str| text(info.and_then(|info| info.get(name)));
        let colors = info.and_then(|info| info.get("color_rgb_str")).and_then(Value::as_array);
        let mut spool = slot(0, field("filament_type"), "");
        if spool.loaded {
            spool.brand = qidi_product(&field("vendor_str"), &field("filament_str"));
            spool.colors = colors
                .into_iter()
                .flatten()
                .take(8)
                .filter_map(|color| parse_color(color.as_str()?))
                .collect();
        }
        let mut unit = FilamentUnit::new(255, UnitKind::ExternalSpool);
        unit.slots.push(spool);
        units.push(unit);
    }
    Ok(units)
}

fn qidi_product(vendor: &str, product: &str) -> String {
    if vendor.is_empty() || product.is_empty() { String::new() } else { format!("{vendor} {product}") }
}

fn qidi_box(
    id: u8,
    status: &Value,
    variables: &Map<String, Value>,
    table: &QidiTable,
    series: Option<&str>,
) -> FilamentUnit {
    let mut unit = FilamentUnit::new(id, UnitKind::QidiBox);
    for index in 0..4usize {
        let number = id as usize * 4 + index;
        let button =
            status.get(format!("box_stepper slot{number}")).and_then(|stepper| stepper.get("runout_button"));
        if integer(button) != Some(0) {
            unit.slots.push(FilamentSlot { index: index as u8, ..FilamentSlot::default() });
            continue;
        }
        let variable = |name: &str| variables.get(&format!("{name}_slot{number}"));
        let mut loaded = slot(index, "PLA".into(), "");
        match variable("filament") {
            // Newer firmware stores a material id and describes the spool elsewhere, slot by slot as it is changed.
            Some(Value::String(_)) => {
                let path = format!("/multi_color_controller/box/box{id}_filament_info_{index}_");
                let field = |name: &str| text(status.pointer(&format!("{path}{name}")));
                let material = field("filament_type");
                if !material.is_empty() {
                    loaded.material = material;
                }
                loaded.brand = qidi_product(&field("vendor_str"), &field("filament_str"));
            }
            value => {
                let material = value.map_or(1, |value| integer(Some(value)).unwrap_or(0));
                if let Some(name) = table.materials.get(&material) {
                    loaded.material = qidi_material(&device_text(name));
                }
                if let Some(series) = series.filter(|_| material > 0) {
                    let vendor = (integer(variable("vendor")) == Some(1)) as u8;
                    loaded.preset_id = format!("QD_{series}_{vendor}_{material}");
                }
            }
        }
        loaded.colors = match variable("color") {
            Some(Value::Array(colors)) => {
                colors.iter().take(8).filter_map(|color| parse_color(color.as_str()?)).collect()
            }
            value => {
                let color = table.colors.get(&value.map_or(1, |value| integer(Some(value)).unwrap_or(0)));
                color.and_then(|color| parse_color(color)).into_iter().collect()
            }
        };
        if loaded.colors.is_empty() {
            loaded.colors.push([255; 4]);
        }
        unit.slots.push(loaded);
    }
    unit
}

/// Tells Qidi's firmware which box slot each tool uses. `None` leaves the printer's own choice.
/// Orca: QidiPrinterAgent.cpp::build_tool_slot_script
pub(super) fn qidi_slot_script(spools: &[SpoolChoice]) -> Option<String> {
    const LIMIT: usize = 16;
    let mut external = false;
    let mut lines = Vec::new();
    for spool in spools.iter().filter(|spool| (spool.tool as usize) < LIMIT) {
        let slot = spool.slot.unit as usize * 4 + spool.slot.slot as usize;
        if spool.slot.is_external() {
            external = true;
        } else if slot < LIMIT {
            // The value is read as Python, so the name keeps its own quotes.
            lines.push(format!("SAVE_VARIABLE VARIABLE=value_t{} VALUE=\"'slot{slot}'\"", spool.tool));
        }
    }
    if lines.is_empty() && !external {
        return None;
    }
    // One tool on the external spool turns the box off for all, as on the printer's screen.
    lines.insert(0, format!("SAVE_VARIABLE VARIABLE=enable_box VALUE={}", !external as u8));
    Some(lines.join("\n"))
}

impl Moonraker {
    async fn status_of(&self, objects: &str) -> Result<Value> {
        let mut result = self.result(&format!("printer/objects/query?{objects}")).await?;
        result
            .get_mut("status")
            .map(Value::take)
            .ok_or_else(|| Error::Malformed("no status in the answer".into()))
    }

    /// Asks the known sources in turn. One that names materials wins over one that only knows its lanes.
    /// Orca: MoonrakerPrinterAgent.cpp::fetch_filament_info
    pub(super) async fn klipper_filaments(&self) -> Result<Vec<FilamentUnit>> {
        // A missing object is an HTTP error or an empty answer, depending on the version.
        let missing = |error: Error| match error {
            Error::Http { .. } | Error::Malformed(_) => Ok(Value::Null),
            error => Err(error),
        };
        let lanes = self.result("server/database/item?namespace=lane_data").await.or_else(missing)?;
        let lanes = parse_lanes(&lanes);
        if let Some(lanes) = &lanes
            && lanes.slots.iter().any(|slot| slot.loaded)
        {
            return Ok(vec![lanes.clone()]);
        }
        if let Some(unit) = parse_happy_hare(&self.status_of("mmu").await.or_else(missing)?) {
            return Ok(vec![unit]);
        }
        let units = parse_cfs(&self.status_of("box").await.or_else(missing)?);
        if units.iter().any(|unit| unit.slots.iter().any(|slot| slot.loaded)) {
            return Ok(units);
        }
        Ok(lanes.into_iter().collect())
    }

    pub(super) async fn snapmaker_filaments(&self) -> Result<Vec<FilamentUnit>> {
        Ok(vec![parse_snapmaker(&self.status_of("print_task_config&filament_detect").await?)?])
    }

    pub(super) async fn qidi_filaments(&self) -> Result<Vec<FilamentUnit>> {
        let info = self.info().await?;
        let name = text(info.get("machine_name").or_else(|| info.get("hostname")));
        let series = qidi_series(&name).or_else(|| qidi_series(&self.model));
        // The spelling is the firmware's.
        let table = self.site.send(self.site.get("server/files/config/officiall_filas_list.cfg")?).await?;
        let mut objects = "save_variables=variables&multi_color_controller=box,extra".to_owned();
        for slot in 0..16 {
            objects.push_str(&format!("&box_stepper%20slot{slot}=runout_button"));
        }
        parse_qidi(&self.status_of(&objects).await?, &QidiTable::parse(&table.text()), series.as_deref())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;

    use super::super::tests::printer;
    use super::*;
    use crate::mock::{HttpMock, Reply};
    use crate::printer::{HostKind, Printer};
    use crate::status::SlotId;

    fn materials(unit: &FilamentUnit) -> Vec<(u8, &str)> {
        unit.slots.iter().map(|slot| (slot.index, &*slot.material)).collect()
    }

    #[test]
    fn lanes_are_sorted_and_checked() {
        let unit = parse_lanes(&json!({"value": {
            "lane2": {"lane": "1", "material": "PETG", "color": "#00FF00", "bed_temp": "70", "nozzle_temp": 240, "filament_id": 12},
            "lane1": {"lane": "0", "material": "PLA", "color": "FF0000", "filament_id": "GFL99"},
            "bad": {"lane": "x"}, "worse": 3, "far": {"lane": "9999999"}, "number": {"lane": 2}
        }}))
        .unwrap();
        assert_eq!(materials(&unit), [(0, "PLA"), (1, "PETG")]);
        assert_eq!((&*unit.slots[0].preset_id, &*unit.slots[1].preset_id), ("GFL99", ""));
        assert_eq!((unit.slots[1].bed_celsius, unit.slots[1].nozzle_range), (Some(70), Some((240, 240))));
        assert!(parse_lanes(&json!({"value": []})).is_none());
    }

    #[test]
    fn happy_hare_gates() {
        let unit = parse_happy_hare(
            &json!({"mmu": {"num_gates": 3, "gate_status": [1, 0, 2], "gate_material": ["PLA", "ABS", ""],
            "gate_color": ["ff0000", "", ""], "gate_temperature": [215, 0]}}),
        )
        .unwrap();
        assert_eq!(unit.slots.iter().map(|slot| slot.loaded).collect::<Vec<_>>(), [true, false, false]);
        assert_eq!(unit.slots[0].nozzle_range, Some((215, 215)));
        for nothing in [
            json!({"mmu": {}}),
            json!({"mmu": {"num_gates": -1}}),
            json!({"mmu": {"num_gates": 4}}),
            json!({}),
        ] {
            assert!(parse_happy_hare(&nothing).is_none());
        }
    }

    #[test]
    fn creality_boxes_use_ids_and_fall_back_to_names() {
        let units = parse_cfs(&json!({"box": {
            "same_material": [["005001", "0FF0000", ["T1B"], "PLA"], 5],
            "T1": {"state": "connect", "material_type": ["000003", "005001", "-1"], "color_value": ["00000FF", "0ABCDEF"]},
            "T2": {"state": "None", "material_type": ["000001"]}
        }}));
        assert_eq!(units.len(), 1);
        assert_eq!(materials(&units[0]), [(0, "PETG"), (1, "PLA"), (2, ""), (3, "")]);
        assert_eq!(units[0].slots[1].colors, [[0xAB, 0xCD, 0xEF, 255]]);
    }

    #[test]
    fn snapmaker_materials_combine_type_and_kind() {
        for (base, kind, expected) in [
            ("pla", "", "PLA"),
            ("PLA", "NONE", "PLA"),
            ("PETG", "cf", "PETG-CF"),
            ("PLA", "SnapSpeed", "PLA HIGH SPEED"),
            ("PLA", "Silk", "PLA SILK"),
            ("PLA", "Polylite", "PLA"),
            ("", "CF", "PLA"),
        ] {
            assert_eq!(snapmaker_material(base, kind), expected);
        }
        let unit = parse_snapmaker(&json!({
            "print_task_config": {"filament_exist": [true, false], "filament_type": ["PLA"], "filament_color_rgba": ["11223344"],
                                  "filament_vendor": ["Snapmaker"]},
            "filament_detect": {"info": [{"VENDOR": "Snapmaker", "BED_TEMP": 60, "FIRST_LAYER_TEMP": 220}]}
        }))
        .unwrap();
        assert_eq!(
            (unit.slots[0].bed_celsius, unit.slots[0].colors[0]),
            (Some(60), [0x11, 0x22, 0x33, 0x44])
        );
        assert!(!unit.slots[1].loaded);
        assert!(parse_snapmaker(&json!({})).is_err());
    }

    const TABLE: &str = "[colordict]\n1 = #FAFAFA\n2=#060606\n; 3 = no\n[fila1]\nfilament = PLA Rapido\nvendor = x\n[fila41]\nfilament = PETG Tough\n";

    #[test]
    fn qidi_slots_in_the_old_and_the_new_form() {
        let status = json!({
            "save_variables": {"variables": {"box_count": 1,
                "color_slot0": 2, "filament_slot0": 41, "vendor_slot0": 1,
                "color_slot1": ["#FF0000", "#00FF00"], "filament_slot1": "QID_1",
                "color_slot2": {}, "filament_slot2": null}},
            "box_stepper slot0": {"runout_button": 0},
            "box_stepper slot1": {"runout_button": 0},
            "box_stepper slot2": {"runout_button": 0},
            "box_stepper slot3": {"runout_button": 1},
            "multi_color_controller": {
                "box": {"box0_filament_info_1_filament_type": "PETG-CF", "box0_filament_info_1_vendor_str": "QIDI",
                        "box0_filament_info_1_filament_str": "PETG Tough"},
                "extra": {"filament_info": {"filament_type": " PLA ", "color_rgb_str": ["#010203", ""]}}
            }
        });
        let units = parse_qidi(&status, &QidiTable::parse(TABLE), Some("1")).unwrap();
        let slots = &units[0].slots;
        assert_eq!(
            (&*slots[0].material, &*slots[0].preset_id, slots[0].colors[0]),
            ("PETG", "QD_1_1_41", [6, 6, 6, 255])
        );
        assert_eq!(
            (&*slots[1].material, &*slots[1].brand, slots[1].colors.len()),
            ("PETG-CF", "QIDI PETG Tough", 2)
        );
        assert_eq!((&*slots[2].material, slots[2].colors[0]), ("PLA", [255; 4]));
        assert!(!slots[3].loaded);
        assert_eq!((units[1].id, &*units[1].slots[0].material), (255, "PLA"));
        assert!(parse_qidi(&json!({}), &QidiTable::default(), None).is_err());
    }

    #[test]
    fn qidi_series_come_from_the_model() {
        for (model, series) in [
            ("Q2", Some("1")),
            ("QIDI X-Max 4", Some("3")),
            ("X-Plus 4", Some("0")),
            ("7", Some("7")),
            ("X-Max 3", None),
            ("", None),
        ] {
            assert_eq!(qidi_series(model).as_deref(), series, "{model}");
        }
    }

    #[test]
    fn qidi_scripts_follow_the_touchscreen() {
        let spool = |tool, unit, slot| SpoolChoice {
            tool,
            slot: SlotId { unit, slot },
            material: String::new(),
            color: [0; 4],
            slot_material: String::new(),
            slot_color: [0; 4],
            slot_preset_id: String::new(),
        };
        assert_eq!(qidi_slot_script(&[]), None);
        let script = qidi_slot_script(&[spool(0, 0, 3), spool(2, 255, 0)]).unwrap();
        assert_eq!(
            script,
            "SAVE_VARIABLE VARIABLE=enable_box VALUE=0\nSAVE_VARIABLE VARIABLE=value_t0 VALUE=\"'slot3'\""
        );
        assert_eq!(
            qidi_slot_script(&[spool(0, 254, 0)]).unwrap(),
            "SAVE_VARIABLE VARIABLE=enable_box VALUE=0"
        );
        assert_eq!(qidi_slot_script(&[spool(0, 9, 0)]), None);
    }

    #[tokio::test]
    async fn sources_are_asked_in_order() {
        let http = HttpMock::start(Arc::new(|request| match request.target.as_str() {
            "/server/database/item?namespace=lane_data" => {
                Reply::json(json!({"result": {"value": {"lane1": {"lane": "0", "material": ""}}}}))
            }
            "/printer/objects/query?mmu" => Reply::json(json!({"result": {"status": {}}})),
            _ => Reply::status(400, ""),
        }))
        .await;
        let units = printer(&http, HostKind::Moonraker).filaments().await.unwrap();
        assert_eq!((units.len(), units[0].slots.len()), (1, 1), "the empty lanes are still shown");
        assert_eq!(http.requests().len(), 3);
    }
}
