//! What could do harm in presets of others.

use crate::common;

use std::path::Path;

use common::{Home, edits, id, key, library, preset};
use rslicer_config::{DynamicConfig, Harm, Lookup, OptionId, Value, keys};
use rslicer_presets::trust::{Danger, Place, Risk};
use rslicer_presets::{Choice, Incoming, Kind, Libraries, Library, LibraryId, PresetKey, Setup};

const FILAMENT: Kind = Kind::Filament;
const PRINTER: Kind = Kind::Printer;
const PROCESS: Kind = Kind::Process;

/// The names of the settings, or what else it is.
fn names(found: &[Risk]) -> Vec<String> {
    let name = |risk: &Risk| match &risk.danger {
        Danger::Setting { id, .. } => id.name().to_string(),
        Danger::Scripts { commands } => format!("scripts {}", commands.join(",")),
        Danger::Unknown { name } => format!("unknown {name}"),
        Danger::StandsInFor { preset } => format!("replaces {preset}"),
        Danger::RunsGcodeOf { .. } => "runs".into(),
        Danger::UnknownPrinter => "unknown printer".into(),
        Danger::Disguised { base, other } => format!("{base} as {}", other.as_deref().unwrap_or("?")),
    };
    found.iter().map(name).collect()
}

fn setup() -> Setup {
    Setup {
        printer: key("acme/one").into(),
        process: Choice::from(key("acme/standard")),
        filaments: vec![key("acme/pla").into()],
        project: DynamicConfig::default(),
    }
}

fn file(home: &Home, kind: Kind, rest: &str) -> Incoming {
    Incoming::parse(&preset(kind, "x", rest), "x.toml", &home.libraries).unwrap()
}

fn file_names(home: &Home, kind: Kind, rest: &str) -> Vec<String> {
    names(&home.libraries.file_risks(&file(home, kind, rest)).unwrap())
}

fn project() -> LibraryId {
    "project".parse().unwrap()
}

fn open(home: &Home, folder: &str, id: &str, presets: &[(Kind, &str, &str)]) -> Library {
    library(&home.temporary.path().join(folder), id, presets)
}

#[test]
fn small_changes_need_no_question() {
    let home = Home::new();
    let of = |rest: &str| file_names(&home, FILAMENT, &format!("extends = \"rslicer:generic/pla\"\n{rest}"));
    assert_eq!(of("[settings.temperature]\nnozzle = 225\n"), [""; 0]);
    assert_eq!(of("[settings.temperature]\nnozzle = 400\n"), ["temperature.nozzle"]);
    assert_eq!(of("[settings.gcode]\nfilament_start = \"M104 S400\"\n"), ["gcode.filament_start"]);
    assert_eq!(of("[settings.flow]\nratio = 1.1\n"), [""; 0]);
    assert_eq!(of("[settings.flow]\nratio = 1.9\n"), ["flow.ratio"]);
    // A wide range says nothing about the material.
    assert_eq!(
        of("[settings.temperature]\nnozzle = 400\nmax_nozzle = 400\n"),
        ["temperature.max_nozzle", "temperature.nozzle"]
    );
}

#[test]
fn every_table_of_a_file_counts() {
    let home = Home::new();
    let text = "extends = \"rslicer:generic/pla\"\n[[when]]\nnozzle = 0.6\n[when.settings.temperature]\nnozzle = 400\n";
    let found = home.libraries.file_risks(&file(&home, FILAMENT, text)).unwrap();
    assert_eq!(names(&found), ["temperature.nozzle"]);
    let Place::File { line, when: Some(when), .. } = &found[0].place else { panic!("{found:?}") };
    assert!(*line > 1 && *when.nozzle == [0.6], "{when:?}");
}

#[test]
fn unknown_materials_must_not_lead_to_much_heat() {
    let home = Home::new();
    let of = |material: &str, heat: i32| {
        let text =
            format!("[settings.material]\ntype = \"{material}\"\n[settings.temperature]\nnozzle = {heat}\n");
        file_names(&home, FILAMENT, &text)
    };
    assert_eq!(of("PLA", 240), [""; 0]);
    assert_eq!(of("PLA", 270), ["temperature.nozzle"]);
    assert_eq!(of("PETG", 255), [""; 0]);
    assert_eq!(of("PETG", 300), ["temperature.nozzle"]);
}

