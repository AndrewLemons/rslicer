//! The small files next to `model_settings.config`, each with one thing about objects or plates. They number objects from
//! one, in the order of the build items.

use std::collections::BTreeMap;
use std::fmt::Write;

use rslicer_config::names::clean_name;
use rslicer_config::template::{to_orca_names, to_our_names};
use rslicer_config::{
    CustomGcode, CustomGcodeItem, CustomGcodeKind, LoadReport, Loader, Lookup, OptionId, ToolMode, keys, text,
};
use rslicer_geometry::glam::DVec3;
use rslicer_mesh::ConnectorKind;
use rslicer_model::{BrimEar, CutGroup, CutRole, HeightRange, Knot, Object, PartConnector, Plate};

use super::settings::merge;
use crate::error::{FormatError, Result};
use crate::number;
use crate::scene::Notes;
use crate::xml::{Element, HEADER, escape, parse};

const MODES: [(&str, ToolMode); 3] = [
    ("SingleExtruder", ToolMode::SingleExtruder),
    ("MultiAsSingle", ToolMode::MultiAsSingle),
    ("MultiExtruder", ToolMode::MultiExtruder),
];

const KINDS: [CustomGcodeKind; 5] = [
    CustomGcodeKind::ColorChange,
    CustomGcodeKind::Pause,
    CustomGcodeKind::ToolChange,
    CustomGcodeKind::Template,
    CustomGcodeKind::Custom,
];

const CONNECTORS: [ConnectorKind; 3] = [ConnectorKind::Plug, ConnectorKind::Dowel, ConnectorKind::Snap];

/// Goes through lines of the form `object_id=1|1.5;2`. Gives the index of the object, counted from zero.
fn lines(data: &[u8], separator: char) -> impl Iterator<Item = (usize, Vec<f64>)> {
    let text = String::from_utf8_lossy(data).into_owned();
    let lines: Vec<_> = text
        .lines()
        .filter_map(|line| {
            let (id, values) = line.trim().split_once('|')?;
            let id: usize = id.split_once('=')?.1.trim().parse().ok()?;
            let values = values.split(separator).map(|v| number::f64(v.as_bytes()).filter(|v| v.is_finite()));
            Some((id.checked_sub(1)?, values.collect::<Option<Vec<_>>>()?))
        })
        .collect();
    lines.into_iter()
}

pub(super) fn read_layer_heights(data: &[u8], objects: &mut [Object], notes: &mut Notes) {
    for (index, values) in lines(data, ';') {
        // Heights must grow, or slicing would never end.
        let knots: Vec<_> = values.as_chunks().0.iter().map(|&[z, height]| Knot { z, height }).collect();
        let is_valid = values.len() > 4 && values.len() % 2 == 0 && knots.is_sorted_by_key(|k| k.z);
        match objects.get_mut(index) {
            Some(object) if is_valid && knots.iter().all(|k| k.height > 0.0) => {
                object.layer_heights = knots.into()
            }
            _ => notes
                .missing("Variable layer heights are damaged and left out", format!("object {}", index + 1)),
        }
    }
}

pub(super) fn write_layer_heights(objects: &[&Object]) -> String {
    let mut out = String::new();
    for (index, object) in objects.iter().enumerate().filter(|(_, o)| o.layer_heights.len() > 1) {
        let values = object.layer_heights.iter().flat_map(|knot| [knot.z, knot.height]);
        let values: Vec<_> = values.map(|v| format!("{v:.6}")).collect();
        let _ = writeln!(out, "object_id={}|{}", index + 1, values.join(";"));
    }
    out
}

pub(super) fn read_brim_ears(data: &[u8], objects: &mut [Object], notes: &mut Notes) {
    const VERSION: &str = "brim_points_format_version=";
    let first = data.split(|c| *c == b'\n').next().unwrap_or_default();
    if let Some(version) = first.strip_prefix(VERSION.as_bytes())
        && version.trim_ascii() != b"0"
    {
        notes.missing("Brim ears are left out, because they are from a newer version", "");
        return;
    }
    for (index, values) in lines(data, ' ') {
        let Some(object) = objects.get_mut(index) else { continue };
        let ears = values.as_chunks().0.iter();
        object.brim_ears =
            ears.map(|&[x, y, z, radius]| BrimEar { position: DVec3::new(x, y, z), radius }).collect();
    }
}

pub(super) fn write_brim_ears(objects: &[&Object]) -> String {
    let mut out = String::new();
    for (index, object) in objects.iter().enumerate().filter(|(_, o)| !o.brim_ears.is_empty()) {
        if out.is_empty() {
            out.push_str("brim_points_format_version=0\n");
        }
        let values = object
            .brim_ears
            .iter()
            .flat_map(|ear| [ear.position.x, ear.position.y, ear.position.z, ear.radius]);
        let values: Vec<_> = values.map(|v| format!("{v:.6}")).collect();
        let _ = writeln!(out, "object_id={}|{}", index + 1, values.join(" "));
    }
    out
}

