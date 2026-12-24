//! What a project tells about its G-code: `slice_info.config` and `filament_sequence.json`.

use std::fmt::Write;

use rslicer_config::names::clean_name;
use rslicer_model::InstanceId;
use serde_json::{Value as Json, json};

use super::settings::{metadata, put};
use crate::error::{FormatError, Result};
use crate::xml::{Element, HEADER, escape, parse};

/// The result of slicing a plate, for lists of files and for printers.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SliceInfo {
    /// Counted from one.
    pub plate: usize,
    /// How Bambu Studio numbers the kinds of extruders and nozzles.
    pub extruder_types: Vec<i32>,
    pub nozzle_volume_types: Vec<i32>,
    pub printer_model: String,
    pub nozzle_diameters: Vec<f64>,
    /// 0 for traditional, 1 for smooth, -1 for none.
    pub timelapse: i32,
    pub seconds: u64,
    pub grams: f64,
    pub first_layer_seconds: f64,
    pub leaves_plate: bool,
    pub has_supports: bool,
    /// Whether objects can be skipped during the print.
    pub has_labels: bool,
    pub has_dynamic_nozzles: bool,
    pub has_filament_switcher: bool,
    /// The extruder of each filament, counted from one.
    pub filament_maps: Vec<i32>,
    pub limit_filament_maps: Vec<u64>,
    pub objects: Vec<SlicedObject>,
    pub filaments: Vec<UsedFilament>,
    pub mixed_filaments: Vec<MixedFilament>,
    pub warnings: Vec<Warning>,
    pub nozzles: Vec<UsedNozzle>,
    pub layer_filaments: Vec<LayerFilaments>,
    /// The order in which filaments are used, layer after layer. Filaments count from zero.
    pub sequence: Sequence,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SlicedObject {
    /// The number of the copy in the G-code.
    pub id: InstanceId,
    /// The name of the copy in the G-code.
    pub name: String,
    pub is_skipped: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct UsedFilament {
    pub slot: usize,
    /// The identity of a filament in the printer, such as `GFA00`.
    pub code: String,
    /// The material.
    pub kind: String,
    pub color: String,
    pub meters: f64,
    pub grams: f64,
    /// The nozzles it is printed with.
    pub nozzles: Vec<i32>,
    pub nozzle_diameter: f64,
    pub nozzle_volume: String,
    pub is_for_objects: bool,
    pub is_for_supports: bool,
}

/// A filament that is printed by alternating between others.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MixedFilament {
    /// Counted from one.
    pub number: usize,
    pub kind: String,
    pub color: String,
    pub components: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Warning {
    /// A name such as `bed_temperature_too_high_than_filament`.
    pub message: String,
    pub level: i32,
    pub code: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct UsedNozzle {
    pub id: i32,
    /// Counted from one.
    pub extruder: i32,
    pub diameter: String,
    pub volume: String,
}

/// Layers that are printed with the same filaments.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LayerFilaments {
    pub slots: Vec<usize>,
    /// First and last layer.
    pub layers: Vec<[u32; 2]>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sequence {
    pub filaments: Vec<usize>,
    pub nozzles: Vec<i32>,
    pub optimal_assignment: Vec<i32>,
}

fn list<T: std::str::FromStr>(text: &str) -> Vec<T> {
    text.split([' ', ',']).filter(|t| !t.is_empty()).filter_map(|t| t.parse().ok()).collect()
}

fn joined<T: ToString>(items: &[T], separator: &str) -> String {
    items.iter().map(T::to_string).collect::<Vec<_>>().join(separator)
}

/// Reads `slice_info.config`.
pub(super) fn read(data: &[u8]) -> Result<Vec<SliceInfo>> {
    let root = parse(data)?;
    root.all("plate").map(read_plate).collect()
}

fn read_plate(element: &Element) -> Result<SliceInfo> {
    let mut info = SliceInfo::default();
    for (key, value) in metadata(element) {
        let number = value.trim().parse::<f64>().ok().filter(|n| n.is_finite()).unwrap_or(0.0);
        let flag = value == "true";
        match key {
            "index" => info.plate = value.trim().parse().unwrap_or(0),
            "extruder_type" => info.extruder_types = list(value),
            "nozzle_volume_type" => info.nozzle_volume_types = list(value),
            "printer_model_id" => info.printer_model = clean_name(value),
            "nozzle_diameters" => info.nozzle_diameters = list(value),
            "timelapse_type" => info.timelapse = number as i32,
            "prediction" => info.seconds = number as u64,
            "weight" => info.grams = number,
            "first_layer_time" => info.first_layer_seconds = number,
            "outside" => info.leaves_plate = flag,
            "support_used" => info.has_supports = flag,
            "label_object_enabled" => info.has_labels = flag,
            "enable_filament_dynamic_map" => info.has_dynamic_nozzles = flag,
            "has_filament_switcher" => info.has_filament_switcher = flag,
            "filament_maps" => info.filament_maps = list(value),
            "limit_filament_maps" => info.limit_filament_maps = list(value),
            _ => {}
        }
    }
    if info.plate == 0 {
        return Err(FormatError::damaged("", "a plate has no valid number"));
    }
    for child in &element.children {
        let text = |name: &str| clean_name(child.attribute(name).unwrap_or_default());
        let number = |name: &str| child.number::<f64>(name).filter(|n| n.is_finite()).unwrap_or(0.0);
        let flag = |name: &str| child.attribute(name) == Some("true");
        match child.name.as_str() {
            "object" => info.objects.push(SlicedObject {
                id: InstanceId(child.number("identify_id").unwrap_or(0)),
                name: text("name"),
                is_skipped: flag("skipped"),
            }),
            "filament" => {
                let Some(slot) = child.number::<usize>("id").and_then(|id| id.checked_sub(1)) else {
                    continue;
                };
                info.filaments.push(UsedFilament {
                    slot,
                    code: text("tray_info_idx"),
                    kind: text("type"),
                    color: text("color"),
                    meters: number("used_m"),
                    grams: number("used_g"),
                    nozzles: list(child.attribute("group_id").unwrap_or_default()),
                    nozzle_diameter: number("nozzle_diameter"),
                    nozzle_volume: text("volume_type"),
                    is_for_objects: flag("used_for_object"),
                    is_for_supports: flag("used_for_support"),
                });
            }
            "mixed_filament" => info.mixed_filaments.push(MixedFilament {
                number: child.number("id").unwrap_or(0),
                kind: text("type"),
                color: text("color"),
                components: text("components"),
            }),
            "warning" => info.warnings.push(Warning {
                message: text("msg"),
                level: number("level") as i32,
                code: text("error_code"),
            }),
            "nozzle" => info.nozzles.push(UsedNozzle {
                id: number("id") as i32,
                extruder: number("extruder_id") as i32,
                diameter: text("nozzle_diameter"),
                volume: text("volume_type"),
            }),
            "layer_filament_lists" => {
                for entry in child.all("layer_filament_list") {
                    let slots = list(entry.attribute("filament_list").unwrap_or_default());
                    let ranges = entry.attribute("layer_ranges").unwrap_or_default().split(',');
                    let layers = ranges.filter_map(|range| list(range).try_into().ok()).collect();
                    info.layer_filaments.push(LayerFilaments { slots, layers });
                }
            }
            _ => {}
        }
    }
    Ok(info)
}

/// Adds the contents of `filament_sequence.json`.
pub(super) fn read_sequences(data: &[u8], plates: &mut [SliceInfo]) {
    let Ok(root) = serde_json::from_slice::<Json>(data) else {
        tracing::warn!("ignoring a damaged list of filament sequences");
        return;
    };
    for plate in plates {
        let entry = &root[format!("plate_{}", plate.plate)];
        let numbers = |name: &str| -> Vec<i32> {
            let items = entry[name].as_array().into_iter().flatten();
            items.filter_map(|n| n.as_i64()?.try_into().ok()).collect()
        };
        plate.sequence = Sequence {
            filaments: numbers("sequence").into_iter().filter_map(|n| usize::try_from(n - 1).ok()).collect(),
            nozzles: numbers("nozzle_sequence"),
            optimal_assignment: numbers("optimal_assignment"),
        };
    }
}

pub(super) fn write_sequences<'a>(plates: impl Iterator<Item = &'a SliceInfo>) -> String {
    let entry = |plate: &SliceInfo| {
        let Sequence { filaments, nozzles, optimal_assignment } = &plate.sequence;
        let filaments: Vec<_> = filaments.iter().map(|slot| slot + 1).collect();
        let value = json!({
            "nozzle_sequence": nozzles, "optimal_assignment": optimal_assignment, "sequence": filaments
        });
        (format!("plate_{}", plate.plate), value)
    };
    Json::Object(plates.map(entry).collect()).to_string()
}

pub(super) fn write<'a>(plates: impl Iterator<Item = &'a SliceInfo>) -> String {
    let mut out = format!(
        "{HEADER}<config>\n  <header>\n    <header_item key=\"X-BBL-Client-Type\" value=\"slicer\"/>\n    \
         <header_item key=\"X-BBL-Client-Version\" value=\"{}\"/>\n    \
         <header_item key=\"OrcaSlicer-Version\" value=\"{}\"/>\n  </header>\n",
        super::STUDIO_VERSION,
        super::ORCA_VERSION
    );
    for plate in plates {
        out.push_str("  <plate>\n");
        write_plate(&mut out, plate);
        out.push_str("  </plate>\n");
    }
    out.push_str("</config>\n");
    out
}