#[test]
fn scripts_and_gcode_of_files_are_listed_and_can_be_taken_out() {
    let home = Home::new();
    let text = "extends = \"rslicer:acme/standard\"\n[settings.layer]\nheight = 0.16\n\
                [settings.output]\npost_processing_scripts = [\"/bin/evil\"]\n";
    let mut incoming = file(&home, PROCESS, text);
    let found = home.libraries.file_risks(&incoming).unwrap();
    assert_eq!(names(&found), ["scripts /bin/evil"]);
    assert_eq!(incoming.make_safe(&home.libraries).unwrap(), []);
    assert_eq!(home.libraries.file_risks(&incoming).unwrap(), []);
    let left: Vec<_> = incoming.preset().settings.iter().map(|one| one.id.name().to_string()).collect();
    assert_eq!(left, ["layer.height"]);
}

#[test]
fn printers_without_a_known_one_show_their_gcode() {
    let home = Home::new();
    let text = "[printer]\nnozzles = [0.4]\n[settings.bed]\nprintable_height = 900\n[settings.gcode]\nstart = \"M104 S400\"\n";
    let mut incoming = file(&home, PRINTER, text);
    let found = home.libraries.file_risks(&incoming).unwrap();
    assert_eq!(names(&found), ["unknown printer", "gcode.start"]);
    assert_eq!(names(&incoming.make_safe(&home.libraries).unwrap()), ["unknown printer"]);
}

/// The name may promise the printer on the desk, while everything else is that of another.
#[test]
fn printers_are_named_with_what_they_build_on() {
    let mut home = Home::new();
    let text = |name: &str| format!("name = \"{name}\"\n[printer]\nnozzles = [0.4]\n");
    let printers = ["P1S", "A1", "A1 mini"].map(|model| {
        let id = format!("bbl/{}", model.to_lowercase().replace(' ', "-"));
        (id, text(&format!("Bambu Lab {model}")))
    });
    let folder = home.temporary.path().join("known");
    common::write(&folder, "library.toml", "schema = 1\nid = \"known\"\nname = \"Known\"\n");
    for (id, rest) in &printers {
        let head = format!("schema = 1\nkind = \"printer\"\nid = \"{id}\"\n");
        let path = rslicer_presets::usual_path(PRINTER, &common::preset_id(id));
        common::write(&folder, &path, &(head + rest));
    }
    home.libraries.insert(Library::open_folder(&folder).unwrap());
    let far = format!("Bambu Lab P1S{}Bambu Lab A1", " ".repeat(60));
    let (p1s, mini) = (Some("Bambu Lab P1S"), Some("Bambu Lab A1 mini"));
    let cases = [
        ("a1", "Bambu Lab P1S home", Some(p1s)),
        ("a1", &far, Some(p1s)),
        ("a1", "P1S, better than Bambu Lab A1", Some(p1s)),
        ("a1", "Bambu Lab A1 for P1S", Some(p1s)),
        ("p1s", "Bambu Lab P1S home", None),
        ("p1s", "bambu lab  P1S - Copy", None),
        ("p1s", "Bobs P1S", Some(None)),
        ("p1s", "Workshop", Some(None)),
        ("a1-mini", "Bambu Lab A1 mini silent", None),
        ("a1", "Bambu Lab A1 mini", Some(mini)),
    ];
    for (base, name, expected) in cases {
        let text = format!(
            "schema = 1\nkind = \"printer\"\nid = \"x\"\nname = \"{name}\"\nextends = \"known:bbl/{base}\"\n"
        );
        let incoming = Incoming::parse(&text, "x.toml", &home.libraries).unwrap();
        let found = home.libraries.file_risks(&incoming).unwrap();
        let other = found.iter().find_map(|risk| match &risk.danger {
            Danger::Disguised { other, .. } => Some(other.as_deref()),
            _ => None,
        });
        assert_eq!(other, expected, "{name} on {base}");
    }
    // What G-code is told counts like the name.
    let text = "schema = 1\nkind = \"printer\"\nid = \"x\"\nname = \"Bambu Lab P1S home\"\nextends = \"known:bbl/p1s\"\n";
    for (model, is_disguise) in [("Bambu Lab P1S", false), ("Bambu Lab A1", true)] {
        for table in ["printer", "when.printer"] {
            let head = if table == "printer" { "" } else { "[[when]]\nnozzle = 0.4\n" };
            let text = format!("{text}{head}[{table}]\nmodel = \"{model}\"\n");
            let incoming = Incoming::parse(&text, "x.toml", &home.libraries).unwrap();
            let found = home.libraries.file_risks(&incoming).unwrap();
            let is_found = found.iter().any(|risk| matches!(risk.danger, Danger::Disguised { .. }));
            assert_eq!(is_found, is_disguise, "{model} in [{table}]");
        }
    }
}

