//! From chosen presets to the configuration that is sliced.

use crate::common;

use std::path::Path;
use std::sync::Arc;

use common::{id, key, library};
use rslicer_config::enums::{BedType, NozzleFlow, NozzleMaterial};
use rslicer_config::variants::{Table, expand_to_extruders, select_filament_variants};
use rslicer_config::{DynamicConfig, List, Lookup, OptionId, Per, Percent, Role, Setting, Value, keys};
use rslicer_presets::{
    ComposeError, Composition, DEFAULT_COLOR, Installed, Kind, Libraries, Library, Setup, Source, Trace,
};

/// The printer of the fixture, whose nozzles come in two flow types.
fn p1s() -> (Libraries, Setup) {
    let mut libraries = Libraries::new();
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/library");
    libraries.insert(Library::open_folder(&folder).unwrap());
    let setup = Setup::new(key("bambu/p1s"), key("bambu/standard-0.20"), [key("bambu/pla-basic")]);
    (libraries, setup)
}

const TWO: &str = r#"
[printer]
nozzles = [0.4, 0.6]
default_nozzle = 0.4
nozzle_flows = ["standard", "high"]
tools = 2
unsupported_plates = ["high_temperature"]
[installed]
nozzle = [0.4, 0.6]
nozzle_material = ["brass", "hardened_steel"]
[settings.extruder]
type = ["direct_drive", "bowden"]
offset = [[0, 0], [25, 0]]
[settings.retraction]
length = 0.8
[settings.limits.max_speed]
x = 300
[[when]]
tool = 2
[when.settings.retraction]
length = 3
[[when]]
tool = 2
mode = "quiet"
[when.settings.limits.max_speed]
x = 100
"#;

const PLA: &str = r#"
[settings.temperature]
nozzle = 210
[settings.drying.ams]
time = [8, 12]
[[when]]
nozzle = 0.6
[when.settings.temperature]
nozzle = 225
[[when]]
extruder = "bowden"
[when.settings.retraction]
length = 5
[[when]]
nozzle_flow = "high"
[when.settings.temperature]
nozzle = 230
"#;

/// Printers with two different tools, of which one can print any filament with any of them.
fn two() -> (Libraries, Setup, tempfile::TempDir) {
    let folder = tempfile::tempdir().unwrap();
    let any = TWO.replace("tools = 2", "tools = 2\nmaker = \"Bambu Lab\"");
    let mut libraries = Libraries::new();
    let list =
        "[settings.speed]\nouter_wall = 60\n[[when]]\ntool = 2\n[when.settings.speed]\nouter_wall = 40\n";
    libraries.insert(library(
        folder.path(),
        "rslicer",
        &[
            (Kind::Printer, "two", TWO),
            (Kind::Printer, "any", &any),
            (Kind::Printer, "many", "[printer]\ntools = 4000000000\n"),
            (Kind::Filament, "pla", PLA),
            (Kind::Filament, "petg", "[settings.temperature]\nnozzle = 240\n"),
            (Kind::Process, "fine", list),
        ],
    ));
    let setup = Setup::new(key("two"), key("fine"), [key("pla"), key("pla"), key("petg")]);
    (libraries, setup, folder)
}

fn floats(config: &DynamicConfig, name: &str) -> Vec<Option<f64>> {
    match config.value(id(name)) {
        Some(Value::Floats(list)) => list.to_vec(),
        Some(Value::Ints(list)) => list.iter().map(|value| value.map(f64::from)).collect(),
        other => panic!("{name} is {other:?}"),
    }
}

fn numbers(config: &DynamicConfig, name: &str) -> Vec<f64> {
    floats(config, name).into_iter().map(|value| value.expect("it is set")).collect()
}

fn names(list: List<Arc<str>>) -> Vec<String> {
    list.iter().map(|name| name.to_string()).collect()
}

/// `nil` is `None`.
fn list(values: &[Option<f64>]) -> Value {
    Value::Floats(values.iter().copied().collect())
}

