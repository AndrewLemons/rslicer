//! `model_settings.config`: names, kinds and settings of objects and parts, and the plates.

use std::fmt::Write;
use std::path::Path;
use std::sync::Arc;

use rslicer_config::names::clean_name;
use rslicer_config::{DynamicConfig, LoadReport, Loader, OptionId, Problem, keys, text};
use rslicer_emboss::MAX_CHARS;
use rslicer_geometry::glam::{DAffine3, DVec3};
use rslicer_model::{
    Emboss, EmbossShape, Object, Origin, Part, PartKind, Plate, SeamModifier, Shared, SvgFile, TextStyle,
    Trial, Unit,
};

use super::model::transform;
use crate::number;
use crate::scene::Notes;
use crate::xml::{Element, escape};

/// Unknown options that are listed.
const MAX_UNKNOWN: usize = 1000;
const SEAM_KIND: &str = "precise_seam_type";
/// Settings of seam modifiers do nothing, but come back when the part becomes something else.
const SEAM_SETTING: &str = "precise_seam_config:";
pub(super) const TEXTURE: &str = "texture_displacement";

const KINDS: [(&str, PartKind); 11] = [
    ("normal_part", PartKind::Solid),
    ("negative_part", PartKind::Negative),
    ("modifier_part", PartKind::Modifier),
    ("support_enforcer", PartKind::SupportEnforcer),
    ("support_blocker", PartKind::SupportBlocker),
    ("precise_seam_center", PartKind::Seam(SeamModifier::Center)),
    ("precise_seam_left", PartKind::Seam(SeamModifier::Left)),
    ("precise_seam_right", PartKind::Seam(SeamModifier::Right)),
    ("precise_seam_enforced", PartKind::Seam(SeamModifier::Enforced)),
    ("precise_seam_blocked", PartKind::Seam(SeamModifier::Blocked)),
    ("precise_seam_neutral", PartKind::Seam(SeamModifier::Neutral)),
];

// Orca: Model.cpp::ModelVolume::type_from_string. The capitalized names are those of PrusaSlicer.
fn kind_from(name: &str) -> PartKind {
    let known = KINDS.iter().find(|(key, _)| *key == name).map(|(_, kind)| *kind);
    known.unwrap_or(match name {
        "NegativeVolume" => PartKind::Negative,
        "ParameterModifier" => PartKind::Modifier,
        "SupportEnforcer" => PartKind::SupportEnforcer,
        "SupportBlocker" => PartKind::SupportBlocker,
        _ => PartKind::Solid,
    })
}

fn kind_name(kind: PartKind) -> &'static str {
    KINDS.iter().find(|(_, k)| *k == kind).map_or("normal_part", |(name, _)| name)
}

/// The `metadata` elements in an element.
pub(super) fn metadata(element: &Element) -> impl Iterator<Item = (&str, &str)> + Clone {
    let entries = element.children.iter().filter(|child| child.name == "metadata");
    entries.filter_map(|entry| Some((entry.attribute("key")?, entry.attribute("value").unwrap_or_default())))
}

pub(super) fn merge(report: &mut LoadReport, more: LoadReport) {
    for key in more.unknown {
        if report.unknown.len() < MAX_UNKNOWN && !report.unknown.contains(&key) {
            report.unknown.push(key);
        }
    }
    report.substituted.extend(more.substituted);
    report.invalid.extend(more.invalid);
}

/// Takes over the settings of an object, apart from its parts.
pub(super) fn read_object(element: &Element, object: &mut Object, report: &mut LoadReport) {
    let mut loader = Loader::new();
    for (key, value) in metadata(element) {
        match key {
            "name" => object.name = clean_name(value),
            "module" => object.module = clean_name(value),
            _ => loader.add(key, value),
        }
    }
    let (settings, problems) = loader.finish();
    object.settings = settings;
    merge(report, problems);
    if let Some(value) = element.attribute("auto_drop") {
        object.floats = value.trim() == "0";
    }
}