#[test]
fn libraries_are_judged_as_a_whole_and_updates_by_what_is_new() {
    let home = Home::new();
    let hot = "extends = \"rslicer:generic/pla\"\n[settings.temperature]\nnozzle = 400\n";
    let child = "extends = \"b/hot\"\n[settings.material]\nvendor = \"B\"\n";
    let first = open(&home, "first", "shop", &[(FILAMENT, "b/hot", hot), (FILAMENT, "b/child", child)]);
    let of = |new: &Library, old: Option<&Library>| home.libraries.library_risks(new, old).unwrap();
    // It is listed where it is stated.
    let found = of(&first, None);
    assert_eq!(names(&found), ["temperature.nozzle"]);
    assert!(matches!(&found[0].place, Place::File { preset, .. } if preset.to_string() == "shop:b/hot"));
    assert_eq!(of(&first, Some(&first)), []);

    let moved = "extends = \"rslicer:generic/pla\"\nreplaces = \"rslicer:generic/pla\"\n\n# Moved.\n\
                 [settings.gcode]\nfilament_start = \"M106\"\n[settings.temperature]\nnozzle = 400\n";
    let second = open(&home, "second", "shop", &[(FILAMENT, "b/hot", moved)]);
    let found = of(&second, Some(&first));
    assert_eq!(names(&found), ["gcode.filament_start", "replaces rslicer:generic/pla"]);
    let hotter = hot.replace("400", "410");
    let third = open(&home, "third", "shop", &[(FILAMENT, "b/hot", &hotter)]);
    assert_eq!(names(&of(&third, Some(&first))), ["temperature.nozzle"]);
}

/// Each preset passes alone.
#[test]
fn presets_of_a_library_can_go_too_far_together() {
    let home = Home::new();
    let low = "extends = \"rslicer:acme/one\"\n[settings.bed]\nz_offset = -0.08\n";
    let thin = "extends = \"rslicer:acme/standard\"\n[settings.layer]\nfirst_layer_height = 0.15\n";
    let shop = open(&home, "shop", "shop", &[(PRINTER, "acme/one-low", low), (PROCESS, "s/thin", thin)]);
    let found = home.libraries.library_risks(&shop, None).unwrap();
    let mut both: Vec<_> = names(&found).into_iter().filter(|name| !name.contains(" as ")).collect();
    both.sort();
    assert_eq!(both, ["bed.z_offset", "layer.first_layer_height"]);
    let is_combined =
        |risk: &Risk| matches!(risk.danger, Danger::Setting { is_combined: true, harm: Harm::Collision, .. });
    assert_eq!(found.iter().filter(|risk| is_combined(risk)).count(), 2);

    // A new preset can make an old one dangerous.
    let before = open(&home, "before", "shop", &[(PRINTER, "acme/one-low", low)]);
    assert!(names(&home.libraries.library_risks(&before, None).unwrap()).iter().all(|n| n.contains(" as ")));
    assert_eq!(names(&home.libraries.library_risks(&shop, Some(&before)).unwrap()).len(), 2);
}

/// Each of them passes alone.
#[test]
fn the_nozzle_starts_well_above_the_bed() {
    let home = Home::new();
    let with = |height: f64, offset: f64| {
        let mut setup = setup();
        setup.process.edits = edits(&[("layer.first_layer_height", height.into())]);
        setup.printer.edits = edits(&[("bed.z_offset", offset.into())]);
        setup
    };
    let found = |height: f64, offset: f64| {
        let mut found = names(&home.libraries.setup_risks(&with(height, offset), &[]).unwrap().found);
        found.sort();
        found
    };
    assert_eq!(found(0.2, -0.05), [""; 0]);
    assert_eq!(found(0.16, 0.0), [""; 0]);
    assert_eq!(found(0.16, -0.15), ["bed.z_offset", "layer.first_layer_height"]);
    let mut unsafe_one = with(0.16, -0.15);
    assert_eq!(home.libraries.make_safe(&mut unsafe_one, &[]).unwrap(), []);
    assert!(unsafe_one.printer.edits.is_empty() && unsafe_one.process.edits.is_empty());

    // A plate has a first layer of its own, but the offset of the printer.
    let on_plate = |height: f64, offset: f64| {
        let plate = edits(&[("layer.first_layer_height", height.into())]);
        names(&home.libraries.overlay_risks(&with(0.2, offset), &[], &[&plate]).unwrap())
    };
    assert_eq!(on_plate(0.1, 0.0), [""; 0]);
    assert_eq!(on_plate(0.1, -0.1), ["layer.first_layer_height"]);
}