#[test]
fn every_nozzle_that_fits_has_a_slot() {
    let (libraries, setup) = p1s();
    let config = libraries.compose(&setup).unwrap().config;
    let variants = ["Direct Drive Standard", "Direct Drive High Flow"];
    for table in [Table::Printer, Table::Process, Table::Filament] {
        let (ids, slots) = table.keys();
        assert_eq!(config.get(ids).unwrap()[..], [1, 1]);
        assert_eq!(names(config.get(slots).unwrap()), variants);
    }
    assert_eq!(names(config.get(keys::BOOKKEEPING_EXTRUDER_VARIANTS).unwrap()), [variants.join(",")]);
    assert_eq!(numbers(&config, "speed.inner_wall"), [300.0, 400.0]);
    assert_eq!(numbers(&config, "flow.max_volumetric_speed"), [21.0, 29.0]);
    // Normal and quiet mode for each.
    assert_eq!(numbers(&config, "limits.max_speed.x"), [500.0, 200.0, 500.0, 200.0]);
    // What a filament does not say is up to the printer.
    assert_eq!(numbers(&config, "retraction.length"), [0.8, 0.8]);
    let retraction = config.value(keys::FILAMENT_RETRACTION_LENGTH.id);
    assert_eq!(retraction, Some(&list(&[None, Some(0.4)])));
    assert_eq!(config.get(keys::NOZZLE_DIAMETER).unwrap()[..], [0.4]);
    assert_eq!(config.get(keys::NOZZLE_FLOW).unwrap()[..], [NozzleFlow::Standard]);
}

/// Checks that the slicer reads for every tool and filament what the presets have for what is installed.
fn check_picks(composition: &Composition, tools: &[usize]) {
    let mut config = composition.config.clone();
    expand_to_extruders(&mut config);
    select_filament_variants(&mut config, &[]);
    let parts = [&composition.printer, &composition.process].into_iter().chain(&composition.filaments);
    let mut compared = 0;
    for (number, part) in parts.enumerate() {
        let is_filament = number >= 2;
        for (tool, slot) in part.installed.iter().enumerate() {
            let place = &part.places[*slot];
            let position = if is_filament { number - 2 } else { tool };
            assert_eq!(place.tool as usize, if is_filament { tools[number - 2] } else { tool + 1 });
            for (id, value) in part.chain.resolve(&place.facts).iter() {
                let found = config.value(id).unwrap();
                let (stride, wanted) = match id.def().per {
                    Some(Per::MachineMode) => (2, value.select([0])),
                    Some(Per::Extruder) => (1, value.select([tool])),
                    Some(_) if value.list_len() == Some(1) => (1, value.clone()),
                    _ => continue,
                };
                assert_eq!(found.select([position * stride]), wanted, "{id} of tool {}", tool + 1);
                compared += 1;
            }
        }
    }
    assert!(compared > 10);
}

#[test]
fn the_slicer_picks_what_is_installed() {
    let (libraries, mut setup) = p1s();
    for flow in ["standard", "high"] {
        for nozzle in [0.2, 0.4] {
            setup.printer.installed =
                Installed { nozzle: vec![nozzle], nozzle_flow: vec![flow.into()], ..Default::default() };
            let composition = libraries.compose(&setup).unwrap();
            assert_eq!(composition.config.get(keys::NOZZLE_DIAMETER).unwrap()[..], [nozzle]);
            check_picks(&composition, &[1]);
        }
    }
    let (libraries, mut setup, _folder) = two();
    check_picks(&libraries.compose(&setup).unwrap(), &[1, 2, 1]);
    setup.printer.preset = key("any");
    setup.project.set(keys::PROJECT_FILAMENT_TO_EXTRUDER, [2, 1, 7].into());
    check_picks(&libraries.compose(&setup).unwrap(), &[2, 1, 1]);
}

