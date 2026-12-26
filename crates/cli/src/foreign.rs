//! Tells what a project or a preset of somebody else does to a printer, compared with the presets that it builds on.

use std::collections::BTreeMap;

use anyhow::Result;
use rslicer_config::names::clean_name;
use rslicer_config::{CustomGcodeKind, DynamicConfig, Harm, OptionId, Value, file_value, text};
use rslicer_model::Document;
use rslicer_presets::trust::{Danger, Place, Risk, SetupRisks};
use rslicer_presets::{Libraries, LibraryId, Setup};

use crate::risks;

/// Filaments that only a project knows may get this hot without a word, in °C.
const HOT: f64 = 260.0;
/// How many settings a sentence lists.
const MOST: usize = 20;

/// Sentences about preset files that are given by path.
pub fn of_files(
    libraries: &Libraries,
    setup: &Setup,
    strangers: &[LibraryId],
    is_typed: impl Fn(OptionId) -> bool,
) -> Result<Vec<String>> {
    let mut told = Told::new(is_typed);
    told.add(libraries.setup_risks(setup, strangers)?);
    Ok(told.sentences("a preset file", "the presets that it builds on"))
}

/// Sentences about a project. `setup` is without what is typed as arguments, for which `is_typed` is true.
pub fn of_project(
    document: &Document,
    libraries: &Libraries,
    setup: &Setup,
    strangers: &[LibraryId],
    is_typed: impl Fn(OptionId) -> bool,
) -> Result<Vec<String>> {
    let mut told = Told::new(is_typed);
    told.add(libraries.setup_risks(setup, strangers)?);
    for layers in own_settings(document) {
        libraries.overlay_risks(setup, strangers, &layers)?.iter().for_each(|risk| told.add_risk(risk));
    }
    for plate in &document.plates {
        // What a test print needs does no harm, apart from heat.
        let is_test = |id: OptionId| {
            let trial = plate.trial.as_ref().filter(|_| id.harm() != Some(Harm::Heat));
            trial.is_some_and(|trial| trial.allows(id, &plate.settings))
        };
        if plate.settings.is_empty() {
            continue;
        }
        for risk in libraries.overlay_risks(setup, strangers, &[&plate.settings])? {
            if !matches!(&risk.danger, Danger::Setting { id, .. } if is_test(*id)) {
                told.add_risk(&risk);
            }
        }
    }
    let mut texts = told.sentences("the project", "the presets that it names");
    let mut insertions = document.plates.iter().flat_map(|plate| &plate.custom_gcode.items);
    if insertions.any(|item| item.kind == CustomGcodeKind::Custom && !item.extra.trim().is_empty()) {
        texts.push("the project has G-code between layers".into());
    }
    Ok(texts)
}

/// Collects risks, each setting once.
struct Told<F> {
    is_typed: F,
    commands: Vec<&'static str>,
    others: BTreeMap<(Harm, &'static str), String>,
    texts: Vec<String>,
}

impl<F: Fn(OptionId) -> bool> Told<F> {
    fn new(is_typed: F) -> Self {
        Self { is_typed, commands: Vec::new(), others: BTreeMap::new(), texts: Vec::new() }
    }

    fn add(&mut self, risks: SetupRisks) {
        let mut is_disguised = false;
        for risk in &risks.found {
            let of_place = risks.strangers.iter().find(|one| one.place == risk.place);
            let name = of_place.map(|one| format!(" “{}”", clean_name(&one.name)));
            self.add_named(risk, &name.unwrap_or_default());
            is_disguised |= matches!(risk.danger, Danger::Disguised { .. });
        }
        for stranger in &risks.strangers {
            let name = clean_name(&stranger.name);
            match (&stranger.place, &stranger.base) {
                // The name may promise anything, so the known printer always goes with it.
                (Place::Printer, Some((_, base))) if !is_disguised => {
                    self.add_text(format!("the printer “{name}” is built on “{base}”"));
                }
                (Place::Filament(_), _) if stranger.hottest > HOT => {
                    let hottest = stranger.hottest;
                    self.add_text(format!(
                        "only the file knows the filament “{name}”, which gets up to {hottest} °C"
                    ));
                }
                _ => {}
            }
        }
    }

