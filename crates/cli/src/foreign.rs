//! Tells what a project of somebody else does to a printer, compared with the presets that it names.

use std::collections::BTreeMap;

use rslicer_config::names::clean_name;
use rslicer_config::{CustomGcodeKind, DynamicConfig, Harm, Lookup, OptionId, Value, keys, text};
use rslicer_model::Document;
use rslicer_orca::{
    Catalog, ForeignPrinter, Kind, Library, Owner, Preset, ProjectError, Risk, Selection, combined_risks,
    follow_undeclared, is_beyond, loose_risks, risks, trusted, trusted_config,
};

use crate::settings::Args;

/// Filaments that only a project knows may get this hot without a word, in °C.
const HOT: f64 = 260.0;

/// The presets of a project, with its values except where it may only be older than the presets. Also says which values that
/// are.
fn open(project: &DynamicConfig) -> Result<(Selection, Vec<Risk>), ProjectError> {
    let mut config = project.clone();
    // With it, all values that the project does not declare would be updated to those of the presets.
    config.remove(keys::DIFFERENT_SETTINGS_TO_SYSTEM);
    let plain = |kind| Preset::default(kind);
    let base = Selection::new(plain(Kind::Printer), plain(Kind::Process), [plain(Kind::Filament)]);
    let mut selection = Catalog::new(Library::embedded()).complete_project(config, "project", &base)?;
    let followed = follow_undeclared(&mut selection, project);
    Ok((selection, followed))
}

/// The settings of a project as they were saved, except where [`follow_undeclared`] has the presets decide.
pub fn settings(project: &DynamicConfig) -> Result<DynamicConfig, ProjectError> {
    let mut config = project.clone();
    let (selection, followed) = open(project)?;
    if followed.is_empty() {
        return Ok(config);
    }
    let presets = selection.full_config();
    let length = |config: &DynamicConfig, id| config.value(id).and_then(Value::list_len);
    if followed.iter().all(|risk| length(&config, risk.id) == length(&presets, risk.id)) {
        config.apply_only(&presets, followed.iter().map(|risk| risk.id));
    } else {
        // The preset has values for other variants of nozzles by now, so the lists that tell them apart have to change too.
        config.apply(&presets);
    }
    Ok(config)
}

