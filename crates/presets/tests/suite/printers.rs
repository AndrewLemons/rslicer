//! The user's printers, what is offered for them, and what stays when they change.

use crate::common;

use std::path::Path;

use common::{Home, edits, id, key};
use rslicer_config::{DynamicConfig, Lookup, keys};
use rslicer_presets::{
    Choice, Dependents, Facts, InstallError, Installed, Kind, Libraries, Library, Likeness, OfferError,
    Offers, OwnError, OwnLibrary, PresetKey, PrinterInUse, Setup, Slot,
};

fn nozzle(diameter: f64) -> Installed {
    Installed { nozzle: vec![diameter], ..Installed::default() }
}

fn in_use(printer: &str, diameter: f64) -> PrinterInUse {
    PrinterInUse { installed: nozzle(diameter), ..key(printer).into() }
}

fn filaments(offers: &Offers) -> Vec<(String, String, Vec<(String, bool)>)> {
    let each = offers.brands.iter().flat_map(|brand| brand.materials.iter().map(move |one| (brand, one)));
    each.map(|(brand, material)| {
        let filaments = material.filaments.iter().map(|one| (one.key.id.to_string(), one.is_tuned));
        (brand.name.clone(), material.name.clone(), filaments.collect())
    })
    .collect()
}

fn choices(setup: &Setup) -> (String, Vec<String>) {
    let ids = setup.filaments.iter().map(|one| one.preset.id.to_string());
    (setup.process.preset.id.to_string(), ids.collect())
}

#[test]
fn several_printers_of_a_model_can_be_added() {
    let mut home = Home::new();
    let model = key("acme/one");
    let mut add = |name: Option<&str>, installed: &Installed| {
        home.own.add_printer(&mut home.libraries, &model, name, installed).map(|saved| saved.key)
    };
    assert_eq!(add(None, &Installed::default()).unwrap(), key("my:acme-one"));
    assert_eq!(add(None, &nozzle(0.6)).unwrap(), key("my:acme-one-2"));
    let high = Installed { nozzle_flow: vec!["high".into()], ..nozzle(0.2) };
    assert_eq!(add(Some("Garage"), &high).unwrap(), key("my:garage"));
    assert!(matches!(add(Some("garage"), &high), Err(OwnError::NameTaken { .. })));
    let error = add(None, &nozzle(0.8)).unwrap_err();
    assert_eq!(error.to_string(), "the printer takes no nozzle of 0.8 mm, only 0.4, 0.2, 0.6");
    let error = add(None, &Installed { nozzle_flow: vec!["huge".into()], ..nozzle(0.4) }).unwrap_err();
    assert!(matches!(error, OwnError::Install(InstallError::Flow { .. })));
    let error = add(None, &Installed { nozzle: vec![0.4, 0.4], ..Installed::default() }).unwrap_err();
    assert!(matches!(error, OwnError::Install(InstallError::Count { found: 2, tools: 1 })));

    let text = "schema = 1\nkind = \"printer\"\nid = \"garage\"\nname = \"Garage\"\nextends = \"rslicer:acme/one\"\n\n\
                [installed]\nnozzle = 0.2\nnozzle_flow = \"high\"\n";
    assert_eq!(home.text("printers/garage.toml"), text);
    let printers = home.libraries.my_printers();
    let names: Vec<_> = printers.iter().map(|printer| &*printer.name).collect();
    assert_eq!(names, ["acme one", "acme one (2)", "Garage"]);
    let garage = printers[2].details.as_ref().unwrap();
    assert_eq!(garage.model, Some((model.clone(), "acme one".into())));
    assert_eq!(garage.image, Some(("rslicer".parse().unwrap(), "assets/one.png".into())));
    let facts = &garage.facts[0];
    assert_eq!((facts.nozzle, facts.nozzle_flow.as_deref(), facts.tool), (Some(0.2), Some("high"), Some(1)));
    assert!(facts.printer.contains(&key("acme/base")));
}