#[test]
fn tools_differ() {
    let (libraries, setup, _folder) = two();
    let composition = libraries.compose(&setup).unwrap();
    let config = &composition.config;
    let variants = ["Direct Drive Standard", "Direct Drive High Flow", "Bowden Standard", "Bowden High Flow"];
    assert_eq!(config.get(keys::BOOKKEEPING_PROCESS_VARIANT_EXTRUDERS).unwrap()[..], [1, 1, 2, 2]);
    assert_eq!(names(config.get(keys::BOOKKEEPING_PRINTER_VARIANTS).unwrap()), variants);
    assert_eq!(config.get(keys::NOZZLE_DIAMETER).unwrap()[..], [0.4, 0.6]);
    let (brass, steel) = (NozzleMaterial::Brass, NozzleMaterial::HardenedSteel);
    assert_eq!(config.get(keys::NOZZLE_MATERIAL).unwrap()[..], [brass, brass, steel, steel]);
    assert_eq!(numbers(config, "retraction.length"), [0.8, 0.8, 3.0, 3.0]);
    assert_eq!(numbers(config, "speed.outer_wall"), [60.0, 60.0, 40.0, 40.0]);
    let speeds = [300.0, 300.0, 300.0, 300.0, 300.0, 100.0, 300.0, 100.0];
    assert_eq!(numbers(config, "limits.max_speed.x"), speeds);
    let offsets = config.get(keys::EXTRUDER_OFFSET).unwrap();
    assert_eq!((offsets[0].x, offsets[1].x, offsets.len()), (0.0, 25.0, 2));

    // Each filament is printed with the tool of its number, and begins with the nozzles of that.
    assert_eq!(config.get(keys::PROJECT_FILAMENT_TO_EXTRUDER).unwrap()[..], [1, 2, 1]);
    let own = names(config.get(keys::BOOKKEEPING_FILAMENT_VARIANTS).unwrap());
    assert_eq!(own[..4], variants);
    assert_eq!(own[4..8], [variants[2], variants[3], variants[0], variants[1]]);
    assert_eq!(
        config.get(keys::BOOKKEEPING_FILAMENT_INDICES).unwrap()[..],
        [1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3]
    );
    let temperatures = numbers(config, "temperature.nozzle");
    assert_eq!(temperatures[..8], [210.0, 230.0, 225.0, 230.0, 225.0, 230.0, 210.0, 230.0]);
    // One filament changer for each tool, and mixed nozzles have the usual one stand in.
    assert_eq!(config.get(keys::EXTRUDER_AMS_COUNT).unwrap().len(), 2);
    let mut setup = setup;
    setup.project.set(keys::NOZZLE_FLOW, [NozzleFlow::Hybrid, NozzleFlow::High].into());
    let composition = libraries.compose(&setup).unwrap();
    let types = composition.config.get(keys::NOZZLE_FLOW).unwrap();
    assert_eq!(types[..], [NozzleFlow::Hybrid, NozzleFlow::High]);
    assert_eq!(composition.printer.installed, [0, 3]);
}

/// Every setting is there, with as many values as the slicer reads.
#[test]
fn configurations_are_complete() {
    let (libraries, setup, _folder) = two();
    let config = libraries.compose(&setup).unwrap().config;
    for option in OptionId::all() {
        let def = option.def();
        let value = config.value(option);
        match def.role {
            Role::Setting => assert!(value.is_some(), "{option} is missing"),
            Role::Connection => assert_eq!(value, None, "{option}"),
            Role::Bookkeeping => {}
        }
        let slots = match Table::of(option) {
            Some((Table::Filament, _)) => 12,
            Some((_, stride)) => 4 * stride,
            None => continue,
        };
        assert_eq!(value.and_then(Value::list_len), Some(slots), "{option}");
    }
    let names = [
        "bookkeeping.filament_indices",
        "bookkeeping.filament_variants",
        "bookkeeping.process_variant_extruders",
        "bookkeeping.process_variants",
        "bookkeeping.printer_variant_extruders",
        "bookkeeping.printer_variants",
        "bookkeeping.extruder_variants",
        "bookkeeping.drying_value_count",
        "bookkeeping.printer_model",
    ];
    let bookkeeping = config.ids().filter(|id| id.def().role == Role::Bookkeeping);
    assert!(bookkeeping.into_iter().all(|id| names.contains(&id.path())));
}

