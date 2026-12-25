//! Tells what a project of somebody else does to a printer, compared with the presets that it names.

use std::collections::BTreeMap;

use rslicer_config::names::clean_name;
use rslicer_config::{CustomGcodeKind, DynamicConfig, Harm, Lookup, OptionId, Value, keys, text};
use rslicer_model::Document;
use rslicer_presets::{
    Catalog, Kind, Library, Owner, Preset, ProjectError, Selection, is_beyond, loose_risks, risks,
    trusted_config,
};

use crate::settings::Args;

/// Filaments that only a project knows may get this hot without a word, in °C.
const HOT: f64 = 260.0;

/// Sentences about what a project brings, apart from what the arguments replace.
pub fn warnings(document: &Document, args: &Args) -> Result<Vec<String>, ProjectError> {
    let project = &document.setup.project;
    let mut config = project.clone();
    // Values that the project does not admit to have changed would be updated to those of the presets, but they count
    // here as they are.
    config.remove(keys::DIFFERENT_SETTINGS_TO_SYSTEM);
    let plain = |kind| Preset::default(kind);
    let base = Selection::new(plain(Kind::Printer), plain(Kind::Process), [plain(Kind::Filament)]);
    let selection = Catalog::new(Library::embedded()).complete_project(config, "project", &base)?;
    let risks = risks(&selection);

    let is_replaced = |owner: Owner| match owner {
        Owner::Printer => args.replaces(Kind::Printer),
        Owner::Process => args.replaces(Kind::Process),
        Owner::Filament(_) => args.replaces(Kind::Filament),
        Owner::Project => false,
    };
    let mut commands: Vec<&str> = Vec::new();
    let mut others: BTreeMap<(Harm, &str), String> = BTreeMap::new();
    let mut add = |id: OptionId, harm: Harm, value: &Value, usual: &Value| {
        if args.sets(id) {
            return;
        }
        if harm == Harm::Gcode {
            commands.push(id.key());
        } else {
            let (value, usual) = (short(value), short(usual));
            others.entry((harm, id.key())).or_insert_with(|| format!("{id} ({value}, usually {usual})"));
        }
    };
    let loose = loose_risks(project);
    for risk in risks.found.iter().chain(&loose).filter(|risk| !is_replaced(risk.owner)) {
        add(risk.id, risk.harm, &risk.value, &risk.usual);
    }
    if !args.replaces(Kind::Process) {
        let base = trusted_config(&selection.process);
        for config in own_settings(document) {
            for (id, value) in config.iter() {
                if let Some(harm) = is_beyond(id, value, &*base) {
                    add(id, harm, value, base.value(id).unwrap_or_else(|| id.default_value()));
                }
            }
        }
    }
    commands.sort_unstable();
    commands.dedup();

    let mut texts = Vec::new();
    if let Some(printer) = risks.unknown_printer.filter(|_| !args.replaces(Kind::Printer)) {
        texts.push(format!(
            "only the project knows the printer “{printer}”, so its limits and its G-code are those of the project"
        ));
    }
    for filament in risks.strangers.iter().filter(|_| !args.replaces(Kind::Filament)) {
        if filament.hottest > HOT {
            let (name, hottest) = (&filament.name, filament.hottest);
            texts
                .push(format!("only the project knows the filament “{name}”, which gets up to {hottest} °C"));
        }
    }
    if !commands.is_empty() {
        let commands = commands.join(", ");
        texts.push(format!("the project has other G-code than the presets that it names: {commands}"));
    }
    if !others.is_empty() {
        let others = others.into_values().collect::<Vec<_>>().join(", ");
        texts.push(format!("the project goes further than the presets that it names: {others}"));
    }
    let mut insertions = document.plates.iter().flat_map(|plate| &plate.custom_gcode.items);
    if insertions.any(|item| item.kind == CustomGcodeKind::Custom && !item.extra.trim().is_empty()) {
        texts.push("the project has G-code between layers".into());
    }
    Ok(texts)
}