#[test]
fn printers_change_and_go() {
    let mut home = Home::new();
    let own = home.own.clone();
    let garage =
        own.add_printer(&mut home.libraries, &key("acme/one"), Some("Garage"), &nozzle(0.4)).unwrap().key;
    let path = home.folder().join("printers/garage.toml");
    let text = home.text("printers/garage.toml").replace("nozzle = 0.4", "nozzle = 0.4 # worn");
    std::fs::write(&path, &text).unwrap();
    let saved = own.install(&mut home.libraries, &garage, &nozzle(0.6)).unwrap();
    assert_eq!(home.text("printers/garage.toml"), text.replace("0.4", "0.6"));
    assert!(own.install(&mut home.libraries, &garage, &nozzle(1.0)).is_err());
    own.undo(&mut home.libraries, &saved.change).unwrap();
    assert_eq!(home.text("printers/garage.toml"), text);

    // The connection survives other names and ids.
    own.rename(&mut home.libraries, Kind::Printer, &garage, "Shed").unwrap();
    let shed =
        own.change_id(&mut home.libraries, Kind::Printer, &garage, &"shed".parse().unwrap()).unwrap().key;
    let printers = home.libraries.my_printers();
    assert_eq!((printers[0].name.as_str(), printers[0].connection.as_str()), ("Shed", "garage"));
    own.delete(&mut home.libraries, Kind::Printer, &shed, Dependents::Keep).unwrap();
    assert!(home.libraries.my_printers().is_empty());
}

#[test]
fn a_printer_whose_library_is_gone_is_still_listed() {
    let mut home = Home::new();
    home.own.add_printer(&mut home.libraries, &key("acme/one"), None, &nozzle(0.4)).unwrap();
    home.libraries.remove(&"rslicer".parse().unwrap());
    let printers = home.libraries.my_printers();
    assert_eq!(printers.len(), 1);
    assert!(printers[0].details.is_err());
}

#[test]
fn tools_have_facts_of_their_own() {
    let home = Home::new();
    let installed = Installed { nozzle: vec![0.4, 0.6], ..Installed::default() };
    let facts = home.libraries.facts_in_use(&PrinterInUse { installed, ..key("acme/two").into() }).unwrap();
    assert_eq!(
        facts.iter().map(|one| (one.tool, one.nozzle)).collect::<Vec<_>>(),
        [(Some(1), Some(0.4)), (Some(2), Some(0.6))]
    );
}

#[test]
fn offers_are_grouped() {
    let home = Home::new();
    let offers = home.libraries.offers_for(&key("acme/one").into(), None, None).unwrap();
    let text =
        |list: &[(&str, bool)]| list.iter().map(|(id, tuned)| ((*id).to_owned(), *tuned)).collect::<Vec<_>>();
    assert_eq!(
        filaments(&offers),
        [
            ("Acme".into(), "PETG".into(), text(&[("acme/petg-hf", true)])),
            // Acme's PLA stands in for the general one.
            ("Acme".into(), "PLA".into(), text(&[("acme/pla", true)])),
            ("Generic".into(), "PETG".into(), text(&[("generic/petg", false)])),
        ]
    );
    let pla = &offers.brands[0].materials[1].filaments[0];
    assert!(pla.is_default && pla.is_starter && !pla.is_own);
    let processes: Vec<_> = offers
        .processes
        .iter()
        .map(|one| (one.key.id.as_str(), one.layer_height, one.is_makers, one.is_default))
        .collect();
    assert_eq!(
        processes,
        [
            ("acme/standard", Some(0.2), true, true),
            ("generic/normal", Some(0.2), false, false),
            ("acme/draft", Some(0.28), true, false)
        ]
    );
    let small = home.libraries.offers_for(&in_use("acme/one", 0.2), None, None).unwrap();
    assert_eq!(small.processes[0].key.id.as_str(), "acme/small");
    assert!(filaments(&small).iter().all(|(_, _, list)| list.iter().all(|(id, _)| id != "acme/petg-hf")));
}

#[test]
fn own_printers_take_what_their_model_takes() {
    let mut home = Home::new();
    let mine = home.own.add_printer(&mut home.libraries, &key("acme/one"), None, &nozzle(0.4)).unwrap().key;
    let offers = |printer: PresetKey| home.libraries.offers_for(&printer.into(), None, None).unwrap();
    assert_eq!(offers(mine), offers(key("acme/one")));
}

