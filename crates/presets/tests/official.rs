//! A small library in the usual layout, and the one that comes with the program.

use std::path::{Path, PathBuf};

use rslicer_config::{Lookup, keys};
use rslicer_presets::{
    Facts, Kind, Libraries, Library, Preset, PresetFile, PresetKey, Reference, Scope, check,
};

fn folder() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/library")
}

fn libraries() -> Libraries {
    let mut libraries = Libraries::new();
    libraries.insert(Library::open_folder(&folder()).unwrap());
    libraries
}

fn key(id: &str) -> PresetKey {
    format!("rslicer:{id}").parse::<Reference>().unwrap().within(&"rslicer".parse().unwrap())
}

#[test]
fn nothing_is_wrong_with_it() {
    let findings = check::check_library(&folder(), &Libraries::new()).unwrap();
    let text: Vec<_> = findings.iter().map(ToString::to_string).collect();
    assert!(findings.is_empty(), "{}", text.join("\n"));
}

#[test]
fn the_official_library_can_be_used() {
    let official = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../library");
    let mut findings = check::check_library(&official, &Libraries::new()).unwrap();
    findings.retain(|finding| finding.severity() == check::Severity::Error);
    let text: Vec<_> = findings.iter().take(20).map(ToString::to_string).collect();
    assert!(findings.is_empty(), "{} errors\n{}", findings.len(), text.join("\n"));
}

#[test]
fn a_filament_depends_on_the_nozzle() {
    let libraries = libraries();
    let facts = libraries.facts(&key("bambu/p1s"), None).unwrap();
    assert_eq!(facts.nozzle, Some(0.4));
    assert_eq!(facts.nozzle_flow.as_deref(), Some("standard"));
    assert_eq!(facts.extruder.as_deref(), Some("direct_drive"));
    assert_eq!(facts.tags, ["enclosed", "ams"]);

    let chain = libraries.chain(Kind::Filament, &key("bambu/pla-basic")).unwrap();
    let of = [
        facts.clone(),
        facts.clone().with_nozzle(0.6),
        facts.clone().with_nozzle_flow("high"),
        facts.clone().with_nozzle(0.2),
        facts.with_nozzle(0.2).with_nozzle_flow("high"),
    ];
    let settings = chain.resolve_each(&of);
    let flow: Vec<_> =
        settings.iter().map(|one| one.get(keys::FILAMENT_MAX_VOLUMETRIC_SPEED).unwrap().at(0)).collect();
    assert_eq!(flow, [21.0, 21.0, 29.0, 2.0, 2.0]);
    assert!(std::sync::Arc::ptr_eq(&settings[0], &settings[1]), "the nozzles differ, the settings do not");
    // Inherited, and an override of a printer setting.
    assert_eq!(settings[0].text(keys::FILAMENT_TYPE).as_deref(), Some("PLA"));
    assert!(!settings[0].contains(keys::FILAMENT_RETRACTION_LENGTH));
    assert_eq!(settings[2].text(keys::FILAMENT_RETRACTION_LENGTH).as_deref(), Some("0.4"));
}

#[test]
fn a_printer_has_the_settings_of_its_nozzle() {
    let libraries = libraries();
    let facts = libraries.facts(&key("bambu/p1s"), None).unwrap().with_nozzle(0.2);
    let facts = facts.with_nozzle_flow("high").with_nozzle_material("brass");
    let chain = libraries.chain(Kind::Printer, &key("bambu/p1s")).unwrap();
    let settings = chain.resolve(&facts);
    assert_eq!(settings.text(keys::NOZZLE_DIAMETER).as_deref(), Some("0.2"));
    assert_eq!(settings.text(keys::NOZZLE_VOLUME_TYPE).as_deref(), Some("High Flow"));
    assert_eq!(settings.text(keys::NOZZLE_TYPE).as_deref(), Some("brass"));
    let trace = chain.trace(&facts);
    assert!(trace.is_sorted_by_key(|one| one.id) && trace.len() == settings.len());
    let nozzle = trace.iter().find(|one| one.id == keys::NOZZLE_DIAMETER.id).unwrap();
    assert_eq!((nozzle.origin().scope, nozzle.origin().line), (None, 0));
    // One that differs in nothing else is another result.
    let each = chain.resolve_each(&[facts.clone(), facts.with_nozzle_material("hardened_steel")]);
    assert_ne!(each[0], each[1]);
}

