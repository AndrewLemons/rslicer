//! Chosen presets and the settings that follow.

use rslicer_config::{DynamicConfig, FloatOrPercent, List, Lookup, Percent, keys};
use rslicer_presets::{
    Catalog, Choice, Kind, Layer, Library, Overrides, SaveAs, Selection, apply_overrides, settle,
};

fn choose(catalog: &Catalog, kind: Kind, name: &str) -> Choice {
    catalog.find(kind, name).unwrap_or_else(|| panic!("no preset {name}")).preset().unwrap().into()
}

fn start(printer: &str) -> (Catalog, Selection) {
    let catalog = Catalog::new(Library::embedded());
    let selection = catalog.start(choose(&catalog, Kind::Printer, printer)).unwrap();
    (catalog, selection)
}

const X1C: &str = "Bambu Lab X1 Carbon 0.4 nozzle";

/// Ported from `set_num_filaments keeps mixed-color arrays in step with the filament count` and `Deleting a filament on
/// a shared-nozzle printer keeps it deleted`.
#[test]
fn lists_follow_the_number_of_filaments() {
    let (catalog, mut selection) = start("Bambu Lab H2D 0.4 nozzle");
    let count = selection.filaments.len();
    let filament = selection.filaments[0].clone();
    for color in ["#FF0000", "#00FF00"] {
        selection.add_filament_with_color(filament.clone(), color);
    }
    let check = |selection: &Selection, count: usize| {
        let project = &selection.project;
        assert_eq!(selection.filaments.len(), count);
        assert_eq!(project.get(keys::FILAMENT_COLOUR).unwrap().len(), count);
        assert_eq!(project.get(keys::FILAMENT_MAP).unwrap().len(), count);
        assert_eq!(project.get(keys::FILAMENT_IS_MIXED).unwrap().len(), count);
        assert_eq!(project.get(keys::FLUSH_VOLUMES_VECTOR).unwrap().len(), 2 * count);
        assert_eq!(project.get(keys::FLUSH_VOLUMES_MATRIX).unwrap().len(), 2 * count * count);
    };
    check(&selection, count + 2);

    // The last two keep an edited volume between them when the first goes.
    let n = count + 2;
    let mut volumes = selection.project.get(keys::FLUSH_VOLUMES_MATRIX).unwrap().to_vec();
    volumes[(n - 1) * n + n - 2] = 123.0;
    selection.project.set(keys::FLUSH_VOLUMES_MATRIX, volumes.into());
    selection.process.set(keys::SUPPORT_FILAMENT.id, (n as i32).into()).unwrap();
    selection.remove_filament(0);
    check(&selection, n - 1);
    let volumes = selection.project.get(keys::FLUSH_VOLUMES_MATRIX).unwrap();
    let n = n - 1;
    assert_eq!(volumes.at((n - 1) * n + n - 2), 123.0);
    assert_eq!(selection.process.get(keys::SUPPORT_FILAMENT), Some(n as i32));
    selection.remove_filament(99);
    selection.remove_filament(n - 1);
    assert_eq!(selection.process.get(keys::SUPPORT_FILAMENT), Some(0), "back to the default");

    // One nozzle less.
    selection.set_printer(choose(&catalog, Kind::Printer, X1C));
    let count = selection.filaments.len();
    assert_eq!(selection.project.get(keys::FLUSH_VOLUMES_MATRIX).unwrap().len(), count * count);
    assert_eq!(selection.project.get(keys::FLUSH_MULTIPLIER).unwrap().len(), 1);
}

/// Ported from `A tool changer keeps a filament for every tool`.
#[test]
fn every_tool_has_a_filament() {
    let (catalog, mut selection) = start(X1C);
    assert_eq!(selection.filaments.len(), 1);
    selection.set_printer(choose(&catalog, Kind::Printer, "Prusa XL 5T 0.4 nozzle"));
    catalog.adapt(&mut selection).unwrap();
    assert_eq!(selection.filaments.len(), 5);
    assert_eq!(selection.full_config().get(keys::FILAMENT_COLOUR).unwrap().len(), 5);
}

#[test]
fn colors_change_flush_volumes() {
    let (_, mut selection) = start(X1C);
    selection.add_filament_with_color(selection.filaments[0].clone(), "#FFFFFF");
    selection.set_color(0, "#000000");
    let dark_to_light = |s: &Selection| s.project.get(keys::FLUSH_VOLUMES_MATRIX).unwrap().at(1);
    let light_to_dark = selection.project.get(keys::FLUSH_VOLUMES_MATRIX).unwrap().at(2);
    assert!(dark_to_light(&selection) > light_to_dark);
    let before = dark_to_light(&selection);
    selection.set_color(0, "#EEEEEE");
    assert!(dark_to_light(&selection) < before);
}