#[test]
fn projects_begin_with_what_fits() {
    let home = Home::new();
    let start = |printer: PrinterInUse| choices(&home.libraries.start(printer).unwrap());
    assert_eq!(start(key("acme/one").into()), ("acme/standard".into(), vec!["acme/pla".into()]));
    // The suggested process is for another nozzle.
    assert_eq!(start(in_use("acme/one", 0.2)), ("acme/small".into(), vec!["acme/pla".into()]));
    // Every tool has a filament.
    assert_eq!(start(key("acme/two").into()).1, ["acme/pla", "acme/pla"]);
    // Nothing is suggested at all.
    assert_eq!(start(key("cee/bare").into()), ("generic/normal".into(), vec!["generic/pla".into()]));

    let folder = tempfile::tempdir().unwrap();
    let mut libraries = Libraries::new();
    libraries.insert(common::library(folder.path(), "rslicer", &[(Kind::Printer, "x", "")]));
    let error = libraries.start(key("x").into()).unwrap_err();
    assert!(matches!(error, OfferError::Nothing { kind: Kind::Process, .. }));
}

/// Whatever the library holds.
#[test]
fn every_printer_starts_with_presets_that_fit() {
    let mut libraries = Libraries::new();
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../library");
    libraries.insert(Library::open_folder(&folder).unwrap());
    let mut without = Vec::new();
    for printer in libraries.all(Kind::Printer).filter(|one| !one.entry().is_abstract) {
        match libraries.start(printer.key().into()) {
            Err(error) => without.push(error.to_string()),
            Ok(setup) => {
                let facts = libraries.facts_in_use(&setup.printer).unwrap();
                let fits = |kind, choice: &Choice| {
                    let found = libraries.find(kind, &choice.preset).unwrap();
                    let with =
                        |one: &Facts| libraries.with_process(one.clone(), &setup.process.preset).unwrap();
                    facts.iter().any(|one| libraries.is_offered(found, &with(one)))
                };
                assert!(fits(Kind::Process, &setup.process));
                assert!(setup.filaments.iter().all(|one| fits(Kind::Filament, one)));
            }
        }
    }
    assert!(without.is_empty(), "{} printers: {without:#?}", without.len());
}

#[test]
fn another_nozzle_keeps_the_filament() {
    let home = Home::new();
    let mut setup = home.libraries.start(key("acme/one").into()).unwrap();
    setup.filaments.push(key("acme/petg-hf").into());
    setup.filaments[0].edits = edits(&[("temperature.nozzle", vec![221].into())]);
    setup.process.edits = edits(&[("wall.loops", 5.into()), ("layer.height", 0.24.into())]);
    let adapted = home.libraries.adapt(&mut setup, in_use("acme/one", 0.2)).unwrap();
    assert_eq!(choices(&setup), ("acme/small".into(), vec!["acme/pla".into(), "generic/petg".into()]));
    let slots: Vec<_> = adapted.replaced.iter().map(|one| (one.slot, one.likeness)).collect();
    assert_eq!(slots, [(Slot::Process, Likeness::Different), (Slot::Filament(1), Likeness::Related)]);
    assert_eq!(adapted.replaced[0].old.edits.len(), 2, "all that was changed is still known");
    assert_eq!(setup.filaments[0].edits.len(), 1);
    // The height was for the other nozzle.
    assert_eq!(setup.process.edits.ids().collect::<Vec<_>>(), [id("wall.loops")]);
    assert_eq!(adapted.dropped.iter().map(|one| one.id).collect::<Vec<_>>(), [id("layer.height")]);
    assert_eq!(home.libraries.adapt(&mut setup, in_use("acme/one", 0.2)).unwrap(), Default::default());
}