#[test]
fn g_code_knows_the_model_by_its_maker_and_name() {
    let folder = tempfile::tempdir().unwrap();
    let model = "extends = \"base\"\n[printer]\nmodel = \"Acme Mk3\"\n";
    let mut libraries = Libraries::new();
    libraries.insert(library(
        &folder.path().join("a"),
        "rslicer",
        &[
            (Kind::Printer, "base", "abstract = true\n[printer]\nmaker = \"Acme\"\n"),
            (Kind::Printer, "one", "extends = \"base\"\n"),
            (Kind::Printer, "three", model),
            (Kind::Printer, "bare", ""),
            (Kind::Filament, "pla", PLA),
            (Kind::Process, "fine", ""),
        ],
    ));
    // Users call theirs what they like, but it is still the same model.
    let garage = (Kind::Printer, "garage", "extends = \"rslicer:one\"\n");
    libraries.insert(library(&folder.path().join("b"), "my", &[garage, (Kind::Printer, "made", "")]));
    let three = model.replace("base", "rslicer:base");
    let copies = [
        (Kind::Printer, "my/garage", "extends = \"rslicer:one\"\n"),
        (Kind::Printer, "other/three", &*three),
    ];
    libraries.insert(library(&folder.path().join("c"), "project-1", &copies));
    for (printer, expected) in [
        ("rslicer:one", "Acme one"),
        ("rslicer:three", "Acme Mk3"),
        ("rslicer:bare", "bare"),
        ("my:garage", "Acme one"),
        ("my:made", "made"),
        // A project has a copy of the user's printer, which is still no model.
        ("project-1:my/garage", "Acme one"),
        ("project-1:other/three", "Acme Mk3"),
    ] {
        let setup = Setup::new(key(printer), key("fine"), [key("pla")]);
        let config = libraries.compose(&setup).unwrap().config;
        assert_eq!(&*config.get_or_default(keys::BOOKKEEPING_PRINTER_MODEL), expected);
    }
}

#[test]
fn another_nozzle_brings_its_values() {
    let (libraries, mut setup) = p1s();
    // The name has the maker in it already.
    let model = libraries.compose(&setup).unwrap().config.get_or_default(keys::BOOKKEEPING_PRINTER_MODEL);
    assert_eq!(&*model, "Bambu Lab P1S");
    let height = |setup: &Setup| {
        let config = libraries.compose(setup).unwrap().config;
        let speed = numbers(&config, "flow.max_volumetric_speed")[0];
        (numbers(&config, "layer.max_height")[0], speed)
    };
    assert_eq!(height(&setup), (0.28, 21.0));
    setup.printer.installed.nozzle = vec![0.2];
    assert_eq!(height(&setup), (0.14, 2.0));
    // A nozzle that is changed like a setting is just as much another nozzle.
    setup.printer.installed.nozzle.clear();
    setup.project.set(keys::NOZZLE_DIAMETER, [0.2].into());
    assert_eq!(height(&setup), (0.14, 2.0));
    // One that the printer is not sold with gets a slot of its own.
    setup.project = DynamicConfig::new();
    setup.printer.installed.nozzle_flow = vec!["tpu_high".into()];
    let composition = libraries.compose(&setup).unwrap();
    assert_eq!(composition.printer.installed, [2]);
    check_picks(&composition, &[1]);
}

#[test]
fn edits_are_for_all_slots_or_for_each() {
    let (libraries, mut setup, _folder) = two();
    let speed = keys::SPEED_OUTER_WALL.id;
    let limit = id("limits.max_speed.x");
    let mut compose = |edit: Value, on: OptionId| {
        let edits = if on == speed { &mut setup.process.edits } else { &mut setup.printer.edits };
        *edits = [(on, edit)].into_iter().collect();
        libraries.compose(&setup).map(|composition| floats(&composition.config, on.name()))
    };
    let some = |list: &[f64]| list.iter().map(|value| Some(*value)).collect::<Vec<_>>();
    assert_eq!(compose(list(&[Some(9.0)]), speed).unwrap(), some(&[9.0; 4]));
    let one = list(&[None, Some(9.0), None, None]);
    assert_eq!(compose(one, speed).unwrap(), some(&[60.0, 9.0, 40.0, 40.0]));
    // One for each tool.
    assert_eq!(compose(list(&[Some(7.0), None]), speed).unwrap(), some(&[7.0, 7.0, 40.0, 40.0]));
    let error = compose(list(&[Some(1.0); 3]), speed).unwrap_err();
    assert!(matches!(error, ComposeError::Slots { found: 3, known: 4, .. }), "{error}");
    compose(list(&[Some(1.0)]), speed).unwrap();
    // One for each slot is for both modes.
    let both = list(&[Some(50.0), None, None, None]);
    let speeds = [50.0, 50.0, 300.0, 300.0, 300.0, 100.0, 300.0, 100.0];
    assert_eq!(compose(both, limit).unwrap(), some(&speeds));
}