/// The settings of objects, parts and height ranges.
fn own_settings(document: &Document) -> impl Iterator<Item = &DynamicConfig> {
    document.objects.iter().flat_map(|object| {
        let parts = object.parts.iter().map(|part| &part.settings);
        let ranges = object.height_ranges.iter().map(|range| &range.settings);
        [&object.settings].into_iter().chain(parts).chain(ranges)
    })
}

fn short(value: &Value) -> String {
    const MOST: usize = 40;
    let text = clean_name(&text::format_value(value));
    if text.chars().count() <= MOST {
        return if text.is_empty() { "nothing".into() } else { text };
    }
    text.chars().take(MOST - 1).chain(['…']).collect()
}

#[cfg(test)]
mod tests {
    use rslicer_config::CustomGcodeItem;

    use super::*;

    fn project(changes: &[(&str, &str)]) -> Document {
        let library = Library::embedded();
        let preset = |kind, name| Preset::from_system(library.find(kind, name).unwrap()).unwrap();
        let selection = Selection::new(
            preset(Kind::Printer, "Bambu Lab P1S 0.4 nozzle"),
            preset(Kind::Process, "0.20mm Standard @BBL X1C"),
            [preset(Kind::Filament, "Bambu PLA Basic @BBL X1C")],
        );
        let mut document = Document::default();
        document.setup.edit().project = selection.full_config();
        for (key, value) in changes {
            document.setup.edit().project.set_text(OptionId::from_key(key).unwrap(), value).unwrap();
        }
        document.add_plate();
        document
    }

    fn told(document: &Document, set: &[(&str, &str)]) -> String {
        warnings(document, &Args::with(set)).unwrap().join("\n")
    }

    #[test]
    fn harmful_settings_of_projects_are_named() {
        for honest in [
            &[][..],
            &[("nozzle_temperature", "230"), ("wall_loops", "5"), ("retraction_length", "1")],
            &[("textured_plate_temp", "70"), ("filament_colour", "#FF0000"), ("curr_bed_type", "Cool Plate")],
        ] {
            assert_eq!(told(&project(honest), &[]), "", "{honest:?}");
        }
        for (key, value) in [
            ("nozzle_temperature_range_high", "480"),
            ("standby_temperature_delta", "250"),
            ("filament_flush_temp", "480"),
            ("extruder_offset", "-140x-140"),
            ("start_end_points", "900x900"),
            ("nozzle_height", "1000"),
            ("extruder_clearance_radius", "1"),
            ("retraction_length", "900"),
            ("filament_retraction_length", "900"),
            ("machine_max_speed_z", "9999"),
            ("machine_start_gcode", "M104 S400"),
            ("machine_end_gcode", ""),
            ("gcode_flavor", "marlin2"),
            ("fan_max_speed", "0"),
            ("print_flow_ratio", "2"),
            ("z_offset", "-0.9"),
        ] {
            let mut document = project(&[(key, value)]);
            // It does not matter what the file says about its changes.
            let text = told(&document, &[]);
            assert!(text.contains(key) && text.lines().count() == 1, "{key}: {text}");
            document
                .setup
                .edit()
                .project
                .set_text(keys::DIFFERENT_SETTINGS_TO_SYSTEM.id, "wall_loops;;")
                .unwrap();
            assert!(told(&document, &[]).contains(key), "{key}");
            // Typed by the user.
            assert_eq!(told(&document, &[(key, value)]), "", "{key}");
        }
    }

    #[test]
    fn unknown_printers_and_insertions_are_named() {
        let document = project(&[("printer_settings_id", "Mine"), ("machine_max_speed_z", "9999")]);
        assert!(told(&document, &[]).contains("the printer “Mine"));
        let hot = project(&[("filament_settings_id", "Hot"), ("nozzle_temperature_range_high", "480")]);
        assert!(told(&hot, &[]).contains("up to 480 °C"));

        let mut document = project(&[]);
        let item = CustomGcodeItem {
            kind: CustomGcodeKind::Custom,
            extra: "M104 S400".into(),
            ..CustomGcodeItem::default()
        };
        document.plates.at_mut(0).custom_gcode.items.push(item);
        assert_eq!(told(&document, &[]), "the project has G-code between layers");
    }
}