#[test]
fn another_printer_gets_similar_presets() {
    let home = Home::new();
    let mut setup = Setup::new(key("acme/one"), key("acme/draft"), [key("acme/petg-hf"), key("acme/pla")]);
    setup.filaments[0].edits = edits(&[("material.price", vec![12.0].into())]);
    let adapted = home.libraries.adapt(&mut setup, key("bee/delta").into()).unwrap();
    assert_eq!(choices(&setup), ("bee/coarse".into(), vec!["generic/petg".into(), "generic/pla".into()]));
    assert_eq!(adapted.replaced.len(), 3);
    assert_eq!(setup.filaments[0].edits.get(keys::MATERIAL_PRICE).unwrap().at(0), 12.0, "changes go along");
    // Back again, the general ones are no longer offered where others stand in for them.
    home.libraries.adapt(&mut setup, key("acme/one").into()).unwrap();
    assert_eq!(choices(&setup), ("acme/draft".into(), vec!["generic/petg".into(), "acme/pla".into()]));

    let adapted = home.libraries.adapt(&mut setup, key("acme/two").into()).unwrap();
    assert_eq!(adapted, Default::default());
    let mut one = Setup::new(key("acme/one"), key("acme/standard"), [key("acme/pla")]);
    assert_eq!(home.libraries.adapt(&mut one, key("acme/two").into()).unwrap().added, [1]);
}

#[test]
fn what_cannot_be_adapted_stays() {
    let mut home = Home::new();
    let folder = tempfile::tempdir().unwrap();
    home.libraries.insert(common::library(folder.path(), "club", &[(Kind::Printer, "x", "")]));
    let before = Setup::new(key("acme/one"), key("gone"), [key("gone")]);
    let mut setup = before.clone();
    assert!(home.libraries.adapt(&mut setup, key("club:gone").into()).is_err());
    assert_eq!(setup, before);
    // Presets that nobody knows are replaced by what the printer suggests.
    let adapted = home.libraries.adapt(&mut setup, key("acme/one").into()).unwrap();
    assert_eq!(choices(&setup), ("acme/standard".into(), vec!["acme/pla".into()]));
    assert!(adapted.replaced.iter().all(|one| one.likeness == Likeness::Different));
    assert_eq!(setup.project, DynamicConfig::new());
}

/// A model that comes with brass, but with steel in one size.
#[test]
fn what_a_model_comes_with_depends_on_the_diameter() {
    let folder = tempfile::tempdir().unwrap();
    let base = "abstract = true\n[printer]\nnozzles = [0.4, 0.6]\ndefault_nozzle_material = \"brass\"\n\
                host_type = \"moonraker\"\nhotend_model = \"assets/hotend.stl\"\n";
    let model = "extends = \"base\"\n[printer]\ntools = 2\n[[when]]\nnozzle = 0.6\n\
                 [when.printer]\ndefault_nozzle_material = [\"brass\", \"hardened_steel\"]\n";
    let mut libraries = Libraries::new();
    let presets = [(Kind::Printer, "base", base), (Kind::Printer, "one", model)];
    libraries.insert(common::library(&folder.path().join("a"), "rslicer", &presets));
    let own = OwnLibrary::open(folder.path().join("presets"), &mut libraries).unwrap();

    let materials = |libraries: &Libraries, printer: &str, installed: Installed| -> Vec<_> {
        let facts = libraries.facts_in_use(&PrinterInUse { installed, ..key(printer).into() }).unwrap();
        facts.into_iter().map(|one| one.nozzle_material.unwrap()).collect()
    };
    assert_eq!(materials(&libraries, "one", Installed::default()), ["brass", "brass"]);
    assert_eq!(materials(&libraries, "one", nozzle(0.6)), ["brass", "hardened_steel"]);
    let chosen = Installed { nozzle_material: vec!["tungsten_carbide".into()], ..nozzle(0.6) };
    assert_eq!(materials(&libraries, "one", chosen), ["tungsten_carbide"; 2]);

    let garage = own.add_printer(&mut libraries, &key("one"), Some("Garage"), &nozzle(0.6)).unwrap().key;
    assert_eq!(materials(&libraries, "my:garage", Installed::default()), ["brass", "hardened_steel"]);
    own.install(&mut libraries, &garage, &nozzle(0.4)).unwrap();
    assert_eq!(materials(&libraries, "my:garage", Installed::default()), ["brass", "brass"]);

    let printers = libraries.my_printers();
    let section = &printers[0].details.as_ref().unwrap().section;
    assert_eq!(section.host_type.as_deref(), Some("moonraker"));
    assert_eq!(section.hotend_model.as_deref(), Some("assets/hotend.stl"));
}