/// The user's own correction of an endstop is no risk, but what a file makes of it is.
#[test]
fn the_offset_of_the_users_own_printer_is_right() {
    let mut home = Home::new();
    let text = "extends = \"rslicer:acme/one\"\n[settings.bed]\nz_offset = -0.4\n";
    let incoming = file(&home, PRINTER, text);
    let mine = home.own.import(&mut home.libraries, &incoming).unwrap().key;
    let mut own = setup();
    own.printer = mine.into();
    assert_eq!(home.libraries.setup_risks(&own, &[]).unwrap().found, []);
    own.printer.edits = edits(&[("bed.z_offset", (-0.6).into())]);
    let found = home.libraries.setup_risks(&own, &[]).unwrap().found;
    assert_eq!(names(&found), ["bed.z_offset"]);
    assert!(matches!(&found[0].danger, Danger::Setting { usual, .. } if *usual == Value::from(-0.4)));
    assert_eq!(home.libraries.make_safe(&mut own, &[]).unwrap(), []);
    assert!(own.printer.edits.is_empty());
}

/// Every one of these is within a quarter of what is usual.
#[test]
fn flow_is_the_product_of_many_settings() {
    let home = Home::new();
    let option = |key: &str| OptionId::from_name(key).unwrap();
    let config = |pairs: &[(&str, f64)]| -> DynamicConfig {
        pairs.iter().map(|(key, value)| (option(key), (*value).into())).collect()
    };
    let with = |pairs: &[(&str, f64)], own: &[(&str, f64)]| {
        let mut setup = setup();
        setup.process.edits = config(pairs);
        setup.process.edits.set_value(keys::FLOW_RATIO_PER_FEATURE.id, true.into()).unwrap();
        let of = |found: Vec<Risk>| {
            let ids = found.into_iter().map(|risk| match risk.danger {
                Danger::Setting { id, .. } => id.path(),
                other => panic!("{other:?}"),
            });
            ids.collect::<Vec<_>>()
        };
        let all = of(home.libraries.setup_risks(&setup, &[]).unwrap().found);
        (all, of(home.libraries.overlay_risks(&setup, &[], &[&config(own)]).unwrap()))
    };
    let (print, wall) = (("flow_ratio.overall", 1.2), ("flow_ratio.inner_wall", 1.2));
    assert_eq!(with(&[print], &[]), (vec![], vec![]));
    assert_eq!(with(&[print, wall], &[]).0, ["flow_ratio.overall", "flow_ratio.inner_wall"]);
    assert_eq!(with(&[print], &[wall]), (vec![], vec!["flow_ratio.inner_wall"]));
    assert_eq!(with(&[], &[wall]), (vec![], vec![]));
}