#[test]
fn projects_go_before_presets_and_edits() {
    let (libraries, mut setup, _folder) = two();
    let temperature = keys::TEMPERATURE_NOZZLE.id;
    setup.filaments[2].edits.set_value(temperature, Value::Ints([Some(250)].into())).unwrap();
    setup.process.edits.set(keys::WALL_LOOPS, 4);
    let get = |setup: &Setup| {
        let config = libraries.compose(setup).unwrap().config;
        (numbers(&config, "temperature.nozzle")[8..].to_vec(), config.get(keys::WALL_LOOPS).unwrap())
    };
    assert_eq!(get(&setup), (vec![250.0; 4], 4));
    // One for each filament.
    let third = Value::Ints([None, None, Some(260)].into());
    setup.project = [(temperature, third), (keys::WALL_LOOPS.id, 5.to_value())].into_iter().collect();
    assert_eq!(get(&setup), (vec![260.0; 4], 5));
}

#[test]
fn projects_have_a_value_for_each_filament() {
    let (libraries, mut setup, _folder) = two();
    let config = libraries.compose(&setup).unwrap().config;
    assert_eq!(names(config.get(keys::PROJECT_FILAMENT_COLORS).unwrap()), [DEFAULT_COLOR; 3]);
    assert_eq!(names(config.get(keys::PROJECT_FILAMENT_MULTI_COLORS).unwrap()), [DEFAULT_COLOR; 3]);
    assert_eq!(config.get(keys::MIXED_FILAMENT_ENABLED).unwrap()[..], [false; 3]);
    assert_eq!(config.get(keys::PROJECT_FLUSH_LOAD_UNLOAD_VOLUMES).unwrap()[..], [140.0; 6]);
    assert_eq!(config.get(keys::PROJECT_FLUSH_VOLUMES).unwrap().len(), 2 * 9);
    let factors = config.get(keys::PROJECT_FLUSH_MULTIPLIER).unwrap();
    assert_eq!(factors[..], [keys::PROJECT_FLUSH_MULTIPLIER.default_value().at(0), 1.0]);

    setup
        .project
        .set(keys::PROJECT_FILAMENT_COLORS, ["#000000", "#FFFFFF", "#FF0000"].map(Into::into).into());
    setup.project.set(keys::PROJECT_FILAMENT_COLOR_TYPES, ["0"].map(Into::into).into());
    let config = libraries.compose(&setup).unwrap().config;
    let volumes = config.get(keys::PROJECT_FLUSH_VOLUMES).unwrap();
    assert!(volumes[1] > volumes[3], "white takes more after black than the other way round");
    assert_eq!(names(config.get(keys::PROJECT_FILAMENT_COLOR_TYPES).unwrap()), ["0", "1", "1"]);
    // Volumes that somebody edited stay, unless they are for another number of filaments.
    let mut own = volumes.to_vec();
    own[1] = 1.0;
    setup.project.set(keys::PROJECT_FLUSH_VOLUMES, own.clone().into());
    let volumes = |setup: &Setup| {
        libraries.compose(setup).unwrap().config.get(keys::PROJECT_FLUSH_VOLUMES).unwrap().to_vec()
    };
    assert_eq!(volumes(&setup), own);
    setup.filaments.pop();
    setup.project.remove(keys::PROJECT_FILAMENT_COLORS);
    assert_eq!(volumes(&setup).len(), 2 * 4);
}