/// Sentences about what a project brings, apart from what the arguments replace.
pub fn warnings(document: &Document, args: &Args) -> Result<Vec<String>, ProjectError> {
    let project = &document.profiles.project;
    let (selection, followed) = open(project)?;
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
        for settings in own_settings(document) {
            for (id, value) in settings.iter().take(1).flat_map(|own| own.iter()) {
                if let Some(harm) = is_beyond(id, value, &*base) {
                    add(id, harm, value, base.value(id).unwrap_or_else(|| id.default_value()));
                }
            }
            for risk in combined_risks(&settings, &selection) {
                add(risk.id, risk.harm, &risk.value, &risk.usual);
            }
        }
    }
    // Plates can change settings of all presets.
    let mut usual = trusted_config(&selection.printer).into_owned();
    usual.apply(&trusted_config(&selection.process));
    for filament in &selection.filaments {
        usual.apply(&trusted_config(filament));
    }
    for plate in &document.plates {
        // What a test print needs does no harm, apart from heat.
        let is_test = |id: OptionId| {
            let trial = plate.trial.as_ref().filter(|_| id.harm() != Some(Harm::Heat));
            trial.is_some_and(|trial| trial.allows(id, &plate.settings))
        };
        for (id, value) in plate.settings.iter().filter(|(id, _)| !is_test(*id)) {
            if let Some(harm) = is_beyond(id, value, &usual) {
                add(id, harm, value, usual.value(id).unwrap_or_else(|| id.default_value()));
            }
        }
        for risk in combined_risks(&[&plate.settings], &selection) {
            add(risk.id, risk.harm, &risk.value, &risk.usual);
        }
    }
    commands.sort_unstable();
    commands.dedup();

    let mut texts = Vec::new();
    let mut old = BTreeMap::new();
    for risk in followed.iter().filter(|risk| !is_replaced(risk.owner) && !args.sets(risk.id)) {
        old.entry(risk.id.key()).or_insert_with(|| {
            let (value, usual) = (short(&risk.value), short(&risk.usual));
            // Of G-code the beginning is mostly the same.
            let is_told = risk.harm != Harm::Gcode && value != usual;
            if is_told { format!("{} ({usual} instead of {value})", risk.id) } else { risk.id.to_string() }
        });
    }
    if !old.is_empty() {
        let old = old.into_values().collect::<Vec<_>>().join(", ");
        texts.push(format!(
            "the project was made with another version of its presets. These settings follow the ones here: {old}"
        ));
    }
    if let Some(printer) = risks.unknown_printer.filter(|_| !args.replaces(Kind::Printer)) {
        texts.push(format!(
            "only the project knows the printer “{printer}”, so its limits and its G-code are those of the project"
        ));
    }
    // Of a printer that only the file has, the selection has the base under its own name.
    let name = project.get_or_default(keys::PRINTER_SETTINGS_ID);
    let foreign = trusted(&selection.printer)
        .filter(|_| !name.is_empty())
        .and_then(|base| ForeignPrinter::new(&name, &base.name));
    if let Some(printer) = foreign.filter(|_| !args.replaces(Kind::Printer)) {
        let (name, base) = (printer.shown_name(), &printer.base);
        let other = printer.other_model().map(|model| format!(", not for “{model}”")).unwrap_or_default();
        texts.push(format!("the project is for a “{base}”{other}: the printer “{name}” is built on that"));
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

/// The settings of objects, parts and height ranges, each followed by those of what it belongs to.
fn own_settings(document: &Document) -> Vec<Vec<&DynamicConfig>> {
    let mut all = Vec::new();
    for object in &document.objects {
        let plates = document.plates.iter();
        let plates = plates.filter(|p| object.instances.iter().any(|copy| copy.plate == Some(p.id)));
        let mut around = vec![&object.settings];
        around.extend(plates.map(|plate| &plate.settings));
        let parts = object.parts.iter().map(|part| &part.settings);
        let ranges = object.height_ranges.iter().map(|range| &range.settings);
        all.extend(parts.chain(ranges).map(|own| [&[own], &*around].concat()));
        all.push(around);
    }
    all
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
        document.profiles.edit().project = selection.full_config();
        for (key, value) in changes {
            document.profiles.edit().project.set_text(OptionId::from_key(key).unwrap(), value).unwrap();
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
            let id = OptionId::from_key(key).unwrap();
            let own = document.profiles.project.text(id);
            let known = project(&[]).profiles.project.text(id);
            for (declared, is_own) in
                [(Some([key; 3]), true), (Some(["wall_loops", "", "wall_loops"]), false), (None, false)]
            {
                let config = &mut document.profiles.edit().project;
                config.remove(keys::DIFFERENT_SETTINGS_TO_SYSTEM);
                if let Some(names) = declared {
                    config.set(
                        keys::DIFFERENT_SETTINGS_TO_SYSTEM,
                        names.map(std::sync::Arc::from).into_iter().collect(),
                    );
                }
                // No preset has this one.
                let is_own = is_own || key == "start_end_points";
                let text = told(&document, &[]);
                assert!(text.contains(key) && text.lines().count() == 1, "{key}: {text}");
                assert_eq!(text.contains("another version"), !is_own, "{key}: {text}");
                let sliced = Args::with(&[]).resolve(Some(&document.profiles.project)).unwrap();
                assert_eq!(sliced.text(id), if is_own { own.clone() } else { known.clone() }, "{key}");
                // Typed by the user.
                assert_eq!(told(&document, &[(key, value)]), "", "{key}");
                let typed = Args::with(&[(key, value)]).resolve(Some(&document.profiles.project)).unwrap();
                assert_eq!(typed.text(id), own, "{key}");
            }
        }
    }

    #[test]
    fn old_projects_follow_the_presets_whatever_else_is_given() {
        let project_of = |changes: &[(&str, &str)]| {
            let mut config = project(changes).profiles.project.clone();
            config.remove(keys::DIFFERENT_SETTINGS_TO_SYSTEM);
            config
        };
        let known = project_of(&[]);
        let mut old =
            project_of(&[("machine_start_gcode", "M104 S400"), ("nozzle_temperature_range_high", "480")]);
        old.set_text(keys::NOZZLE_TEMPERATURE.id, "220").unwrap();
        old.remove(keys::FILAMENT_EXTRUDER_VARIANT);
        old.remove(keys::FILAMENT_SELF_INDEX);
        let mut process = Args::with(&[]);
        process.process = Some("0.16mm Optimal @BBL X1C".into());
        for args in [Args::with(&[]), process] {
            let config = args.resolve(Some(&old)).unwrap();
            assert_eq!(config.get(keys::MACHINE_START_GCODE), known.get(keys::MACHINE_START_GCODE));
            // The file is from before there were several variants of nozzles, so it has one value for a filament.
            let heat = config.get_or_default(keys::NOZZLE_TEMPERATURE_RANGE_HIGH);
            assert_eq!(heat, known.get_or_default(keys::NOZZLE_TEMPERATURE_RANGE_HIGH));
            for id in [keys::NOZZLE_TEMPERATURE.id, keys::FILAMENT_EXTRUDER_VARIANT.id] {
                assert_eq!(config.value(id).and_then(Value::list_len), Some(heat.len()), "{id}");
            }
        }
    }

    #[test]
    fn unknown_printers_and_insertions_are_named() {
        let document = project(&[("printer_settings_id", "Mine"), ("machine_max_speed_z", "9999")]);
        assert!(told(&document, &[]).contains("the printer “Mine"));
        let giga = ("inherits_group", ";;Elegoo OrangeStorm Giga 0.4 nozzle");
        let disguised = project(&[("printer_settings_id", "Bambu Lab P1S 0.4 nozzle home"), giga]);
        let text = "the project is for a “Elegoo OrangeStorm Giga 0.4 nozzle”, not for “Bambu Lab P1S”: the printer \
                    “Bambu Lab P1S 0.4 nozzle home” is built on that";
        assert!(told(&disguised, &[]).contains(text));
        let p1s = ("inherits_group", ";;Bambu Lab P1S 0.4 nozzle");
        let honest = project(&[("printer_settings_id", "Bobs P1S"), p1s]);
        let text = "the project is for a “Bambu Lab P1S 0.4 nozzle”: the printer “Bobs P1S” is built on that";
        assert_eq!(told(&honest, &[]), text);
        assert_eq!(told(&project(&[]), &[]), "");
        // Plates have settings too, which count together with those of the project.
        let on_plate = |id: OptionId, value: Value| {
            let mut document = project(&[("z_offset", "-0.05")]);
            document.plates.at_mut(0).settings.set_value(id, value).unwrap();
            told(&document, &[])
        };
        assert_eq!(on_plate(keys::INITIAL_LAYER_PRINT_HEIGHT.id, 0.2.into()), "");
        let low = on_plate(keys::INITIAL_LAYER_PRINT_HEIGHT.id, 0.1.into());
        assert!(low.contains("initial_layer_print_height (0.1, usually 0.2)"), "{low}");
        let hot = on_plate(keys::NOZZLE_TEMPERATURE.id, Value::Ints([Some(400)].into_iter().collect()));
        assert!(hot.contains("nozzle_temperature"), "{hot}");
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