/// Takes over what is said about a part. Its geometry stays as it is.
// Orca: bbs_3mf.cpp::_generate_volumes_new
pub(super) fn read_part(element: &Element, part: &mut Part, report: &mut LoadReport, notes: &mut Notes) {
    part.kind = element.attribute("subtype").map_or(PartKind::Solid, kind_from);
    let mut loader = Loader::new();
    let mut dormant = Vec::new();
    let mut seam = None;
    let number = |text: &str| number::f64(text.as_bytes()).filter(|n| n.is_finite()).unwrap_or(0.0);
    let origin = &mut part.origin;
    for (key, value) in metadata(element) {
        match key {
            "name" => part.name = clean_name(value),
            // From older versions.
            "volume_type" | "part_type" => part.kind = kind_from(value),
            "modifier" if value == "1" => part.kind = PartKind::Modifier,
            "modifier" | "matrix" | "mesh_shared" | TEXTURE => {}
            SEAM_KIND => seam = Some(kind_from(value)),
            "source_file" if !value.is_empty() => origin.file = Some(Arc::from(Path::new(value))),
            "source_file" => {}
            "source_object_id" => origin.object = value.trim().parse().ok(),
            "source_volume_id" => origin.part = value.trim().parse().ok(),
            "source_offset_x" => origin.offset.x = number(value),
            "source_offset_y" => origin.offset.y = number(value),
            "source_offset_z" => origin.offset.z = number(value),
            "source_in_inches" if value == "1" => origin.unit = Unit::Inch,
            "source_in_meters" if value == "1" => origin.unit = Unit::Meter,
            "source_in_inches" | "source_in_meters" => {}
            _ => match key.strip_prefix(SEAM_SETTING) {
                Some(key) => dormant.push((key, value)),
                None => loader.add(key, value),
            },
        }
    }
    if let (PartKind::Modifier, Some(kind @ PartKind::Seam(_))) = (part.kind, seam) {
        part.kind = kind;
    }
    if matches!(part.kind, PartKind::Seam(_)) {
        dormant.into_iter().for_each(|(key, value)| loader.add(key, value));
    }
    let (settings, problems) = loader.finish();
    part.settings = settings;
    merge(report, problems);
    part.emboss = read_emboss(element, notes).map(|mut emboss| {
        // The reference moves meshes to their center as it reads them, and expects this in the correction.
        let to_center = DAffine3::from_translation(-part.mesh.bounds().center().as_dvec3());
        let correction = emboss.shape.correction.map(|c| c * to_center);
        emboss.shape.correction = correction.filter(|c| !c.abs_diff_eq(DAffine3::IDENTITY, 1e-5));
        Shared::new(emboss)
    });
}

fn read_emboss(part: &Element, notes: &mut Notes) -> Option<Emboss> {
    let shape = part.child("slic3rpe:shape");
    let text = part.child("slic3rpe:text");
    // Older versions had both in one element.
    let source = shape.or(text)?;
    let flag = |name| source.attribute(name).is_some_and(|v| v.trim() == "1");
    let positive = |name| source.number::<f64>(name).filter(|n| n.is_finite() && *n != 0.0);
    let entry = source.attribute("filepath3mf").unwrap_or_default().to_owned();
    let path = source.attribute("filepath").unwrap_or_default().to_owned();
    let shape = EmbossShape {
        scale: positive("scale").unwrap_or(1.0),
        depth: positive("depth").unwrap_or(10.0),
        on_surface: flag("use_surface"),
        is_healed: !flag("unhealed"),
        file: (!entry.is_empty() || !path.is_empty()).then_some(SvgFile { path, entry, data: None }),
        correction: source.attribute("transform").and_then(|t| transform(t, 1.0)),
    };
    Some(Emboss { shape, text: text.map(|text| read_text(text, notes)) })
}

// Orca: bbs_3mf.cpp::TextConfigurationSerialization::read
fn read_text(element: &Element, notes: &mut Notes) -> TextStyle {
    // An editor shows it before anything measures how large it gets.
    let text = |name: &str| {
        let whole = element.attribute(name).unwrap_or_default();
        whole.char_indices().nth(MAX_CHARS).map_or(whole, |(end, _)| &whole[..end]).to_owned()
    };
    if element.attribute("text").is_some_and(|whole| whole.len() > text("text").len()) {
        notes.missing("A text is too long, and its end is left out", text("text"));
    }
    let some_text = |name: &str| Some(clean_name(&text(name))).filter(|t| !t.is_empty());
    let some = |name: &str| element.number::<i32>(name).filter(|n| *n != 0);
    let number = |name: &str| element.number::<f64>(name).filter(|n| n.is_finite());
    let align = |name: &str, names: [&str; 3]| {
        let value = element.attribute(name).unwrap_or_default();
        let index = names.iter().position(|n| *n == value).map(|i| i as u8);
        index.or(value.parse().ok().filter(|n| *n < 3)).unwrap_or(1)
    };
    TextStyle {
        text: text("text"),
        name: clean_name(&text("style_name")),
        font: text("font_descriptor"),
        font_kind: text("font_descriptor_type"),
        size: number("line_height").unwrap_or(10.0),
        char_gap: some("char_gap"),
        line_gap: some("line_gap"),
        boldness: number("boldness").filter(|n| *n != 0.0),
        skew: number("skew").filter(|n| *n != 0.0),
        per_glyph: element.attribute("per_glyph") == Some("1"),
        align: [
            align("horizontal", ["left", "center", "right"]),
            align("vertical", ["top", "middle", "bottom"]),
        ],
        collection: element.number::<u32>("collection").filter(|n| *n > 0),
        family: some_text("family"),
        face: some_text("face_name"),
        style: some_text("style"),
        weight: some_text("weight"),
        shaping: some_text("shaping"),
        variations: some_text("variations"),
    }
}