#[test]
fn drying_lists_are_counted() {
    let (libraries, setup, _folder) = two();
    let config = libraries.compose(&setup).unwrap().config;
    let id = id("drying.ams.time");
    let default = id.default_value().list_len().unwrap();
    assert_eq!(config.value(id).and_then(Value::list_len), Some(4 + default));
    let counts = names(config.get(keys::BOOKKEEPING_DRYING_VALUE_COUNT).unwrap());
    assert!(counts.contains(&format!("{}:2,2,{default}", id.orca_name().unwrap())), "{counts:?}");
}

#[test]
fn contradictions_are_settled() {
    let (libraries, mut setup) = p1s();
    let edits = &mut setup.process.edits;
    edits.set(keys::SPIRAL_VASE_ENABLED, true);
    edits.set(keys::WALL_LOOPS, 4);
    edits.set(keys::SLICING_RESOLUTION, 0.0);
    edits.set(keys::FILAMENT_FOR_SUPPORT, 3);
    edits.set(keys::FILAMENT_FOR_OUTER_WALL, 3);
    let config = libraries.compose(&setup).unwrap().config;
    assert_eq!(config.get(keys::WALL_LOOPS), Some(1));
    assert_eq!(config.get(keys::TOP_SHELL_LAYERS), Some(0));
    assert_eq!(config.get(keys::SPARSE_INFILL_DENSITY), Some(Percent(0.0)));
    assert_eq!(config.get(keys::RETRACTION_ON_LAYER_CHANGE).unwrap()[..], [false, false]);
    assert_eq!(config.get(keys::SLICING_RESOLUTION), Some(0.001));
    // Filaments that are not there.
    assert_eq!(config.get(keys::FILAMENT_FOR_SUPPORT), Some(1));
    assert_eq!(config.get(keys::FILAMENT_FOR_OUTER_WALL), Some(0));
}

#[test]
fn the_plate_is_that_of_the_printer() {
    let (libraries, mut setup) = p1s();
    let plate = |setup: &Setup| libraries.compose(setup).unwrap().config.get(keys::BED_TYPE).unwrap();
    assert_eq!(plate(&setup), BedType::HighTemp, "it does not say");
    for name in ["Textured PEI Plate", "4"] {
        setup.printer.edits.set(keys::BED_DEFAULT_TYPE, name.into());
        assert_eq!(plate(&setup), BedType::TexturedPei);
    }
    setup.project.set(keys::BED_TYPE, BedType::Engineering);
    assert_eq!(plate(&setup), BedType::Engineering);
    let (libraries, setup, _folder) = two();
    let plate = libraries.compose(&setup).unwrap().config.get(keys::BED_TYPE).unwrap();
    assert_eq!(plate, BedType::Cool, "the usual one does not go with the printer");
}

fn layers(trace: &Trace) -> Vec<String> {
    let name = |source: &Source| match source {
        Source::Preset(origin) => format!("{}:{}", origin.preset, origin.line),
        other => format!("{other:?}"),
    };
    trace.layers.iter().map(|layer| name(&layer.source)).collect()
}

#[test]
fn values_are_traced() {
    let (libraries, mut setup) = p1s();
    setup.process.edits.set_value(keys::SPEED_INNER_WALL.id, list(&[None, Some(410.0)])).unwrap();
    setup.project.set(keys::WALL_LOOPS, 5);
    setup.process.edits.set(keys::WALL_LOOPS, 3);
    let composition = libraries.compose(&setup).unwrap();
    let last = |trace: &Trace| trace.layers.last().unwrap().value.clone();

    let high = composition.trace(keys::SPEED_INNER_WALL.id, 1).unwrap();
    assert_eq!(high.preset, Some(&key("bambu/standard-0.20")));
    assert_eq!(high.place.unwrap().nozzle_flow, NozzleFlow::High);
    let sources = layers(&high);
    assert_eq!(sources.len(), 5, "{sources:?}");
    assert!(sources[1].starts_with("rslicer:bambu/base:") && sources[4] == "Edit", "{sources:?}");
    assert_eq!(last(&high), list(&[Some(410.0)]));
    let standard = composition.trace(keys::SPEED_INNER_WALL.id, 0).unwrap();
    assert_eq!((layers(&standard).len(), last(&standard)), (3, list(&[Some(300.0)])));

    let loops = composition.trace(keys::WALL_LOOPS.id, 9).unwrap();
    assert_eq!(layers(&loops)[2..], ["Edit", "Project"]);
    assert_eq!((last(&loops), loops.place), (5.to_value(), None));

    // The quiet mode of the first slot.
    let quiet = composition.trace(id("limits.max_speed.x"), 1).unwrap();
    assert_eq!((layers(&quiet).len(), last(&quiet)), (3, list(&[Some(200.0)])));
    // What is installed, what follows from others, and what only projects have.
    let nozzle = composition.trace(keys::NOZZLE_DIAMETER.id, 0).unwrap();
    assert!(matches!(&nozzle.layers[1].source, Source::Preset(origin) if origin.scope.is_none()));
    let plate = composition.trace(keys::BED_TYPE.id, 0).unwrap();
    assert_eq!((plate.preset, layers(&plate)), (None, vec!["Default".into(), "Computed".into()]));
    assert_eq!(composition.trace(keys::SPEED_INNER_WALL.id, 2), None);
    assert_eq!(composition.trace(keys::BOOKKEEPING_PRINTER_MODEL.id, 0), None);
}