/// Goes through `<objects><object id>`, with the index of the object counted from zero.
fn objects_in(root: &Element) -> impl Iterator<Item = (usize, &Element)> {
    let objects = root.children.iter().filter(|o| o.name == "object");
    objects.filter_map(|object| Some((object.number::<usize>("id")?.checked_sub(1)?, object)))
}

/// Height ranges of an object, each of which is sliced with settings of its own.
const MAX_RANGES: usize = 1000;

pub(super) fn read_ranges(data: &[u8], objects: &mut [Object], report: &mut LoadReport) -> Result<()> {
    let root = parse(data)?;
    for (index, element) in objects_in(&root) {
        let Some(object) = objects.get_mut(index) else { continue };
        for range in element.all("range") {
            let bound = |name| range.number::<f64>(name).filter(|z| z.is_finite());
            let (Some(from), Some(to)) = (bound("min_z"), bound("max_z")) else { continue };
            let mut loader = Loader::new();
            for option in range.all("option") {
                if let Some(key) = option.attribute("opt_key") {
                    loader.add(key, &option.text);
                }
            }
            let (settings, problems) = loader.finish();
            merge(report, problems);
            if from < to {
                object.height_ranges.push(HeightRange { from, to, settings });
            }
        }
        if object.height_ranges.len() > MAX_RANGES {
            return Err(FormatError::TooLarge("the number of height ranges".into()));
        }
        object.height_ranges.sort_by(|a, b| a.from.total_cmp(&b.from));
    }
    Ok(())
}

pub(super) fn write_ranges(objects: &[&Object]) -> String {
    let mut out = String::new();
    for (index, object) in objects.iter().enumerate().filter(|(_, o)| !o.height_ranges.is_empty()) {
        if out.is_empty() {
            let _ = writeln!(out, "{HEADER}<objects>");
        }
        let _ = writeln!(out, " <object id=\"{}\">", index + 1);
        for range in &object.height_ranges {
            let _ = writeln!(out, "  <range min_z=\"{}\" max_z=\"{}\">", range.from, range.to);
            for (name, id, value) in range.settings.orca_settings() {
                let value = text::format_orca(id.def(), value);
                let _ = writeln!(out, "   <option opt_key=\"{name}\">{}</option>", escape(&value));
            }
            out.push_str("  </range>\n");
        }
        out.push_str(" </object>\n");
    }
    if !out.is_empty() {
        out.push_str("</objects>\n");
    }
    out
}

pub(super) fn read_cuts(data: &[u8], objects: &mut [Object]) -> Result<()> {
    let root = parse(data)?;
    for (index, element) in objects_in(&root) {
        let (Some(object), Some(cut)) = (objects.get_mut(index), element.child("cut_id")) else { continue };
        let count = |name| cut.number::<u32>(name).unwrap_or(0);
        object.cut = cut.number("id").filter(|id| *id != 0).map(|id| CutGroup {
            id,
            pieces: count("check_sum"),
            connectors: count("connectors_cnt"),
        });
        for connector in element.all("connectors").flat_map(|c| c.all("connector")) {
            let part = connector.number::<usize>("volume_id").filter(|part| *part < object.parts.len());
            let kind = connector.number::<usize>("type").and_then(|kind| CONNECTORS.get(kind));
            let (Some(part), Some(kind)) = (part, kind) else { continue };
            let tolerance = |name| connector.number::<f64>(name).filter(|t| t.is_finite()).unwrap_or(0.0);
            let connector = PartConnector {
                kind: *kind,
                radius_tolerance: tolerance("r_tolerance"),
                depth_tolerance: tolerance("h_tolerance"),
            };
            object.parts.at_mut(part).cut = Some(CutRole { from_upper: false, connector: Some(connector) });
        }
    }
    Ok(())
}

pub(super) fn write_cuts(objects: &[&Object]) -> String {
    let mut out = String::new();
    for (index, object) in objects.iter().enumerate() {
        let Some(CutGroup { id, pieces, connectors }) = object.cut else { continue };
        if out.is_empty() {
            let _ = writeln!(out, "{HEADER}<objects>");
        }
        let _ = writeln!(out, " <object id=\"{}\">", index + 1);
        let _ =
            writeln!(out, "  <cut_id id=\"{id}\" check_sum=\"{pieces}\" connectors_cnt=\"{connectors}\"/>");
        let connectors = object.parts.iter().enumerate();
        let connectors: Vec<_> = connectors.filter_map(|(i, part)| Some((i, part.cut?.connector?))).collect();
        if !connectors.is_empty() {
            out.push_str("  <connectors>\n");
            for (part, connector) in connectors {
                let kind = CONNECTORS.iter().position(|kind| *kind == connector.kind).unwrap_or(0);
                let (radius, depth) = (connector.radius_tolerance, connector.depth_tolerance);
                let _ = writeln!(
                    out,
                    "   <connector volume_id=\"{part}\" type=\"{kind}\" r_tolerance=\"{radius}\" h_tolerance=\"{depth}\"/>"
                );
            }
            out.push_str("  </connectors>\n");
        }
        out.push_str(" </object>\n");
    }
    if !out.is_empty() {
        out.push_str("</objects>\n");
    }
    out
}