/// The settings of a plate and the names that they have in the file.
const PLATE_SETTINGS: [(&str, OptionId); 12] = [
    ("bed_type", keys::BED_TYPE.id),
    ("print_sequence", keys::SEQUENCE_MODE.id),
    ("first_layer_print_sequence", keys::PROJECT_FIRST_LAYER_FILAMENT_ORDER.id),
    ("other_layers_print_sequence", keys::PROJECT_OTHER_LAYERS_FILAMENT_ORDER.id),
    ("other_layers_print_sequence_nums", keys::PROJECT_OTHER_LAYERS_FILAMENT_ORDER_COUNT.id),
    ("spiral_mode", keys::SPIRAL_VASE_ENABLED.id),
    ("skirt_start_angle", keys::SKIRT_START_ANGLE.id),
    ("imex_parallel_mode", keys::INDEPENDENT_EXTRUDERS_MODE.id),
    ("imex_head_filament_map", keys::INDEPENDENT_EXTRUDERS_HEAD_FILAMENT_MAP.id),
    ("filament_map_mode", keys::PROJECT_FILAMENT_ASSIGNMENT.id),
    ("filament_maps", keys::PROJECT_FILAMENT_TO_EXTRUDER.id),
    ("filament_volume_maps", keys::PROJECT_FILAMENT_TO_NOZZLE_FLOW.id),
];

/// Whether every plate can have this setting.
pub(super) fn is_of_plates(id: OptionId) -> bool {
    PLATE_SETTINGS.iter().any(|(_, other)| *other == id)
}

/// Of our own, for a plate for calibration: how to read it, and settings that only we allow on a plate. Without these the
/// print would not match what it says about itself. The reference ignores them. Nothing shows them, so only those are read
/// that the test needs.
const TRIAL: &str = "rslicer:calibration";
const OWN_SETTING: &str = "rslicer:setting:";

/// The mode of printers with several heads in which only one prints. It is not written.
const SINGLE_HEAD: &str = "primary";

/// Takes over the name, lock and settings of a plate.
// Orca: bbs_3mf.cpp::_handle_start_config_metadata
pub(super) fn read_plate(element: &Element, plate: &mut Plate, report: &mut LoadReport) {
    let note = metadata(element).find(|(key, _)| *key == TRIAL).map(|(_, text)| text);
    plate.trial = note.and_then(Trial::from_text);
    if note.is_some() && plate.trial.is_none() {
        refuse(report, TRIAL);
    }
    for (key, value) in metadata(element) {
        // A slip in the names of the first versions with several heads.
        let key = if key == "ixex_parallel_mode" { "imex_parallel_mode" } else { key };
        match key {
            "plater_name" => plate.name = clean_name(value),
            "locked" => plate.locked = matches!(value, "true" | "1"),
            _ => {}
        }
        if let Some(name) = key.strip_prefix(OWN_SETTING) {
            read_own(name, value, plate, report);
            continue;
        }
        let Some((_, id)) = PLATE_SETTINGS.iter().find(|(name, _)| *name == key) else { continue };
        let value = match key {
            "bed_type" if value == "SuperTack Plate" => "Supertack Plate".into(),
            "filament_map_mode" if value == "Auto" => continue,
            _ if value.is_empty() => continue,
            "skirt_start_angle" => match number::f64(value.as_bytes()) {
                Some(angle) => angle.clamp(-180.0, 180.0).to_string(),
                None => continue,
            },
            "filament_maps" => list(value, |n| n.max(1)),
            "filament_volume_maps" => list(value, |n| if (0..=1).contains(&n) { n } else { 0 }),
            "first_layer_print_sequence" | "other_layers_print_sequence" => list(value, |n| n),
            _ => value.to_owned(),
        };
        if plate.settings.set_orca_text(*id, &value).is_err() {
            report.invalid.push(Problem { id: *id, text: clean_name(&value) });
        }
    }
}

