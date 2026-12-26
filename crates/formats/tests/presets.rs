//! Projects with their presets: saved on one computer, opened on others.

mod common;

use std::collections::BTreeMap;
use std::io::Cursor;
use std::path::Path;

use common::{add, assert_same, cube, edit, entry, read, rich, settings, unzip, zip};
use rslicer_config::{DynamicConfig, Lookup, OptionId, Value, keys};
use rslicer_formats::presets::{Carried, OpenError, Opened, Origin};
use rslicer_formats::threemf::{Export, Foreign, Project, SliceInfo, SlicedPlate};
use rslicer_model::{Document, EmbeddedPreset, HeightRange, Part};
use rslicer_presets::{Kind, Libraries, Library, PresetKey, Reference, Setup, usual_path};

const SETUP: &str = "Metadata/rslicer/setup.toml";

const OFFICIAL: &[(Kind, &str, &str)] = &[
    (
        Kind::Printer,
        "acme/one",
        r#"[printer]
maker = "Acme"
nozzles = [0.4, 0.2]
default_nozzle = 0.4
nozzle_flows = ["standard", "high"]
[settings.bed]
printable_area = [[0, 0], [256, 0], [256, 256], [0, 256]]
printable_height = 250
[settings.gcode]
start = "G28"
[settings.retraction]
length = 0.8
"#,
    ),
    (Kind::Process, "acme/standard", "[settings.layer]\nheight = 0.2\n[settings.wall]\nloops = 3\n"),
    (
        Kind::Filament,
        "generic/pla",
        "[settings.flow]\nmax_volumetric_speed = 12\n[settings.material]\ntype = \"PLA\"\n[settings.temperature]\n\
         nozzle = 210\n",
    ),
];

/// An added library, one preset of which extends another.
const SHOP: &[(Kind, &str, &str)] = &[
    (
        Kind::Filament,
        "shop/base",
        "extends = \"rslicer:generic/pla\"\nabstract = true\n[settings.temperature]\nnozzle = 215\n",
    ),
    (
        Kind::Filament,
        "shop/pla",
        "# From the shop\nextends = \"shop/base\"\n[settings.flow]\nmax_volumetric_speed = 20\n[[when]]\nnozzle = 0.2\n\
         [when.settings.flow]\nmax_volumetric_speed = 3\n",
    ),
];

const OWN: &[(Kind, &str, &str)] = &[
    (Kind::Printer, "garage", "extends = \"rslicer:acme/one\"\n[settings.retraction]\nlength = 1.1\n"),
    (
        Kind::Filament,
        "dry-pla",
        "extends = \"shop:shop/pla\"\n[for]\nprinter = \"garage\"\n[settings.temperature]\nnozzle = 222\n[[when]]\n\
         printer = \"garage\"\n[when.settings.flow]\nratio = 0.91\n",
    ),
];