/// Reads the insertions of the plates, by their number counted from one.
// Orca: bbs_3mf.cpp::_extract_custom_gcode_per_print_z_from_archive
pub(super) fn read_custom_gcode(data: &[u8], notes: &mut Notes) -> Result<BTreeMap<usize, CustomGcode>> {
    let root = parse(data)?;
    let mut read = |element: &Element| {
        let mode = element.child("mode").and_then(|mode| mode.attribute("value"));
        let mode = mode
            .map(|name| MODES.iter().find(|(n, _)| *n == name).map_or(ToolMode::MultiExtruder, |(_, m)| *m));
        let items = element.all("layer").filter_map(|layer| {
            let text = |name| layer.attribute(name).unwrap_or_default();
            let color = text("color");
            let (kind, extra) = match layer.attribute("type") {
                Some(kind) => {
                    let kind = kind.trim().parse::<usize>().ok().and_then(|kind| KINDS.get(kind));
                    let Some(kind) = kind else {
                        let detail = format!("at {} mm", text("top_z"));
                        notes.missing("Something of an unknown kind between the layers is left out", detail);
                        return None;
                    };
                    (*kind, text("extra"))
                }
                // Before the kinds had names, the G-code told what it is.
                None => match text("gcode") {
                    "M600" => (CustomGcodeKind::ColorChange, ""),
                    "M601" => (CustomGcodeKind::Pause, color),
                    "tool_change" => (CustomGcodeKind::ToolChange, ""),
                    gcode => (CustomGcodeKind::Custom, gcode),
                },
            };
            // Nobody sees what others have there.
            let extra = match kind {
                CustomGcodeKind::Custom => to_our_names(extra).into_owned(),
                CustomGcodeKind::Pause => clean_name(extra),
                _ => String::new(),
            };
            Some(CustomGcodeItem {
                print_z: layer
                    .number::<f64>("top_z")
                    .or(layer.number("print_z"))
                    .filter(|z| z.is_finite())?,
                kind,
                extruder: layer.number("extruder").unwrap_or(1),
                color: clean_name(color),
                extra,
            })
        });
        let mut items: Vec<_> = items.collect();
        items.sort_by(|a, b| a.print_z.total_cmp(&b.print_z));
        CustomGcode { mode, items }
    };
    let mut plates = BTreeMap::new();
    for plate in root.all("plate") {
        if let Some(number) = plate.child("plate_info").and_then(|info| info.number("id")) {
            plates.insert(number, read(plate));
        }
    }
    if plates.is_empty() && root.child("layer").is_some() {
        plates.insert(1, read(&root));
    }
    Ok(plates)
}

pub(super) fn write_custom_gcode<'a>(
    plates: impl Iterator<Item = &'a Plate>,
    config: &impl Lookup,
) -> String {
    let mut out = String::new();
    let setting = |id: OptionId| {
        config.value(id).map(|value| text::format_orca(id.def(), value)).unwrap_or_default()
    };
    for (index, plate) in plates.enumerate().filter(|(_, plate)| !plate.custom_gcode.items.is_empty()) {
        if out.is_empty() {
            let _ = writeln!(out, "{HEADER}<custom_gcodes_per_layer>");
        }
        let _ = writeln!(out, "<plate>\n<plate_info id=\"{}\"/>", index + 1);
        for item in &plate.custom_gcode.items {
            let Some(kind) = KINDS.iter().position(|kind| *kind == item.kind) else { continue };
            let extra = match item.kind {
                CustomGcodeKind::Custom => to_orca_names(&item.extra),
                _ => item.extra.as_str().into(),
            };
            let gcode = match item.kind {
                CustomGcodeKind::Pause => setting(keys::GCODE_PAUSE.id),
                CustomGcodeKind::Template => setting(keys::GCODE_CUSTOM.id),
                CustomGcodeKind::ToolChange => "tool_change".into(),
                _ => extra.clone().into_owned(),
            };
            let _ = writeln!(
                out,
                "<layer top_z=\"{}\" type=\"{kind}\" extruder=\"{}\" color=\"{}\" extra=\"{}\" gcode=\"{}\"/>",
                item.print_z,
                item.extruder,
                escape(&item.color),
                escape(&extra),
                escape(&gcode)
            );
        }
        let mode = plate.custom_gcode.effective_mode();
        let mode = MODES.iter().find(|(_, m)| *m == mode).map_or("MultiExtruder", |(name, _)| name);
        let _ = writeln!(out, "<mode value=\"{mode}\"/>\n</plate>");
    }
    if !out.is_empty() {
        out.push_str("</custom_gcodes_per_layer>\n");
    }
    out
}