/// Takes over a setting that a test print has on its plate.
fn read_own(name: &str, value: &str, plate: &mut Plate, report: &mut LoadReport) {
    let Some(id) = OptionId::from_path(name) else { return refuse(report, name) };
    let mut read = DynamicConfig::new();
    let is_fine =
        read.set_text(id, value).is_ok() && plate.trial.as_ref().is_some_and(|trial| trial.allows(id, &read));
    if is_fine {
        plate.settings.apply(&read);
    } else if !report.invalid.iter().any(|known| known.id == id) {
        report.invalid.push(Problem { id, text: clean_name(value) });
    }
}

/// Notes something that is left out and is no setting.
fn refuse(report: &mut LoadReport, name: &str) {
    const MOST: usize = 100;
    let name = clean_name(name);
    if report.unknown.len() < MOST && !report.unknown.contains(&name) {
        report.unknown.push(name);
    }
}

fn list(text: &str, change: impl Fn(i32) -> i32) -> String {
    let items = text.split_ascii_whitespace().filter_map(|n| n.parse().ok()).map(|n| change(n).to_string());
    items.collect::<Vec<_>>().join(",")
}

/// Writes `<metadata key value/>`.
pub(super) fn put(out: &mut String, indent: usize, key: &str, value: &str) {
    let _ = writeln!(out, "{:indent$}<metadata key=\"{}\" value=\"{}\"/>", "", escape(key), escape(value));
}

fn put_settings(out: &mut String, indent: usize, settings: &DynamicConfig, prefix: &str) {
    for (name, id, value) in settings.orca_settings() {
        put(out, indent, &format!("{prefix}{name}"), &text::format_orca(id.def(), value));
    }
}

/// Twelve numbers, column by column.
pub(super) fn transform_text(transform: &DAffine3) -> String {
    let values = transform.to_cols_array();
    values.map(|v| (v + 0.0).to_string()).join(" ")
}

/// Writes an object. Parts have a number in the package and possibly the name of a file with their texture data.
pub(super) fn write_object(out: &mut String, object: &Object, id: u32, parts: &[(u32, Option<String>)]) {
    let drops = !object.floats as u8;
    let _ = writeln!(out, "  <object id=\"{id}\" auto_drop=\"{drops}\">");
    if !object.name.is_empty() {
        put(out, 4, "name", &object.name);
    }
    if !object.module.is_empty() {
        put(out, 4, "module", &object.module);
    }
    put_settings(out, 4, &object.settings, "");
    for (part, (id, texture)) in object.parts.iter().zip(parts) {
        write_part(out, part, *id, texture.as_deref());
    }
    out.push_str("  </object>\n");
}

fn write_part(out: &mut String, part: &Part, id: u32, texture: Option<&str>) {
    let is_seam = matches!(part.kind, PartKind::Seam(_));
    // Programs that do not know seam modifiers see a modifier that changes nothing.
    let kind = if is_seam { PartKind::Modifier } else { part.kind };
    let _ = writeln!(out, "    <part id=\"{id}\" subtype=\"{}\">", kind_name(kind));
    if is_seam {
        put(out, 6, SEAM_KIND, kind_name(part.kind));
    }
    if !part.name.is_empty() {
        put(out, 6, "name", &part.name);
    }
    let rows = part.transform.matrix3.transpose().to_cols_array_2d();
    let matrix = rows.iter().zip(part.transform.translation.to_array());
    let matrix = matrix.map(|([x, y, z], w)| format!("{} {} {} {} ", x + 0.0, y + 0.0, z + 0.0, w + 0.0));
    put(out, 6, "matrix", &(matrix.collect::<String>() + "0 0 0 1"));

    let Origin { file, object, part: index, offset, unit } = &part.origin;
    if let Some(file) = file {
        // The folders on somebody's computer are nobody else's business.
        let name = file.file_name().unwrap_or(file.as_os_str()).to_string_lossy();
        put(out, 6, "source_file", &name);
        put(out, 6, "source_object_id", &object.map_or(-1, i64::from).to_string());
        put(out, 6, "source_volume_id", &index.map_or(-1, i64::from).to_string());
        for (axis, value) in ["x", "y", "z"].into_iter().zip(offset.to_array()) {
            put(out, 6, &format!("source_offset_{axis}"), &value.to_string());
        }
    }
    match unit {
        Unit::Millimeter => {}
        Unit::Inch => put(out, 6, "source_in_inches", "1"),
        Unit::Meter => put(out, 6, "source_in_meters", "1"),
    }
    put_settings(out, 6, &part.settings, if is_seam { SEAM_SETTING } else { "" });
    if let Some(emboss) = &part.emboss {
        write_shape(out, &emboss.shape, part.mesh.bounds().center().as_dvec3());
    }
    if let Some(texture) = texture {
        put(out, 6, TEXTURE, texture);
    }
    if let Some(text) = part.emboss.as_ref().and_then(|emboss| emboss.text.as_ref()) {
        write_text(out, text);
    }
    out.push_str(
        "      <mesh_stat edges_fixed=\"0\" degenerate_facets=\"0\" facets_removed=\"0\" facets_reversed=\"0\" \
         backwards_edges=\"0\"/>\n    </part>\n",
    );
}