#[test]
fn traces_values_through_all_layers() {
    let (mut catalog, mut selection) = start(X1C);
    let id = keys::WALL_LOOPS.id;
    selection.process.set(id, 3.into()).unwrap();
    let options = SaveAs { name: "Mine", in_project: true, ..SaveAs::default() };
    selection.process = catalog.save_as(&selection.process, options).unwrap();
    selection.process.set(id, 4.into()).unwrap();
    selection.run.set(keys::WALL_LOOPS, 5);
    let config = |loops| DynamicConfig::from_iter([(id, loops)]);
    let (object, range) = (config(6.into()), config(7.into()));
    let overrides = Overrides { object: Some(&object), part: None, height_range: Some(&range) };
    let trace = selection.trace(id, 0, overrides, catalog.library()).unwrap();
    let layers: Vec<_> = trace.iter().map(|traced| &traced.layer).collect();
    assert!(
        matches!(&*layers, [Layer::Default, .., Layer::Preset(name), Layer::Edit, Layer::Run, Layer::Object, Layer::HeightRange]
            if &**name == "Mine"),
        "{layers:?}"
    );
    assert_eq!(trace.last().unwrap().value, 7.into());
    assert_eq!(selection.full_config().get(keys::WALL_LOOPS), Some(5));

    // Vendors' presets name the base that states a value, and options of the project have a layer of their own.
    let trace =
        selection.trace(keys::NOZZLE_DIAMETER.id, 0, Overrides::default(), catalog.library()).unwrap();
    assert!(matches!(trace.last().unwrap().layer, Layer::System(_)));
    selection.set_color(0, "#123456");
    let trace =
        selection.trace(keys::FILAMENT_COLOUR.id, 0, Overrides::default(), catalog.library()).unwrap();
    assert_eq!(trace.last().unwrap().layer, Layer::Project);
}

/// Orca: test_config_variant_expansion.cpp, print_object_config tests
#[test]
fn overrides_apply_from_wide_to_narrow() {
    let (_, selection) = start(X1C);
    let mut config = selection.full_config();
    let slots = rslicer_config::variants::expand_to_extruders(&mut config);
    let mut object = DynamicConfig::new();
    object.set(keys::EXTRUDER, 2);
    object.set(keys::WALL_LOOPS, 5);
    object.set(keys::OUTER_WALL_SPEED, List::from_iter([33.0]));
    object.set(keys::PRINTER_MODEL, "ignored".into());
    let mut part = DynamicConfig::new();
    part.set(keys::WALL_LOOPS, 6);
    part.set(keys::SPARSE_INFILL_FILAMENT_ID, 3);
    let overrides = Overrides { object: Some(&object), part: Some(&part), height_range: None };
    let combined = apply_overrides(&config, overrides, &slots);
    assert_eq!(combined.get(keys::WALL_LOOPS), Some(6));
    assert_eq!(combined.get(keys::OUTER_WALL_SPEED).unwrap().at(0), 33.0);
    assert_eq!(combined.get(keys::OUTER_WALL_FILAMENT_ID), Some(2));
    assert_eq!(combined.get(keys::SPARSE_INFILL_FILAMENT_ID), Some(3), "the part wants its own");
    assert_eq!(combined.get(keys::PRINTER_MODEL), config.get(keys::PRINTER_MODEL));
}

#[test]
fn a_vase_has_one_wall() {
    let mut config = DynamicConfig::defaults();
    config.set(keys::SPIRAL_MODE, true);
    config.set(keys::WALL_LOOPS, 4);
    config.set(keys::RESOLUTION, 0.0);
    settle(&mut config);
    assert_eq!(config.get(keys::WALL_LOOPS), Some(1));
    assert_eq!(config.get(keys::TOP_SHELL_LAYERS), Some(0));
    assert_eq!(config.get(keys::SPARSE_INFILL_DENSITY), Some(Percent(0.0)));
    assert_eq!(config.get(keys::RESOLUTION), Some(0.001));
}

#[test]
fn edits_that_change_nothing_are_none() {
    let (_, mut selection) = start(X1C);
    let id = keys::SPARSE_INFILL_LINE_WIDTH.id;
    let saved = selection.process.get(keys::SPARSE_INFILL_LINE_WIDTH).unwrap();
    selection.process.set(id, rslicer_config::Setting::to_value(&FloatOrPercent::Value(0.7))).unwrap();
    assert_eq!(selection.process.unsaved_changes().len(), 1);
    selection.process.set(id, rslicer_config::Setting::to_value(&saved)).unwrap();
    assert!(!selection.process.is_modified());
    assert!(
        selection.process.set(keys::NOZZLE_DIAMETER.id, 1.0.into()).is_err(),
        "not an option of processes"
    );
}

#[test]
fn runs_use_the_plate_of_the_printer() {
    let bed = |printer: &str, run: DynamicConfig| {
        let (_, start) = start(printer);
        let selection = Selection::for_run(start.printer, start.process, start.filaments, run);
        selection.full_config().text(keys::CURR_BED_TYPE).unwrap()
    };
    assert_eq!(bed("Bambu Lab P1S 0.4 nozzle", DynamicConfig::new()), "Textured PEI Plate");
    assert_eq!(bed("Voron 2.4 250 0.4 nozzle", DynamicConfig::new()), "High Temp Plate", "it does not say");
    let mut run = DynamicConfig::new();
    run.set_text(keys::CURR_BED_TYPE.id, "Engineering Plate").unwrap();
    assert_eq!(bed("Bambu Lab P1S 0.4 nozzle", run), "Engineering Plate");
}