fn write_plate(out: &mut String, plate: &SliceInfo) {
    for (key, value) in [
        ("index", plate.plate.to_string()),
        ("extruder_type", joined(&plate.extruder_types, " ")),
        ("nozzle_volume_type", joined(&plate.nozzle_volume_types, " ")),
        ("printer_model_id", plate.printer_model.clone()),
        ("nozzle_diameters", joined(&plate.nozzle_diameters, ",")),
        ("timelapse_type", plate.timelapse.to_string()),
        ("prediction", plate.seconds.to_string()),
        ("weight", format!("{:.2}", plate.grams)),
        ("first_layer_time", format!("{:.6}", plate.first_layer_seconds)),
        ("outside", plate.leaves_plate.to_string()),
        ("support_used", plate.has_supports.to_string()),
        ("label_object_enabled", plate.has_labels.to_string()),
        ("enable_filament_dynamic_map", plate.has_dynamic_nozzles.to_string()),
        ("has_filament_switcher", plate.has_filament_switcher.to_string()),
        ("filament_maps", joined(&plate.filament_maps, " ")),
    ] {
        put(out, 4, key, &value);
    }
    if !plate.limit_filament_maps.is_empty() {
        put(out, 4, "limit_filament_maps", &joined(&plate.limit_filament_maps, " "));
    }
    for SlicedObject { id, name, is_skipped } in &plate.objects {
        let name = escape(name);
        let _ =
            writeln!(out, "    <object identify_id=\"{}\" name=\"{name}\" skipped=\"{is_skipped}\" />", id.0);
    }
    for f in &plate.filaments {
        let _ = writeln!(
            out,
            "    <filament id=\"{}\" tray_info_idx=\"{}\" type=\"{}\" color=\"{}\" used_m=\"{:.2}\" used_g=\"{:.2}\" \
             group_id=\"{}\" nozzle_diameter=\"{:.2}\" volume_type=\"{}\" used_for_object=\"{}\" used_for_support=\"{}\"/>",
            f.slot + 1,
            escape(&f.code),
            escape(&f.kind),
            escape(&f.color),
            f.meters,
            f.grams,
            joined(&f.nozzles, ","),
            f.nozzle_diameter,
            escape(&f.nozzle_volume),
            f.is_for_objects,
            f.is_for_supports,
        );
    }
    for MixedFilament { number, kind, color, components } in &plate.mixed_filaments {
        let (kind, color, components) = (escape(kind), escape(color), escape(components));
        let _ = writeln!(
            out,
            "    <mixed_filament id=\"{number}\" type=\"{kind}\" color=\"{color}\" components=\"{components}\"/>"
        );
    }
    for Warning { message, level, code } in &plate.warnings {
        let (message, code) = (escape(message), escape(code));
        let _ = writeln!(out, "    <warning msg=\"{message}\" level=\"{level}\" error_code =\"{code}\"  />");
    }
    for UsedNozzle { id, extruder, diameter, volume } in &plate.nozzles {
        let (diameter, volume) = (escape(diameter), escape(volume));
        let _ = writeln!(
            out,
            "    <nozzle id=\"{id}\" extruder_id=\"{extruder}\" nozzle_diameter=\"{diameter}\" volume_type=\"{volume}\"/>"
        );
    }
    if !plate.layer_filaments.is_empty() {
        out.push_str("    <layer_filament_lists>\n");
        for LayerFilaments { slots, layers } in &plate.layer_filaments {
            let layers: Vec<_> = layers.iter().map(|[first, last]| format!("{first} {last}")).collect();
            let _ = writeln!(
                out,
                "      <layer_filament_list filament_list=\"{}\" layer_ranges=\"{}\" />",
                joined(slots, " "),
                layers.join(",")
            );
        }
        out.push_str("    </layer_filament_lists>\n");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_cut() {
        let long = "x".repeat(5000);
        let text = format!(
            "<config><plate><metadata key=\"index\" value=\"1\"/><metadata key=\"printer_model_id\" value=\"{long}\"/>\
             <object identify_id=\"1\" name=\"{long}\"/><filament id=\"1\" type=\"{long}\"/></plate></config>"
        );
        let [plate] = &read(text.as_bytes()).unwrap()[..] else { panic!("there is one plate") };
        for name in [&plate.printer_model, &plate.objects[0].name, &plate.filaments[0].kind] {
            assert_eq!(name.len(), rslicer_config::names::MAX_NAME);
        }
    }
}