    fn add_text(&mut self, text: String) {
        if !self.texts.contains(&text) {
            self.texts.push(text);
        }
    }

    fn add_risk(&mut self, risk: &Risk) {
        self.add_named(risk, "");
    }

    /// `name` is that of the preset, with a blank before it.
    fn add_named(&mut self, risk: &Risk, name: &str) {
        match &risk.danger {
            Danger::Setting { id, .. } if (self.is_typed)(*id) => {}
            Danger::Setting { id, harm: Harm::Gcode, .. } => self.commands.push(id.name()),
            Danger::Setting { id, harm, value, usual, .. } => {
                let text = || format!("{} ({}, usually {})", id.name(), short(*id, value), short(*id, usual));
                self.others.entry((*harm, id.name())).or_insert_with(text);
            }
            // They do not run without an approval, which shows them.
            Danger::Scripts { .. } => {}
            danger => self.add_text(format!("the {}{name} {}", place(&risk.place), risks::danger(danger))),
        }
    }

    /// `whose` settings go further than those of `base`.
    fn sentences(mut self, whose: &str, base: &str) -> Vec<String> {
        self.commands.sort_unstable();
        self.commands.dedup();
        let mut texts = self.texts;
        if !self.commands.is_empty() {
            let commands = join(self.commands.iter().map(ToString::to_string).collect());
            texts.push(format!("{whose} has other G-code than {base}: {commands}"));
        }
        if !self.others.is_empty() {
            let others = join(self.others.into_values().collect());
            texts.push(format!("{whose} goes further than {base}: {others}"));
        }
        texts
    }
}

fn place(place: &Place) -> &'static str {
    match place {
        Place::Printer => "printer",
        Place::Process => "process",
        Place::Filament(_) => "filament",
        Place::Project => "project",
        Place::File { kind, .. } => kind.name(),
    }
}

/// The settings of objects, parts and height ranges, each on top of those of what it belongs to. Many parts have the same, which
/// are listed once.
fn own_settings<'a>(document: &'a Document) -> Vec<Vec<&'a DynamicConfig>> {
    let mut all: Vec<Vec<&DynamicConfig>> = Vec::new();
    let mut add = |mut layers: Vec<&'a DynamicConfig>| {
        layers.retain(|layer| !layer.is_empty());
        if !layers.is_empty() && !all.contains(&layers) {
            all.push(layers);
        }
    };
    for object in &document.objects {
        let plates = document.plates.iter();
        let plates = plates.filter(|p| object.instances.iter().any(|copy| copy.plate == Some(p.id)));
        // The last one counts.
        let mut around: Vec<_> = plates.map(|plate| &plate.settings).collect();
        around.push(&object.settings);
        let parts = object.parts.iter().map(|part| &part.settings);
        let ranges = object.height_ranges.iter().map(|range| &range.settings);
        for own in parts.chain(ranges).filter(|own| !own.is_empty()) {
            add([&*around, &[own]].concat());
        }
        if !object.settings.is_empty() {
            add(around);
        }
    }
    all
}

/// A setting that is not what it was when a project was saved.
pub fn difference(id: OptionId, here: &Value, saved: &Value) -> String {
    let (new, old) = (short(id, here), short(id, saved));
    // Of G-code the beginning is mostly the same.
    let is_told = id.harm() != Some(Harm::Gcode) && new != old;
    if is_told { format!("{} ({new} instead of {old})", id.name()) } else { id.name().into() }
}

pub fn changed(mut differences: Vec<String>) -> Option<String> {
    differences.sort_unstable();
    differences.dedup();
    let is_any = !differences.is_empty();
    is_any.then(|| {
        let differences = join(differences);
        format!(
            "the project was made with another version of its presets. These settings follow the ones here: {differences}"
        )
    })
}