fn library(id: &str, version: &str, presets: &[(Kind, &str, &str)]) -> Library {
    let folder = tempfile::tempdir().unwrap();
    let write = |path: &str, text: &str| {
        let path = folder.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    let manifest = format!("schema = 1\nid = \"{id}\"\nname = \"Test\"\nversion = \"{version}\"\n");
    write("library.toml", &manifest);
    for (kind, id, rest) in presets {
        let text = format!("schema = 1\nkind = \"{kind}\"\nid = \"{id}\"\nname = \"The {id}\"\n{rest}");
        write(&usual_path(*kind, &id.parse().unwrap()), &text);
    }
    let library = Library::open_folder(folder.path()).unwrap();
    let pack = rslicer_presets::pack::presets(&library, rslicer_presets::pack::Quality::Fast).unwrap();
    Library::from_pack(pack).unwrap()
}

fn computer(libraries: impl IntoIterator<Item = Library>) -> Libraries {
    let mut all = Libraries::new();
    libraries.into_iter().for_each(|library| drop(all.insert(library)));
    all
}

fn official() -> Library {
    library("rslicer", "1.0", OFFICIAL)
}

fn author() -> Libraries {
    computer([official(), library("shop", "3", SHOP), library("my", "", OWN)])
}

fn key(text: &str) -> PresetKey {
    text.parse::<Reference>().unwrap().within(&"rslicer".parse().unwrap())
}

fn id(name: &str) -> OptionId {
    OptionId::from_name(name).unwrap_or_else(|| panic!("{name}"))
}

/// A project of the author with changes everywhere.
fn project(printer: &str, filaments: &[&str]) -> Document {
    let mut setup = Setup::new(key(printer), key("acme/standard"), filaments.iter().map(|one| key(one)));
    setup.printer.installed.nozzle = vec![0.2];
    setup.printer.edits.set(keys::PRINTABLE_HEIGHT, 240.0);
    setup.process.edits.set(keys::WALL_LOOPS, 5);
    // One value for each kind of nozzle, and one that is left to the printer.
    let edits = &mut setup.filaments[0].edits;
    edits.set(keys::FILAMENT_MAX_VOLUMETRIC_SPEED, vec![2.5, 2.0].into());
    let lengths = Value::Floats([Some(0.3), None].into());
    edits.set_value(keys::FILAMENT_RETRACTION_LENGTH.id, lengths).unwrap();
    let colors = filaments.iter().map(|_| "#FF0000".into());
    setup.project.set(keys::FILAMENT_COLOUR, colors.collect());
    setup.project.set(keys::TRAVEL_SPEED, vec![321.0].into());
    let mut document = Document::default();
    document.set_setup(setup);
    add(&mut document, "Cube", [Part::new("Cube", cube(10.0))], &[[50.0, 50.0]]);
    document
}

fn save_with(document: &Document, libraries: &Libraries, foreign: Foreign) -> Vec<u8> {
    let addresses = BTreeMap::from([("shop".parse().unwrap(), "https://example.org/shop".to_owned())]);
    let carried = Carried::of(document, libraries, &addresses).unwrap();
    let config = document.libraries(libraries).compose(document.setup.as_ref().unwrap()).unwrap().config;
    let export = Export { presets: Some(&carried), foreign, ..Export::new(document, Some(&config)) };
    export.write(Cursor::new(Vec::new())).unwrap().into_inner()
}

fn save(document: &Document, libraries: &Libraries) -> Vec<u8> {
    save_with(document, libraries, Foreign::default())
}

#[track_caller]
fn open(project: &Project, libraries: &Libraries) -> Opened {
    project.open_presets(libraries).expect("the project has no presets").unwrap()
}

#[track_caller]
fn load(data: Vec<u8>, libraries: &Libraries) -> (Document, Opened) {
    let project = read(data);
    assert!(project.report.is_clean() && project.problems.is_empty(), "{project:?}");
    let opened = open(&project, libraries);
    let mut document = project.document;
    opened.clone().put_in(&mut document);
    (document, opened)
}

fn config(document: &Document, libraries: &Libraries) -> DynamicConfig {
    document.libraries(libraries).compose(document.setup.as_ref().unwrap()).unwrap().config
}

fn origins(opened: &Opened) -> Vec<&Origin> {
    opened.presets.iter().map(|one| &one.origin).collect()
}

#[track_caller]
fn assert_same_config(a: &DynamicConfig, b: &DynamicConfig) {
    let lines: Vec<_> = a.iter().filter(|(id, value)| b.value(*id) != Some(*value)).collect();
    let lines: Vec<_> =
        lines.iter().map(|(id, value)| format!("{id}: {value:?} / {:?}", b.value(*id))).collect();
    assert!(lines.is_empty() && a.len() == b.len(), "{}", lines.join("\n"));
}

#[test]
fn a_project_comes_back_as_it_was() {
    let libraries = author();
    let mut document = project("my:garage", &["my:dry-pla", "generic/pla"]);
    let content = rich();
    document.plates = content.plates;
    document.objects = content.objects;
    let mut before = document.clone();
    let (after, opened) = load(save(&document, &libraries), &libraries);
    assert_eq!(origins(&opened), [&Origin::Same; 4]);
    assert_eq!(opened.differences, []);
    assert_eq!(opened.dropped, []);
    assert_eq!(after.setup, document.setup);
    assert!(after.library.is_none());
    // Our files are not taken for something that came along.
    assert_eq!(after.info.files, []);
    before.info = after.info.clone();
    assert_same(&before, &after);
}

#[test]
fn changes_in_every_place_are_kept_in_our_names() {
    let libraries = author();
    let mut document = project("acme/one", &["generic/pla"]);
    document.plates.at_mut(0).settings = settings(&[("spiral_mode", "1")]);
    let object = document.objects.at_mut(0);
    object.settings = settings(&[("extruder", "1"), ("wall_loops", "7")]);
    let mut modifier = Part::new("Modifier", cube(3.0));
    modifier.kind = rslicer_model::PartKind::Modifier;
    modifier.settings = settings(&[("sparse_infill_density", "55%")]);
    object.parts.push(modifier);
    object.height_ranges =
        vec![HeightRange { from: 1.0 / 3.0, to: 4.5, settings: settings(&[("layer_height", "0.1")]) }];
    let data = save(&document, &libraries);
    let text = entry(&data, "Metadata/rslicer/overrides.toml");
    for line in ["[object.settings.wall]\nloops = 7", "density = \"55%\"", "height = 0.1"] {
        assert!(text.contains(line), "{text}");
    }
    assert_eq!(read(data.clone()).document.objects[0].settings, document.objects[0].settings);
    // Ours count where both files say something.
    let other = edit(&data, "Metadata/rslicer/overrides.toml", |text| {
        text.replace("loops = 7", "loops = 8").replace("55%", "66%").replace("= 0.1\n", "= 0.12\n")
    });
    let project = read(other);
    let object = &project.document.objects[0];
    assert_eq!(object.settings.get(keys::WALL_LOOPS), Some(8));
    assert_eq!(object.parts[1].settings.text(keys::SPARSE_INFILL_DENSITY.id).as_deref(), Some("66%"));
    assert_eq!(object.height_ranges[0].settings.get(keys::LAYER_HEIGHT), Some(0.12));
    assert_eq!(project.document.plates[0].settings, document.plates[0].settings);
    // A plate cannot have what nothing shows.
    let other = edit(&data, "Metadata/rslicer/overrides.toml", |text| {
        format!("{text}\n[[plate]]\nnumber = 1\nsettings.wall.loops = 9\n")
    });
    let project = read(other);
    assert_eq!(project.document.plates[0].settings, document.plates[0].settings);
    assert_eq!(project.report.invalid.len(), 1);
}

#[test]
fn another_computer_uses_the_copies() {
    let document = project("my:garage", &["my:dry-pla", "generic/pla"]);
    let data = save(&document, &author());
    let names: Vec<String> = unzip(&data).into_iter().map(|(name, _)| name).collect();
    let names: Vec<_> = names.iter().filter_map(|name| name.strip_prefix("Metadata/rslicer/")).collect();
    assert_eq!(
        names,
        [
            "setup.toml",
            "presets/my/library.toml",
            "presets/shop/library.toml",
            "presets/my/printers/garage.toml",
            "presets/my/filaments/dry-pla.toml",
            "presets/shop/filaments/shop/base.toml",
            "presets/shop/filaments/shop/pla.toml",
        ]
    );
    // Copies are the files of the author, with the comments.
    assert!(
        entry(&data, "Metadata/rslicer/presets/shop/filaments/shop/pla.toml").contains("# From the shop")
    );

    let other = computer([official()]);
    let (after, opened) = load(data, &other);
    let copy = Origin::Copy { here: None };
    assert_eq!(origins(&opened), [&copy, &Origin::Same, &copy, &Origin::Same]);
    assert_eq!(opened.differences, []);
    // Conditions on the printer still hold.
    assert_same_config(&config(&document, &author()), &config(&after, &other));
    let strangers = opened.strangers();
    assert_eq!(strangers.len(), 1);
    let risks = after.libraries(&other).setup_risks(after.setup.as_ref().unwrap(), &strangers).unwrap();
    assert_eq!(risks.strangers.len(), 2);
    // The user's libraries are as they were.
    assert_eq!(other.iter().len(), 1);

    // It is the same project when it is saved there and opened at home again.
    let data = save(&after, &other);
    let (home, opened) = load(data.clone(), &author());
    assert_eq!(origins(&opened), [&Origin::Same; 4]);
    assert_eq!(home.setup, document.setup);
    // And the copies are the same library every time.
    let (again, _) = load(data, &other);
    assert_eq!(again.library.as_ref().unwrap().id(), after.library.as_ref().unwrap().id());
    assert_eq!(again.setup, after.setup);
    assert_same(&again, &after);
    // Where to get the libraries is still known.
    let carried = Carried::of(&again, &other, &BTreeMap::new()).unwrap();
    let source = carried.libraries[&"shop".parse().unwrap()].source.as_deref();
    assert_eq!(source, Some("https://example.org/shop"));
}

#[test]
fn a_preset_of_the_same_name_does_not_take_the_place_of_a_copy() {
    let document = project("acme/one", &["my:dry-pla"]);
    let other = "[settings.material]\ntype = \"PETG\"\n[settings.temperature]\nnozzle = 260\n";
    let other = computer([official(), library("my", "", &[(Kind::Filament, "dry-pla", other)])]);
    let (mut after, opened) = load(save(&document, &author()), &other);
    assert_eq!(opened.presets[2].origin, Origin::Copy { here: Some(key("my:dry-pla")) });
    assert_eq!(opened.presets[2].name, "The dry-pla");
    assert_same_config(&config(&document, &author()), &config(&after, &other));

    // With both in one project, each stays what it is.
    after.setup.as_mut().unwrap().edit().filaments.push(key("my:dry-pla").into());
    let before = config(&after, &other);
    let data = save(&after, &other);
    let (after, opened) = load(data.clone(), &other);
    assert_eq!(origins(&opened)[2..], [&Origin::Copy { here: None }, &Origin::Same]);
    assert_same_config(&before, &config(&after, &other));
    let bare = computer([official()]);
    assert_same_config(&before, &config(&load(data, &bare).0, &bare));
}

#[test]
fn a_condition_on_a_copied_printer_needs_a_copy_of_the_filament() {
    // The filament is the same here, but not the printer that it has a condition on.
    let document = project("my:garage", &["my:dry-pla"]);
    let mut own = OWN.to_vec();
    own[0].2 = "extends = \"rslicer:acme/one\"\n";
    let other = computer([official(), library("shop", "3", SHOP), library("my", "", &own)]);
    let (after, opened) = load(save(&document, &author()), &other);
    assert!(matches!(origins(&opened)[..], [Origin::Copy { .. }, Origin::Same, Origin::Copy { .. }]));
    assert_same_config(&config(&document, &author()), &config(&after, &other));
}

#[test]
fn another_version_of_a_library_is_used_and_shown() {
    let document = project("acme/one", &["generic/pla"]);
    let data = save(&document, &author());
    let mut newer = OFFICIAL.to_vec();
    newer[0].2 = "[printer]\nmaker = \"Acme\"\nnozzles = [0.4, 0.2]\nnozzle_flows = [\"standard\", \"high\"]\n[settings.bed]\n\
                  printable_area = [[0, 0], [256, 0], [256, 256], [0, 256]]\n[settings.gcode]\nstart = \"G28 X\"\n\
                  [settings.retraction]\nlength = 0.5\n";
    let other = computer([library("rslicer", "1.1", &newer)]);
    let (mut after, mut opened) = load(data, &other);
    let changed = Origin::Changed { saved: Some("1.0".into()), here: "1.1".into() };
    assert_eq!(origins(&opened), [&changed, &Origin::Same, &Origin::Same]);
    let ids: Vec<OptionId> = opened.differences.iter().map(|one| one.id).collect();
    assert_eq!(ids.len(), 2, "{ids:?}");
    assert!(ids.contains(&id("retraction.length")) && ids.contains(&keys::MACHINE_START_GCODE.id));
    assert_eq!(config(&after, &other).get(keys::RETRACTION_LENGTH).unwrap()[0], 0.5);
    // The user can have the old values.
    assert_eq!(opened.keep_saved(), []);
    opened.put_in(&mut after);
    assert_same_config(&config(&document, &author()), &config(&after, &other));
}

#[test]
fn missing_presets_are_made_up_or_named() {
    let document = project("acme/one", &["shop:shop/pla", "shop:shop/pla", "generic/pla"]);
    let data = save(&document, &author());
    // A computer whose program does not know the printer yet, and a project without the copies.
    let files: Vec<_> =
        unzip(&data).into_iter().filter(|(name, _)| !name.contains("/presets/shop/")).collect();
    let data = zip(&files);
    let other = computer([library("rslicer", "0.9", &OFFICIAL[1..])]);
    let (after, opened) = load(data.clone(), &other);
    let shop = Some("https://example.org/shop");
    let missing = |source: Option<&str>| Origin::Missing { source: source.map(Into::into) };
    assert_eq!(
        origins(&opened),
        [&missing(None), &Origin::Same, &missing(shop), &missing(shop), &Origin::Same]
    );
    assert_eq!((opened.differences, opened.dropped), (vec![], vec![]));
    let (mut before, mut now) = (config(&document, &author()), config(&after, &other));
    // This is a text with a form of its own in our files.
    for config in [&mut before, &mut now] {
        config.remove(keys::FILAMENT_RAMMING_PARAMETERS);
    }
    assert_same_config(&before, &now);

    // Without a configuration there is nothing to make them from.
    let files: Vec<_> =
        unzip(&data).into_iter().filter(|(name, _)| name != "Metadata/project_settings.config").collect();
    let error = read(zip(&files)).open_presets(&other).unwrap().unwrap_err();
    assert!(matches!(&error, OpenError::Missing(all) if all.len() == 3));
    assert!(error.to_string().contains("`The shop/pla` (from https://example.org/shop)"), "{error}");
}

#[test]
fn newer_files_are_used_as_far_as_they_are_understood() {
    let libraries = author();
    let document = project("acme/one", &["my:dry-pla"]);
    let data = edit(&save(&document, &libraries), SETUP, |text| {
        let text = text.replace("schema = 1", "schema = 7").replace("[process]", "[process]\nmagic = 1");
        text.replace("[process.settings.wall]", "[process.settings.wall]\nsparkle = true")
    });
    let project = read(data);
    let carried = project.presets.as_ref().unwrap();
    assert!(carried.is_newer());
    assert_eq!(project.report.unknown, ["process.magic", "wall.sparkle"]);
    assert_eq!(open(&project, &libraries).setup, **document.setup.as_ref().unwrap());

    // A copy from a newer version keeps what is not understood when the project is saved again.
    let path = "Metadata/rslicer/presets/my/filaments/dry-pla.toml";
    let data = edit(&save(&document, &libraries), path, |text| {
        text.replace("schema = 1", "schema = 7").replace("[for]", "[future]\na = 1\n[for]")
    });
    let other = computer([official()]);
    let (after, _) = load(data.clone(), &other);
    assert_eq!(entry(&save(&after, &other), path), entry(&data, path).replace("'", "\""));
}

#[test]
fn without_our_files_the_configuration_counts() {
    let libraries = author();
    let document = project("my:garage", &["my:dry-pla"]);
    let data = save(&document, &libraries);
    let before = config(&document, &libraries);
    let check = |project: &Project| {
        assert!(project.presets.is_none() && project.open_presets(&libraries).is_none());
        let read = &project.document.profiles.project;
        assert!(before.iter().all(|(id, _)| read.text(id) == before.text(id)));
    };
    let files: Vec<_> = unzip(&data).into_iter().filter(|(name, _)| !name.contains("/rslicer/")).collect();
    let project = read(zip(&files));
    assert_eq!(project.problems, []);
    check(&project);
    for broken in ["", "schema = 1", "a = [", "schema = 0", "\0"] {
        let project = read(edit(&data, SETUP, |_| broken.into()));
        assert_eq!(project.problems.len(), 1, "{broken}");
        check(&project);
    }
}

#[test]
fn other_programs_get_what_they_got_before() {
    let libraries = author();
    let document = project("my:garage", &["my:dry-pla"]);
    let config = config(&document, &libraries);
    let plain = Export::new(&document, Some(&config)).write(Cursor::new(Vec::new())).unwrap().into_inner();
    let without = |data: &[u8]| -> Vec<_> {
        unzip(data).into_iter().filter(|(name, _)| !name.starts_with("Metadata/rslicer/")).collect()
    };
    assert_eq!(without(&save(&document, &libraries)), unzip(&plain));

    let mut options = DynamicConfig::new();
    options.set(keys::PRINTER_SETTINGS_ID, "Garage".into());
    options.set(keys::WALL_LOOPS, 99);
    options.set(keys::PRINTHOST_APIKEY, "secret".into());
    let json = "{\"type\":\"machine\",\"name\":\"Garage\"}";
    let presets = vec![EmbeddedPreset { kind: rslicer_model::PresetKind::Printer, json: json.into() }];
    let mut document = document;
    document
        .info
        .edit()
        .presets
        .push(EmbeddedPreset { kind: rslicer_model::PresetKind::Printer, json: "{\"name\":\"Old\"}".into() });
    let data = save_with(&document, &libraries, Foreign { options, presets });
    let text = entry(&data, "Metadata/project_settings.config");
    assert!(text.contains("\"printer_settings_id\": \"Garage\""), "{text}");
    assert!(text.contains("\"wall_loops\": \"5\"") && !text.contains("secret"));
    assert_eq!(entry(&data, "Metadata/machine_settings_1.config"), json);
    assert!(unzip(&data).iter().all(|(name, _)| name != "Metadata/machine_settings_2.config"));
}

#[test]
fn printers_get_no_presets() {
    let libraries = author();
    let document = project("my:garage", &["my:dry-pla"]);
    let carried = Carried::of(&document, &libraries, &BTreeMap::new()).unwrap();
    let write = |is_only_gcode| {
        let info = SliceInfo { plate: 1, ..SliceInfo::default() };
        let sliced = vec![SlicedPlate { info, gcode: Box::new(&b"G28\n"[..]), layout: None }];
        let export =
            Export { presets: Some(&carried), is_only_gcode, sliced, ..Export::new(&document, None) };
        unzip(&export.write(Cursor::new(Vec::new())).unwrap().into_inner())
    };
    let count =
        |files: Vec<(String, Vec<u8>)>| files.iter().filter(|(name, _)| name.contains("rslicer")).count();
    assert_eq!(count(write(true)), 0);
    assert!(count(write(false)) > 0);
}

#[test]
fn how_to_reach_a_printer_is_never_saved() {
    let own = [(
        Kind::Printer,
        "garage",
        "extends = \"rslicer:acme/one\"\n[settings]\nprinthost_apikey = \"secret\"\n",
    )];
    let libraries = computer([official(), library("my", "", &own)]);
    let mut document = project("my:garage", &["generic/pla"]);
    let setup = document.setup.as_mut().unwrap().edit();
    setup.printer.edits.set(keys::PRINTHOST_APIKEY, "secret".into());
    setup.project.set(keys::PRINTHOST_APIKEY, "secret".into());
    let carried = Carried::of(&document, &libraries, &BTreeMap::new()).unwrap();
    let export = Export { presets: Some(&carried), ..Export::new(&document, None) };
    for (name, data) in unzip(&export.write(Cursor::new(Vec::new())).unwrap().into_inner()) {
        assert!(!String::from_utf8_lossy(&data).contains("secret"), "{name}");
    }
}

/// A project with other copies of presets.
fn with_copies(files: &[(&str, String)]) -> Vec<u8> {
    let data = save(&project("acme/one", &["my:dry-pla"]), &author());
    let mut all: Vec<_> = unzip(&data).into_iter().filter(|(name, _)| !name.contains("/presets/")).collect();
    all.extend(
        files.iter().map(|(name, text)| (format!("Metadata/rslicer/presets/{name}"), text.clone().into())),
    );
    zip(&all)
}

fn filament(id: &str, rest: &str) -> String {
    format!("schema = 1\nkind = \"filament\"\nid = \"{id}\"\nname = \"X\"\n{rest}")
}

#[test]
fn hostile_copies_do_no_harm() {
    let other = computer([official()]);
    let is_missing = |data: Vec<u8>| {
        let opened = open(&read(data), &other);
        matches!(opened.presets[2].origin, Origin::Missing { .. })
    };
    // A copy counts by what it says it is, not by its path.
    let good = filament("dry-pla", "extends = \"rslicer:generic/pla\"\n");
    assert!(!is_missing(with_copies(&[("my/../../x.toml", good.clone())])));
    // Presets that extend each other in a circle, or something that is not there.
    let circle = [
        ("my/a.toml", filament("dry-pla", "extends = \"b\"\n")),
        ("my/b.toml", filament("b", "extends = \"dry-pla\"\n")),
    ];
    assert!(is_missing(with_copies(&circle)));
    assert!(is_missing(with_copies(&[("my/a.toml", filament("dry-pla", "extends = \"zzz:b\"\n"))])));
    let line: Vec<(String, String)> = (0..16)
        .map(|i| {
            let id = if i == 0 { "dry-pla".into() } else { format!("p{i}") };
            (format!("my/{i}.toml"), filament(&id, &format!("extends = \"p{}\"\n", i + 1)))
        })
        .chain([("my/end.toml".into(), filament("p16", ""))])
        .collect();
    let line: Vec<_> = line.iter().map(|(name, text)| (name.as_str(), text.clone())).collect();
    assert!(is_missing(with_copies(&line)));
    let many = format!("extends = \"rslicer:generic/pla\"\n{}", "[[when]]\nnozzle = 9\n".repeat(5001));
    let project = read(with_copies(&[("my/a.toml", filament("dry-pla", &many))]));
    assert_eq!(project.problems.len(), 1);
    // Nobody can bring official presets.
    let fake =
        "schema = 1\nkind = \"process\"\nid = \"acme/standard\"\nname = \"X\"\nsettings.wall.loops = 1\n";
    let data = with_copies(&[("rslicer/a.toml", fake.into()), ("my/a.toml", good)]);
    let project = read(data);
    assert_eq!(project.presets.as_ref().unwrap().copies().count(), 1);
    assert_eq!(open(&project, &computer([official()])).presets[1].origin, Origin::Same);
    // Damaged ones are named and left out.
    let project = read(with_copies(&[("my/a.toml", "x".into()), ("m_y/b.toml", filament("dry-pla", ""))]));
    assert_eq!(project.problems.len(), 1);
    assert_eq!(project.problems[0].details.len(), 2);
}

#[test]
fn a_change_that_does_not_go_with_the_printer_is_dropped() {
    let data = edit(&save(&project("acme/one", &["generic/pla"]), &author()), SETUP, |text| {
        format!("{text}\n[project.printer.retraction]\nlength = {{ each = [1, 2, 3, 4, 5] }}\n")
    });
    let project = read(data);
    let opened = open(&project, &author());
    assert_eq!(opened.dropped, [keys::RETRACTION_LENGTH.id]);
}

/// Changes random places of our files. Nothing may panic, take long or be accepted that cannot be composed.
#[test]
fn damaged_files_are_survived() {
    let mut random = common::random();
    let data = save(&project("my:garage", &["my:dry-pla", "shop:shop/pla"]), &author());
    let files = unzip(&data);
    let ours: Vec<usize> = (0..files.len()).filter(|i| files[*i].0.contains("/rslicer/")).collect();
    let computers = [author(), computer([official()]), Libraries::new()];
    for _ in 0..common::from_env("FILES", 300) {
        let mut files = files.clone();
        let index = ours[random(ours.len())];
        common::mangle(&mut files[index].1, &mut random);
        let project = read(zip(&files));
        for libraries in &computers {
            if let Some(Ok(opened)) = project.open_presets(libraries) {
                let mut document = project.document.clone();
                opened.put_in(&mut document);
                config(&document, libraries);
                save(&document, libraries);
            }
        }
    }
}

#[test]
fn paths_of_copies_stay_in_their_folder() {
    let document = project("my:garage", &["my:dry-pla"]);
    let carried = Carried::of(&document, &author(), &BTreeMap::new()).unwrap();
    for (_, key) in carried.copies() {
        assert!(
            Path::new(key.id.as_str()).components().all(|c| matches!(c, std::path::Component::Normal(_)))
        );
    }
}

/// As many conditions as a project can have, for as many filaments and nozzles as possible.
#[test]
fn the_largest_presets_take_a_reasonable_time() {
    let start = std::time::Instant::now();
    let when =
        "[[when]]\nnozzle = 0.4\n[when.settings.flow]\nratio = 0.9\nmax_volumetric_speed = 3\n".repeat(300);
    let mut copies = Vec::new();
    for index in 0..16 {
        let next = if index == 15 { "rslicer:generic/pla".to_owned() } else { format!("p{}", index + 1) };
        let id = if index == 0 { "dry-pla".to_owned() } else { format!("p{index}") };
        copies.push((format!("my/{index}.toml"), filament(&id, &format!("extends = \"{next}\"\n{when}"))));
    }
    let copies: Vec<_> = copies.iter().map(|(name, text)| (name.as_str(), text.clone())).collect();
    let data = edit(&with_copies(&copies), SETUP, |text| {
        let filaments = "[[filaments]]\npreset = \"my:dry-pla\"\n".repeat(63);
        let nozzles = vec!["0.4"; 64].join(", ");
        text.replace("nozzle = [0.2]", &format!("nozzle = [{nozzles}]")).replacen(
            "[project",
            &format!("{filaments}[project"),
            1,
        )
    });
    let other = computer([official()]);
    let project = read(data);
    let read = start.elapsed();
    let opened = open(&project, &other);
    let open = start.elapsed();
    let strangers = opened.strangers();
    let mut document = project.document;
    opened.put_in(&mut document);
    document.libraries(&other).setup_risks(document.setup.as_ref().unwrap(), &strangers).unwrap();
    println!("read {read:.1?}, open {:.1?}, risks {:.1?}", open - read, start.elapsed() - open);
    assert!(start.elapsed().as_secs() < 20);
}

/// With the printers of the official library, some of which have several tools with different nozzles.
#[test]
fn official_presets_come_back_and_can_be_made_up() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../library");
    let libraries = computer([Library::open_folder(&folder).unwrap()]);
    let printers = libraries.all(Kind::Printer).filter(|one| !one.entry().is_abstract).enumerate();
    let some =
        printers.filter(|(index, one)| index % 10 == 0 || one.entry().id.as_str().starts_with("bambu/"));
    let mut count = 0;
    for (_, printer) in some {
        let printer = printer.key();
        let facts = libraries.facts(&printer, None).unwrap();
        let process = libraries.offered(Kind::Process, &facts).next().unwrap().key();
        let filaments = libraries.offered(Kind::Filament, &facts).take(3).map(|one| one.key());
        let mut document = Document::default();
        document.set_setup(Setup::new(printer.clone(), process, filaments));
        let project = read(save(&document, &libraries));
        assert!(project.report.is_clean() && project.problems.is_empty(), "{printer}: {project:?}");
        let opened = open(&project, &libraries);
        assert!(
            opened.presets.iter().all(|one| one.origin == Origin::Same),
            "{printer}: {:?}",
            opened.presets
        );
        assert_eq!((opened.differences, opened.dropped), (vec![], vec![]), "{printer}");
        // Another computer has nothing at all.
        let opened = open(&project, &Libraries::new());
        assert_eq!((opened.differences, opened.dropped), (vec![], vec![]), "{printer} made up");
        count += 1;
    }
    assert!(count > 40);
}