fn write_shape(out: &mut String, shape: &EmbossShape, center: DVec3) {
    out.push_str("      <slic3rpe:shape ");
    if let Some(file) = shape.file.as_ref().filter(|f| !f.entry.is_empty()) {
        if !file.path.is_empty() {
            let name = file.path.rsplit(['/', '\\']).next().unwrap_or_default();
            let _ = write!(out, "filepath=\"{}\" ", escape(name));
        }
        let _ = write!(out, "filepath3mf=\"{}\" ", escape(&file.entry));
    }
    let _ = write!(out, "scale=\"{}\" ", shape.scale);
    if !shape.is_healed {
        out.push_str("unhealed=\"1\" ");
    }
    let _ = write!(out, "depth=\"{}\" ", shape.depth);
    if shape.on_surface {
        out.push_str("use_surface=\"1\" ");
    }
    let correction = shape.correction.unwrap_or(DAffine3::IDENTITY) * DAffine3::from_translation(center);
    let _ = writeln!(out, "transform=\"{}\" />", transform_text(&correction));
}

fn write_text(out: &mut String, text: &TextStyle) {
    let mut put = |name: &str, value: Option<String>| {
        if let Some(value) = value {
            let _ = write!(out, "{name}=\"{}\" ", escape(&value));
        }
    };
    let named = |index: u8, names: [&str; 3]| names.get(index as usize).map(|name| (*name).to_owned());
    put("      <slic3rpe:text text", Some(text.text.clone()));
    put("style_name", Some(text.name.clone()));
    put("font_descriptor", Some(text.font.clone()));
    put("font_descriptor_type", Some(text.font_kind.clone()));
    put("char_gap", text.char_gap.map(|n| n.to_string()));
    put("line_gap", text.line_gap.map(|n| n.to_string()));
    put("line_height", Some(text.size.to_string()));
    put("boldness", text.boldness.map(|n| n.to_string()));
    put("skew", text.skew.map(|n| n.to_string()));
    put("per_glyph", text.per_glyph.then(|| "1".into()));
    put("horizontal", named(text.align[0], ["left", "center", "right"]));
    put("vertical", named(text.align[1], ["top", "middle", "bottom"]));
    put("collection", text.collection.map(|n| n.to_string()));
    put("family", text.family.clone());
    put("face_name", text.face.clone());
    put("style", text.style.clone());
    put("weight", text.weight.clone());
    // Of our own. The reference ignores them.
    put("shaping", text.shaping.clone());
    put("variations", text.variations.clone());
    out.push_str("/>\n");
}

/// Writes the name, lock and settings of a plate.
pub(super) fn write_plate(out: &mut String, plate: &Plate, number: usize) {
    put(out, 4, "plater_id", &number.to_string());
    put(out, 4, "plater_name", &plate.name);
    put(out, 4, "locked", if plate.locked { "true" } else { "false" });
    let has_mode = plate.settings.text(keys::PROJECT_FILAMENT_ASSIGNMENT.id).is_some();
    for (key, id) in PLATE_SETTINGS {
        let Some(text) = plate.settings.orca_text(id) else { continue };
        let is_used = match key {
            "imex_parallel_mode" => !text.is_empty() && text != SINGLE_HEAD,
            "imex_head_filament_map" => !text.is_empty(),
            "filament_maps" | "filament_volume_maps" => has_mode,
            _ => true,
        };
        if is_used {
            let text = match text.as_str() {
                "0" if key == "spiral_mode" => "false".into(),
                "1" if key == "spiral_mode" => "true".into(),
                _ if id.def().is_list => text.replace(',', " "),
                _ => text,
            };
            put(out, 4, key, &text);
        }
    }
    let Some(trial) = &plate.trial else { return };
    put(out, 4, TRIAL, &trial.to_text());
    for id in plate.settings.ids().filter(|id| trial.allows(*id, &plate.settings)) {
        // These have names of their own.
        if PLATE_SETTINGS.iter().any(|(_, known)| *known == id) {
            continue;
        }
        if let Some(text) = plate.settings.text(id) {
            put(out, 4, &format!("{OWN_SETTING}{}", id.path()), &text);
        }
    }
}