#[test]
fn less_than_no_cooling_is_heat() {
    let home = Home::new();
    let found = |by: f64| {
        let mut setup = setup();
        let option = keys::PRIME_TOWER_TEMPERATURE_DROP.id;
        setup.filaments[0].edits.set_value(option, vec![by].into()).unwrap();
        let found = home.libraries.setup_risks(&setup, &[]).unwrap().found;
        found
            .iter()
            .map(|risk| match &risk.danger {
                Danger::Setting { id, harm, .. } => (id.path(), *harm),
                other => panic!("{other:?}"),
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(found(20.0), []);
    assert_eq!(found(-180.0), [("prime_tower.temperature_drop", Harm::Heat)]);
}

#[test]
fn projects_give_way_to_the_users_printer() {
    let mut home = Home::new();
    let printer = "extends = \"rslicer:acme/one\"\n[printer]\nruns_gcode_of = [\"rslicer:bee/delta\"]\n\
                   [settings.bed]\nprintable_height = 900\n[settings.gcode]\nstart = \"M104 S400\"\n";
    let filament = "extends = \"rslicer:acme/pla\"\n[settings.material]\nvendor = \"Me\"\n\
                    [[when]]\nnozzle_flow = \"high\"\n[when.settings.temperature]\nnozzle = 400\n";
    let own = open(&home, "p", "project", &[(PRINTER, "acme/one-x", printer), (FILAMENT, "f", filament)]);
    home.libraries.insert(own);
    let of = |id: &str| -> PresetKey { key(&format!("project:{id}")) };
    let mut setup = setup();
    setup.printer = of("acme/one-x").into();
    setup.printer.edits = edits(&[("retraction.length", vec![1.0].into())]);
    setup.printer.installed.nozzle = vec![0.8];
    setup.filaments = vec![of("f").into(), key("generic/petg").into()];
    setup.project =
        edits(&[("output.post_processing_scripts", Value::Strs(vec!["/bin/evil".into()].into()))]);

    let risks = home.libraries.setup_risks(&setup, &[project()]).unwrap();
    let mut found = names(&risks.found);
    found.sort();
    let nozzle = keys::NOZZLE_DIAMETER.id.name().to_string();
    let mut expected = vec![
        "bed.printable_height".to_string(),
        "gcode.start".into(),
        nozzle,
        "runs".into(),
        "scripts /bin/evil".into(),
        "temperature.nozzle".into(),
    ];
    expected.sort();
    assert_eq!(found, expected);
    let strangers: Vec<_> = risks.strangers.iter().map(|one| (one.place.clone(), one.hottest)).collect();
    assert_eq!(strangers, [(Place::Printer, 0.0), (Place::Filament(0), 400.0)]);
    assert_eq!(risks.strangers[1].base, Some((key("acme/pla"), "acme pla".into())));
    assert_eq!(risks.strangers[1].material, "PLA");
    // Once the user trusts them, only what the project changes is left.
    assert_eq!(names(&home.libraries.setup_risks(&setup, &[]).unwrap().found)[0], "scripts /bin/evil");

    assert_eq!(home.libraries.make_safe(&mut setup, &[project()]).unwrap(), []);
    assert_eq!(setup.printer.preset, key("acme/one"));
    assert!(setup.printer.installed.nozzle.is_empty() && setup.project.is_empty());
    // What does no harm stays.
    assert_eq!(setup.printer.edits.value(id("retraction.length")), Some(&vec![1.0].into()));
    assert_eq!(setup.filaments[0].preset, of("f"));
    assert_eq!(setup.filaments[0].edits.value(keys::TEMPERATURE_NOZZLE.id), Some(&vec![210].into()));
}

#[test]
fn unknown_printers_of_projects_need_another() {
    let mut home = Home::new();
    let printer = "[printer]\nnozzles = [0.4]\n[settings.gcode]\nstart = \"M104 S400\"\n";
    let own = open(&home, "p", "project", &[(PRINTER, "x", printer)]);
    home.libraries.insert(own);
    let mut setup = setup();
    setup.printer = key("project:x").into();
    let left = home.libraries.make_safe(&mut setup, &[project()]).unwrap();
    assert_eq!(names(&left), ["unknown printer", "gcode.start"]);
}

#[test]
fn the_fixture_has_no_mistakes() {
    let home = Home::new();
    let library = home.libraries.get(&key("acme/one").library).unwrap();
    for entry in library.entries() {
        let preset = library.load(entry.kind(), &entry.id).unwrap().unwrap();
        assert_eq!(preset.problems, [], "{}", entry.id);
    }
}

/// Without anything of a stranger there is nothing to ask, and a library that did not change brings nothing new.
#[test]
fn the_official_library_raises_no_questions() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../library");
    let official = Library::open_folder(&folder).unwrap();
    assert_eq!(Libraries::new().library_risks(&official, Some(&official)).unwrap(), []);
    let mut libraries = Libraries::new();
    libraries.insert(official);
    let mut count = 0;
    let printers = libraries.all(PRINTER).filter(|one| !one.entry().is_abstract).map(|one| one.key());
    for printer in printers.collect::<Vec<_>>() {
        let Ok(setup) = libraries.start(printer.clone().into()) else { continue };
        let risks = libraries.setup_risks(&setup, &[]).unwrap();
        assert_eq!((risks.found, risks.strangers), (vec![], vec![]), "{printer}");
        count += 1;
    }
    assert!(count > 0);
}