pub fn join(mut all: Vec<String>) -> String {
    let more = all.len().saturating_sub(MOST);
    all.truncate(MOST);
    let all = all.join(", ");
    if more > 0 { format!("{all} and {more} more") } else { all }
}

fn short(id: OptionId, value: &Value) -> String {
    const MOST: usize = 40;
    let text =
        file_value::encode(id, value).map_or_else(|_| text::format_value(value), |one| one.to_string());
    let text = clean_name(text.trim());
    if text.chars().count() <= MOST {
        return if text.is_empty() { "nothing".into() } else { text };
    }
    text.chars().take(MOST - 1).chain(['…']).collect()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rslicer_config::{CustomGcodeItem, Lookup, keys};
    use rslicer_formats::threemf::Project;

    use super::*;
    use crate::settings::Chosen;
    use crate::settings::tests::read;

    /// What OrcaSlicer saves for a P1S, with some settings changed.
    fn project(changes: &[(&str, &str)]) -> Project {
        let given =
            ["--printer", "bambu/p1s", "--process", "bambu/standard-0.20", "--filament", "bambu/pla-basic"];
        let mut config = read(&given).unwrap().for_models(true).unwrap().config;
        for (key, value) in changes {
            let id = OptionId::from_key(key).unwrap();
            // The same for all nozzles.
            let is_list = !value.contains(';');
            let slots = config.value(id).and_then(Value::list_len).filter(|_| is_list).unwrap_or(1).max(1);
            config.set_text(id, &vec![*value; slots].join(",")).unwrap();
        }
        let mut document = Document::default();
        document.profiles.edit().project = config;
        Project { document, ..Project::default() }
    }

    fn take(project: &Project, args: &[&str]) -> (Chosen, String) {
        let project = &mut Project { document: project.document.clone(), ..Project::default() };
        let (chosen, texts) = read(args).unwrap().take_over(project).unwrap();
        (chosen, texts.join("\n"))
    }

    fn told(project: &Project, args: &[&str]) -> String {
        take(project, args).1
    }

    #[test]
    fn harmful_settings_of_projects_are_named() {
        for honest in [
            &[][..],
            &[("nozzle_temperature", "230"), ("wall_loops", "5"), ("retraction_length", "1")],
            &[("textured_plate_temp", "70"), ("filament_colour", "#FF0000"), ("curr_bed_type", "Cool Plate")],
        ] {
            let mut declared = project(honest);
            let names: Vec<&str> = honest.iter().map(|(key, _)| *key).collect();
            let config = &mut declared.document.profiles.edit().project;
            let names = [names.join(";"); 1].map(Arc::from);
            config.set(keys::DIFFERENT_SETTINGS_TO_SYSTEM, names.iter().cycle().take(3).cloned().collect());
            assert_eq!(told(&declared, &[]), "", "{honest:?}");
        }
        for (key, value) in [
            ("nozzle_temperature_range_high", "480"),
            ("standby_temperature_delta", "250"),
            ("filament_flush_temp", "480"),
            ("extruder_offset", "-140x-140"),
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
            let mut project_of = project(&[(key, value)]);
            let id = OptionId::from_key(key).unwrap();
            let own = project_of.document.profiles.project.text(id);
            let known = project(&[]).document.profiles.project.text(id);
            for (declared, is_own) in
                [(Some([key; 3]), true), (Some(["wall_loops", "", "wall_loops"]), false), (None, false)]
            {
                let config = &mut project_of.document.profiles.edit().project;
                config.remove(keys::DIFFERENT_SETTINGS_TO_SYSTEM);
                if let Some(names) = declared {
                    config
                        .set(keys::DIFFERENT_SETTINGS_TO_SYSTEM, names.map(Arc::from).into_iter().collect());
                }
                let (chosen, text) = take(&project_of, &[]);
                // Where a project declares some of its changes, the others are none, so there may be nothing to tell.
                let is_silent = !is_own && declared.is_some() && text.is_empty();
                assert!(
                    is_silent || text.contains(id.name()) && text.lines().count() == 1,
                    "{key} {declared:?}: {text}"
                );
                assert_eq!(text.contains("another version"), !is_own && !is_silent, "{key}: {text}");
                assert_eq!(chosen.config.text(id), if is_own { own.clone() } else { known.clone() }, "{key}");
                // Typed by the user.
                let (typed, text) = take(&project_of, &["--set", &format!("{key}={value}")]);
                assert_eq!(text, "", "{key}");
                assert_eq!(typed.config.text(id), own, "{key}");
            }
        }
    }

    /// Where a cutter is belongs to the printer, and no preset says it.
    #[test]
    fn projects_do_not_move_the_cutter() {
        let config = take(&project(&[("start_end_points", "900x900")]), &[]).0.config;
        assert_eq!(config.text(keys::START_END_POINTS.id).unwrap(), "30x-3,54x245");
    }

    #[test]
    fn old_projects_follow_the_presets_whatever_else_is_given() {
        let known = project(&[]).document.profiles.project.clone();
        let mut old = project(&[
            ("machine_start_gcode", "M104 S400"),
            ("nozzle_temperature_range_high", "480"),
            ("nozzle_temperature", "220"),
        ]);
        let config = &mut old.document.profiles.edit().project;
        // The file is from before there were several variants of nozzles, so it has one value for a filament.
        for key in [keys::FILAMENT_EXTRUDER_VARIANT.id, keys::FILAMENT_SELF_INDEX.id] {
            config.remove(key);
        }
        config.remove(keys::DIFFERENT_SETTINGS_TO_SYSTEM);
        for args in [&[][..], &["--process", "bambu/optimal-0.16"]] {
            let config = take(&old, args).0.config;
            assert_eq!(config.get(keys::MACHINE_START_GCODE), known.get(keys::MACHINE_START_GCODE));
            let heat = config.get_or_default(keys::NOZZLE_TEMPERATURE_RANGE_HIGH);
            assert_eq!(heat, known.get_or_default(keys::NOZZLE_TEMPERATURE_RANGE_HIGH));
            assert_eq!(config.get_or_default(keys::NOZZLE_TEMPERATURE).first(), Some(&220));
            for id in [keys::NOZZLE_TEMPERATURE.id, keys::FILAMENT_EXTRUDER_VARIANT.id] {
                assert_eq!(config.value(id).and_then(Value::list_len), Some(heat.len()), "{id}");
            }
        }
    }

    #[test]
    fn unknown_printers_and_insertions_are_named() {
        let mine = project(&[("printer_settings_id", "Mine"), ("machine_max_speed_z", "9999")]);
        assert!(told(&mine, &[]).contains("“Mine”"), "{}", told(&mine, &[]));
        let giga = ("inherits_group", ";;Elegoo OrangeStorm Giga 0.4 nozzle");
        let disguised =
            told(&project(&[("printer_settings_id", "Bambu Lab P1S 0.4 nozzle home"), giga]), &[]);
        assert!(disguised.contains("builds on OrangeStorm Giga"), "{disguised}");
        let p1s = ("inherits_group", ";;Bambu Lab P1S 0.4 nozzle");
        let honest = told(&project(&[("printer_settings_id", "Bobs P1S"), p1s]), &[]);
        assert!(honest.contains("Bobs P1S") && honest.lines().count() == 1, "{honest}");
        let hot = project(&[("filament_settings_id", "Hot"), ("nozzle_temperature_range_high", "480")]);
        assert!(told(&hot, &[]).contains("up to 480 °C"), "{}", told(&hot, &[]));

        let mut custom = project(&[]);
        let extra = "M104 S400".into();
        let item = CustomGcodeItem { kind: CustomGcodeKind::Custom, extra, ..CustomGcodeItem::default() };
        custom.document.plates.at_mut(0).custom_gcode.items.push(item);
        assert_eq!(told(&custom, &[]), "the project has G-code between layers");
    }

    #[test]
    fn settings_of_plates_count_together_with_those_of_the_project() {
        let on_plate = |id: OptionId, value: Value| {
            let mut project =
                project(&[("z_offset", "-0.05"), ("different_settings_to_system", ";;z_offset")]);
            project.document.plates.at_mut(0).settings.set_value(id, value).unwrap();
            told(&project, &[])
        };
        assert_eq!(on_plate(keys::INITIAL_LAYER_PRINT_HEIGHT.id, 0.2.into()), "");
        let low = on_plate(keys::INITIAL_LAYER_PRINT_HEIGHT.id, 0.1.into());
        assert!(low.contains("layer.first_layer_height (0.1, usually 0.2)"), "{low}");
        let hot = on_plate(keys::NOZZLE_TEMPERATURE.id, Value::Ints([Some(400)].into_iter().collect()));
        assert!(hot.contains("temperature.nozzle"), "{hot}");
    }

    #[test]
    fn many_parts_with_settings_of_their_own_are_looked_at_quickly() {
        use rslicer_presets::{PresetKey, Setup};
        let key = |id: &str| PresetKey { library: "rslicer".parse().unwrap(), id: id.parse().unwrap() };
        let mut libraries = Libraries::new();
        libraries.insert(rslicer_library::official());
        let setup = Setup::new(key("bambu/p1s"), key("bambu/standard-0.20"), [key("bambu/pla-basic")]);
        let mut document = Document::default();
        let mesh = rslicer_mesh::shapes::cuboid(1.0, 1.0, 1.0);
        let parts = (0..20_000).map(|i| {
            let mut part = rslicer_model::Part::new("Part", mesh.clone());
            part.settings.set(keys::WALL_LOOPS, 1 + i % 100);
            part.settings.set(keys::SPARSE_INFILL_SPEED, vec![10.0 + f64::from(i)].into());
            part
        });
        document.append(rslicer_model::Object::new("Object", parts));
        let start = std::time::Instant::now();
        of_project(&document, &libraries, &setup, &[], |_| false).unwrap();
        println!("{:?}", start.elapsed());
        assert!(start.elapsed().as_secs() < 10);
    }

    #[test]
    fn projects_name_no_files_for_the_bed() {
        let files =
            [("bed_custom_texture", "//192.0.2.1/share/bed.svg"), ("bed_custom_model", "/tmp/bed.stl")];
        let config = take(&project(&files), &[]).0.config;
        assert_eq!(&*config.get_or_default(keys::BED_CUSTOM_TEXTURE), "");
        assert_eq!(&*config.get_or_default(keys::BED_CUSTOM_MODEL), "");
    }

    /// The defaults of the settings belong to no printer.
    #[test]
    fn projects_have_to_know_their_printer() {
        let needed = [
            keys::PRINTABLE_AREA.id,
            keys::PRINTABLE_HEIGHT.id,
            keys::NOZZLE_DIAMETER.id,
            keys::GCODE_FLAVOR.id,
        ];
        for key in needed {
            let mut project = project(&[("printer_settings_id", "Toaster"), ("inherits_group", ";;")]);
            project.document.profiles.edit().project.remove(key);
            for args in [&[][..], &["--process", "bambu/standard-0.20"]] {
                let mut project = Project { document: project.document.clone(), ..Project::default() };
                let error = read(args).unwrap().take_over(&mut project).err().unwrap();
                let text = error.to_string();
                let start = "the project does not have all settings of its printer “Toaster”";
                assert!(text.starts_with(start), "{text}");
                assert!(error.downcast_ref::<crate::Hinted>().unwrap().hint.contains("--printer"), "{text}");
            }
            let config = take(&project, &["--printer", "bambu/x1-carbon"]).0.config;
            assert_eq!(config.get_or_default(keys::PRINTABLE_HEIGHT), 250.0);
        }
    }
}
