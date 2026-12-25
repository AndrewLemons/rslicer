//! The library that comes with the program.

use std::collections::BTreeSet;

use rslicer_config::validate::numbers_out_of_range;
use rslicer_config::{Lookup, OptionId, keys};
use rslicer_presets::{Assets, Format, Kind, Library, SystemPreset};

fn get(kind: Kind, name: &str) -> SystemPreset<'static> {
    Library::embedded().get(kind, name).unwrap_or_else(|| panic!("no preset {name}"))
}

#[test]
fn knows_vendors_models_and_presets() {
    let library = Library::embedded();
    assert!(library.vendors().len() > 60);
    let bambu = library.find_vendor("BBL").unwrap();
    assert_eq!(bambu.name(), "Bambulab");
    let model = bambu.models().find(|m| m.name() == "Bambu Lab H2S").unwrap();
    assert_eq!(model.model_id(), "O1S");
    assert_eq!(model.variants().collect::<Vec<_>>(), ["0.2", "0.4", "0.6", "0.8"]);
    assert!(model.printers().any(|p| p.name() == "Bambu Lab H2S 0.4 nozzle"));
    assert!(model.default_materials().any(|p| p.name() == "Bambu PLA Basic @BBL H2S"));
    assert!(model.field("bottom_texture_rect_longer").is_some());

    let assets = Assets::embedded();
    let (format, cover) = assets.get(model.cover().unwrap()).unwrap();
    assert_eq!((format, &cover[1..4]), (Format::Png, &b"PNG"[..]));
    let (format, bed) = assets.get(model.bed_model().unwrap()).unwrap();
    assert!(format == Format::Stl && bed.len() > 84);
}

#[test]
fn every_preset_resolves() {
    let library = Library::embedded();
    let mut senseless = BTreeSet::new();
    for kind in Kind::ALL {
        for preset in library.presets(kind) {
            let config = preset.resolve().unwrap();
            senseless.extend(numbers_out_of_range(&config).into_iter().map(|i| format!("{i:?}")));
            assert_eq!(config.len(), kind.defaults().len(), "{}", preset.name());
            assert_eq!(library.get(kind, preset.name()).unwrap().id, preset.id);
            if kind == Kind::Printer {
                let model = preset.model().unwrap_or_else(|| panic!("{} has no model", preset.name()));
                assert!(model.variants().any(|v| v == preset.variant()), "{}", preset.name());
            }
            if kind == Kind::Filament {
                assert!(!preset.filament_id().is_empty(), "{}", preset.name());
            }
        }
    }
    assert!(senseless.is_empty(), "{senseless:#?}");
}

#[test]
fn inherits_across_vendors() {
    let preset = get(Kind::Filament, "Generic PLA @UltiMaker 2 0.4 nozzle");
    let chain: Vec<_> = std::iter::successors(Some(preset), |p| p.parent()).collect();
    assert!(chain.iter().any(|p| p.vendor().id() == "OrcaFilamentLibrary"), "{:?}", chain.len());
    assert_eq!(preset.material(), "PLA");
    assert_eq!(preset.resolve().unwrap().get(keys::FILAMENT_TYPE).unwrap()[0].as_ref(), "PLA");
}

#[test]
fn tells_where_a_value_comes_from() {
    let printer = get(Kind::Printer, "Voron 2.4 350 0.4 nozzle");
    let own = printer.origin(keys::PRINTER_MODEL.id).unwrap().unwrap();
    assert_eq!(own.id, printer.id);
    let flavor = printer.origin(keys::GCODE_FLAVOR.id).unwrap().unwrap();
    assert!(flavor.id != printer.id && !flavor.is_visible());
    let unset = printer.origin(OptionId::from_key("printer_notes").unwrap()).unwrap();
    assert!(unset.is_none_or(|p| p.id != printer.id));
}

#[test]
fn lists_get_a_value_for_every_variant() {
    let config = get(Kind::Printer, "Bambu Lab H2D 0.4 nozzle").resolve().unwrap();
    let slots = config.get(keys::PRINTER_EXTRUDER_VARIANT).unwrap().len();
    assert!(slots >= 4);
    assert_eq!(config.get(keys::RETRACTION_LENGTH).unwrap().len(), slots);
    // Normal and silent mode.
    assert_eq!(config.get(keys::MACHINE_MAX_ACCELERATION_X).unwrap().len(), slots * 2);
}

#[test]
fn finds_presets_by_former_names() {
    let library = Library::embedded();
    // Stated in the profile.
    let old = library.find(Kind::Printer, "re3D Gigabot X2 1.75 nozzle").unwrap();
    assert_eq!(old.name(), "re3D GigabotX 2 1.75 nozzle");
    // Before names had an `@`.
    let old = library.find(Kind::Filament, "Bambu PLA Basic BBL H2D").unwrap();
    assert_eq!(old.name(), "Bambu PLA Basic @BBL H2D");
    assert_eq!(old.old_names(), ["Bambu PLA Basic BBL H2D"]);
    assert!(library.find(Kind::Filament, "Nobody's Generic PLA").is_none());
    let guess = library.find_or_generic(Kind::Filament, "Nobody's Generic PLA").unwrap();
    assert_eq!(guess.name(), "Generic PLA @System");
    assert!(library.get(Kind::Printer, "fdm_machine_common").is_none(), "bases are no choices");
}

#[test]
fn damaged_files_are_errors() {
    let good = include_bytes!("../data/profiles.pack");
    assert!(Library::open(&b"nonsense"[..]).is_err());
    assert!(Library::open(&good[..good.len() / 2]).is_err());
    for at in (0..4000).step_by(97) {
        let mut bad = good.to_vec();
        bad[at] ^= 0x55;
        // Either it is noticed, or the library works; it must not panic.
        if let Ok(library) = Library::open(bad) {
            let _ = library.presets(Kind::Printer).next().map(|p| p.resolve());
        }
    }
}