#[test]
fn a_trace_names_the_file_and_line() {
    let libraries = libraries();
    let facts = libraries.facts(&key("bambu/p1s"), None).unwrap().with_nozzle(0.2).with_nozzle_flow("high");
    let chain = libraries.chain(Kind::Filament, &key("bambu/pla-basic")).unwrap();
    let trace = chain.trace(&facts);
    let flow = trace.iter().find(|one| one.id == keys::FILAMENT_MAX_VOLUMETRIC_SPEED.id).unwrap();
    let steps: Vec<_> =
        flow.origins.iter().map(|o| (o.preset.to_string(), o.scope.unwrap(), o.line)).collect();
    let pla = "rslicer:bambu/pla-basic".to_owned();
    assert_eq!(
        steps,
        [
            ("rslicer:generic/pla".into(), Scope::Always, 15),
            (pla.clone(), Scope::Always, 15),
            (pla.clone(), Scope::When(0), 30),
            (pla, Scope::When(1), 40),
        ]
    );
    assert!(flow.origin().file.ends_with("filaments/bambu/pla-basic.toml"));
    assert_eq!(flow.replaced().next().unwrap().line, 30);
    let text = std::fs::read_to_string(flow.origin().file).unwrap();
    assert_eq!(text.lines().nth(39), Some("max_volumetric_speed = 2"));
}

#[test]
fn presets_are_offered_where_they_fit() {
    let libraries = libraries();
    let facts = libraries.facts(&key("bambu/p1s"), None).unwrap();
    let offered = |facts: &Facts, kind| -> Vec<String> {
        libraries.offered(kind, facts).map(|found| found.entry().id.to_string()).collect()
    };
    assert_eq!(offered(&facts, Kind::Process), ["bambu/standard-0.20"]);
    assert_eq!(offered(&facts, Kind::Filament), ["bambu/pla-basic", "generic/pla"]);
    assert_eq!(offered(&facts, Kind::Printer), ["bambu/p1s"]);
    let small = facts.clone().with_nozzle(0.2);
    assert_eq!(offered(&small, Kind::Process), ["bambu/standard-0.10"]);
    // What to begin with depends on the nozzle too.
    let printer = libraries.find(Kind::Printer, &key("bambu/p1s")).unwrap();
    let begin = |facts| libraries.printer(printer, facts).unwrap().default;
    assert_eq!(begin(&facts).process.unwrap().to_string(), "rslicer:bambu/standard-0.20");
    assert_eq!(begin(&small).process.unwrap().to_string(), "rslicer:bambu/standard-0.10");
    assert_eq!(begin(&small).filaments, begin(&facts).filaments);
    let other = Facts::default().with_nozzle(0.4);
    assert_eq!(offered(&other, Kind::Filament), ["generic/pla"]);
}

#[test]
fn new_files_have_the_layout_of_these() {
    let mut checked = 0;
    for library in libraries().iter() {
        for entry in library.entries() {
            let text = library.text(entry.kind(), &entry.id).unwrap().unwrap();
            let file = PresetFile::parse(text.clone(), "file").unwrap();
            assert_eq!(file.preset().problems, []);
            let without_comments: String =
                text.lines().filter(|line| !line.starts_with('#')).flat_map(|line| [line, "\n"]).collect();
            assert_eq!(file.preset().to_toml().unwrap(), without_comments, "{}", entry.id);
            assert_eq!(
                without_lines(PresetFile::new(file.preset(), "x").unwrap().preset()),
                without_lines(file.preset())
            );
            checked += 1;
        }
    }
    assert_eq!(checked, 7);
}

fn without_lines(preset: &Preset) -> Preset {
    let mut preset = preset.clone();
    let when = preset.when.iter_mut().map(|when| {
        when.line = 0;
        &mut when.settings
    });
    for stated in when.chain([&mut preset.settings]).flatten() {
        stated.line = 0;
    }
    preset
}