/// The last layer is what is sliced, for everything.
#[test]
fn traces_end_with_the_value() {
    let (libraries, mut setup, _folder) = two();
    setup.filaments[1].edits.set(keys::MATERIAL_DENSITY, [1.3].into());
    setup
        .project
        .set(keys::PROJECT_FILAMENT_COLORS, ["#000000", "#FFFFFF", "#FF0000"].map(Into::into).into());
    let composition = libraries.compose(&setup).unwrap();
    let mut computed = Vec::new();
    for (id, value) in composition.config.iter().filter(|(id, _)| id.is_setting()) {
        let mut index = 0;
        while let Some(trace) = composition.trace(id, index).filter(|_| index < 100) {
            let last = trace.layers.last().unwrap();
            let is_whole = last.value == *value || id.is_grouped_with(keys::DRYING_AMS_TIME);
            assert!(is_whole || last.value == value.select([index]), "{id}");
            if last.source == Source::Computed && !computed.contains(&id.path()) {
                computed.push(id.path());
            }
            index += if value.is_list() { 1 } else { 100 };
        }
        assert!(index > 0 || value.list_len() == Some(0), "{id}");
    }
    let expected = [
        "extruder.ams_count",
        // Only spelled in another way.
        "output.thumbnails",
        "project.filament_multi_colors",
        "project.filament_to_extruder",
        "project.filament_to_nozzle",
        "project.flush_load_unload_volumes",
        "project.flush_multiplier",
        "project.flush_volumes",
    ];
    assert_eq!(computed, expected);
}

#[test]
fn a_part_knows_what_it_builds_on() {
    let (libraries, mut setup) = p1s();
    setup.process.edits.set(keys::WALL_LOOPS, 3);
    let composition = libraries.compose(&setup).unwrap();
    let process = &composition.process;
    let saved = process.settings_of(&setup.process.preset).unwrap();
    assert_eq!(process.settings.diff(&saved), [keys::WALL_LOOPS.id]);
    let base = process.settings_of(&key("bambu/base")).unwrap();
    assert_eq!(numbers(&base, "speed.inner_wall"), [150.0, 150.0]);
    assert!(process.settings_of(&key("other")).is_none());
}

#[test]
fn what_cannot_be_composed_is_an_error() {
    let (libraries, setup, _folder) = two();
    let error = |change: fn(&mut Setup)| {
        let mut setup = setup.clone();
        change(&mut setup);
        libraries.compose(&setup).unwrap_err().to_string()
    };
    assert_eq!(error(|setup| setup.filaments.clear()), "there is no filament");
    let many = error(|setup| setup.filaments = vec![setup.filaments[0].clone(); 65]);
    assert_eq!(many, "65 filaments are more than the 64 that are possible");
    let many = error(|setup| setup.printer.preset = key("many"));
    assert_eq!(many, "4000000000 tools are more than the 64 that are possible");
    assert_eq!(error(|setup| setup.process.preset = key("none")), "there is no process `rslicer:none`");
}
