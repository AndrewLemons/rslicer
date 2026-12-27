//! Changes that are not saved yet on printers with several tools and kinds of nozzles: what they mean before and after.

use crate::common;

use common::{edits, id, key, library, preset_id};
use rslicer_config::file_value::Holds;
use rslicer_config::{DynamicConfig, Lookup, OptionId, Per, Value, keys};
use rslicer_presets::{
    CopyAs, InstallError, Kind, Libraries, OwnError, OwnLibrary, Part, PresetKey, SaveError, Setup, Slot,
};

const TWO: &str = r#"
[printer]
nozzles = [0.4, 0.6]
default_nozzle = 0.4
nozzle_flows = ["standard", "high"]
tools = 2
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
[[when]]
extruder = "bowden"
[when.settings.retraction]
length = 5
[[when]]
nozzle_flow = "high"
[when.settings.temperature]
nozzle = 230
"#;

struct Home {
    folder: tempfile::TempDir,
    libraries: Libraries,
    own: OwnLibrary,
    setup: Setup,
}

/// All presets of the setup are the user's own, and extend those of a library.
fn home() -> Home {
    let folder = tempfile::tempdir().unwrap();
    let mut libraries = Libraries::new();
    let fine =
        "[settings.speed]\nouter_wall = 60\n[[when]]\ntool = 2\n[when.settings.speed]\nouter_wall = 40\n";
    let presets = [
        (Kind::Printer, "two", TWO),
        (Kind::Printer, "one", "[printer]\nnozzles = [0.4]\n"),
        (Kind::Filament, "pla", PLA),
        (Kind::Process, "fine", fine),
    ];
    libraries.insert(library(&folder.path().join("official"), "rslicer", &presets));
    let own = OwnLibrary::open(folder.path().join("presets"), &mut libraries).unwrap();
    let mut copy =
        |kind, source: &str| own.duplicate(&mut libraries, kind, &key(source), "Mine").unwrap().key;
    let printer = copy(Kind::Printer, "two");
    let process = copy(Kind::Process, "fine");
    let filament = copy(Kind::Filament, "pla");
    let setup = Setup::new(printer, process, [filament.clone(), filament]);
    Home { folder, libraries, own, setup }
}

impl Home {
    fn part(&self, setup: &Setup, kind: Kind) -> Part {
        let all = self.libraries.compose(setup).unwrap();
        match kind {
            Kind::Printer => all.printer,
            Kind::Process => all.process,
            Kind::Filament => all.filaments[0].clone(),
        }
    }

    fn with(&self, kind: Kind, edits: &DynamicConfig) -> Setup {
        let mut setup = self.setup.clone();
        match kind {
            Kind::Printer => setup.printer.edits = edits.clone(),
            Kind::Process => setup.process.edits = edits.clone(),
            Kind::Filament => setup.filaments[0].edits = edits.clone(),
        }
        setup
    }

    fn preset(&self, kind: Kind) -> &PresetKey {
        match kind {
            Kind::Printer => &self.setup.printer.preset,
            Kind::Process => &self.setup.process.preset,
            Kind::Filament => &self.setup.filaments[0].preset,
        }
    }

    /// Saves changes, and returns the file.
    fn save(&mut self, kind: Kind, list: &[(&str, Value)]) -> Result<String, OwnError> {
        let change = edits(list);
        let part = self.part(&self.with(kind, &change), kind);
        let preset = self.preset(kind).clone();
        self.own.save(&mut self.libraries, kind, &preset, &change, &part.facts())?;
        let path = rslicer_presets::usual_path(kind, &preset.id);
        let text = std::fs::read_to_string(self.own.folder().join(path)).unwrap();
        Ok(text.split_once("extends = ").unwrap().1.split_once('\n').unwrap().1.trim().to_owned())
    }

    fn values(&self, kind: Kind, name: &str) -> String {
        self.part(&self.setup, kind).settings.text(id(name)).unwrap()
    }
}

/// A different value for each index, within what the option allows, if its type has many.
fn other(id: OptionId, value: &Value, index: usize) -> Option<Value> {
    let low = id.def().min.unwrap_or(1.0);
    let high = id.def().max.filter(|high| *high < 1e6).unwrap_or(low + 100.0);
    let share = (index + 1) as f64 / 10.0;
    Some(match value {
        Value::Floats(_) => vec![((low + share * (high - low)) * 1e4).round() / 1e4].into(),
        Value::Ints(_) => vec![(low + share * (high - low)).round() as i32].into(),
        Value::Bools(_) => Value::Bools([Some(index % 3 == 1)].into()),
        Value::Strs(_) if id.def().is_gcode => Value::Strs(vec![format!("M{index}").into()].into()),
        _ => return None,
    })
}

/// Whatever is changed, for each tool, slot or mode: the saved preset gives what the changes gave.
#[test]
fn saved_changes_mean_what_they_meant() {
    for kind in Kind::ALL {
        let mut home = home();
        let preset = home.preset(kind).clone();
        let before = home.part(&home.setup, kind);
        let slots = before.places.len();
        // One for all, one for each tool, one for each slot, and one for each mode of these.
        for len in [1, 2, slots, 2 * slots] {
            let mut change = DynamicConfig::new();
            for id in kind.settings() {
                let per = id.def().per;
                let fits = match len {
                    1 => true,
                    2 => kind != Kind::Filament || per == Some(Per::FilamentVariant),
                    _ if len == slots => !matches!(per, Some(Per::Extruder | Per::Filament)),
                    _ => per == Some(Per::MachineMode),
                };
                if !fits || id.def().holds() == Holds::List || !id.def().is_list {
                    continue;
                }
                let Some(old) = before.settings.value(id) else { continue };
                let each: Option<Vec<_>> = (0..len).map(|index| other(id, old, index)).collect();
                if let Some(value) = each.and_then(|each| Value::concat(&each)) {
                    // What an option does not allow is left out.
                    _ = change.set_value(id, value);
                }
            }
            if len <= slots || kind == Kind::Printer {
                assert!(change.len() > 10, "{kind}: {} with {len}", change.len());
            }
            let part = home.part(&home.with(kind, &change), kind);
            home.own.save(&mut home.libraries, kind, &preset, &change, &part.facts()).unwrap();
            let after = home.part(&home.setup, kind);
            for id in change.ids() {
                assert_eq!(after.settings.value(id), part.settings.value(id), "{id} with {len} values");
            }
        }
        // Back to what the parent says: nothing is left in the file.
        let old =
            before.settings.iter().filter(|(id, _)| id.def().is_list && id.def().holds() != Holds::List);
        let old = old.map(|(id, value)| (id, value.clone())).collect();
        home.own.save(&mut home.libraries, kind, &preset, &old, &before.facts()).unwrap();
        assert_eq!(home.part(&home.setup, kind).settings, before.settings);
        let path = home.own.folder().join(rslicer_presets::usual_path(kind, &preset.id));
        let text = std::fs::read_to_string(path).unwrap();
        assert!(!text.contains("[settings") && !text.contains("[[when]]"), "{text}");
    }
}

#[test]
fn printers_say_what_differs_by_tool() {
    let mut home = home();
    assert_eq!(home.values(Kind::Printer, "retraction.length"), "0.8,0.8,3,3");
    // One for each tool goes for both kinds of nozzles.
    let text = home.save(Kind::Printer, &[("retraction.length", vec![1.0, 4.0].into())]).unwrap();
    assert_eq!(
        text,
        "[settings.retraction]\nlength = 1\n\n[[when]]\ntool = 2\n[when.settings.retraction]\nlength = 4"
    );
    assert_eq!(home.values(Kind::Printer, "retraction.length"), "1,1,4,4");
    // Only one nozzle of one tool.
    let list = Value::Floats([None, None, None, Some(6.0)].into_iter().collect());
    let text = home.save(Kind::Printer, &[("retraction.length", list)]).unwrap();
    assert!(
        text.ends_with("[[when]]\nnozzle_flow = \"high\"\ntool = 2\n[when.settings.retraction]\nlength = 6"),
        "{text}"
    );
    assert_eq!(home.values(Kind::Printer, "retraction.length"), "1,1,4,6");
    // The same for all again: no tables are left.
    let text = home.save(Kind::Printer, &[("retraction.length", vec![2.0].into())]).unwrap();
    assert_eq!(text, "[settings.retraction]\nlength = 2");

    // Lists with one for each tool stay lists.
    let offset = home.part(&home.setup, Kind::Printer).settings.value(id("extruder.offset")).unwrap().clone();
    let text = home.save(Kind::Printer, &[("extruder.offset", offset.select([1, 0]))]).unwrap();
    assert!(text.contains("offset = [[25, 0], [0, 0]]"), "{text}");
    let text = home.save(Kind::Printer, &[("extruder.offset", offset)]).unwrap();
    assert!(!text.contains("offset"), "{text}");
}

#[test]
fn limits_differ_by_tool_and_mode() {
    let mut home = home();
    let name = "limits.max_speed.x";
    assert_eq!(home.values(Kind::Printer, name), "300,300,300,300,300,100,300,100");
    let list: Value = vec![500.0, 200.0, 500.0, 200.0, 500.0, 150.0, 500.0, 150.0].into();
    let text = home.save(Kind::Printer, &[(name, list)]).unwrap();
    assert_eq!(home.values(Kind::Printer, name), "500,200,500,200,500,150,500,150");
    assert_eq!(text.matches("[[when]]").count(), 2, "{text}");
}

/// What is installed is no setting of a file.
#[test]
fn another_nozzle_is_noted_as_installed() {
    let mut home = home();
    let text = home.save(Kind::Printer, &[("nozzle.diameter", vec![0.4, 0.6].into())]).unwrap();
    assert_eq!(text, "[installed]\nnozzle = [0.4, 0.6]");
    let composed = home.libraries.compose(&home.setup).unwrap();
    assert_eq!(composed.config.get(keys::NOZZLE_DIAMETER).unwrap()[..], [0.4, 0.6]);
    let text = home.save(Kind::Printer, &[("nozzle.diameter", vec![0.6].into())]).unwrap();
    assert_eq!(text, "[installed]\nnozzle = 0.6");
    let error = home.save(Kind::Printer, &[("nozzle.diameter", vec![0.5].into())]).unwrap_err();
    assert!(matches!(error, OwnError::Install(InstallError::Nozzle { .. })), "{error}");
}

#[test]
fn filaments_and_processes_say_what_differs_by_nozzle() {
    let mut home = home();
    let places = home.part(&home.setup, Kind::Filament).places.len();
    assert_eq!(places, 4, "both kinds of nozzles, direct and bowden");
    let name = "temperature.nozzle";
    assert_eq!(home.values(Kind::Filament, name), "210,230,210,230");
    let text = home.save(Kind::Filament, &[(name, vec![215, 235, 215, 235].into())]).unwrap();
    assert_eq!(
        text,
        "[settings.temperature]\nnozzle = 215\n\n[[when]]\nnozzle_flow = \"high\"\n[when.settings.temperature]\nnozzle = 235"
    );
    // The value that most have holds everywhere.
    let text = home.save(Kind::Filament, &[(name, vec![220, 240, 240, 240].into())]).unwrap();
    assert!(text.starts_with("[settings.temperature]\nnozzle = 240"), "{text}");
    assert_eq!(home.values(Kind::Filament, name), "220,240,240,240");

    let name = "speed.outer_wall";
    assert_eq!(home.values(Kind::Process, name), "60,60,40,40");
    home.save(Kind::Process, &[(name, vec![70.0, 50.0].into())]).unwrap();
    assert_eq!(home.values(Kind::Process, name), "70,70,50,50");
}

#[test]
fn wrong_numbers_of_values_are_refused() {
    let mut home = home();
    let facts = home.part(&home.setup, Kind::Printer).facts();
    let preset = home.preset(Kind::Printer).clone();
    let mut save = |name: &str, value: Value| {
        home.own
            .save(&mut home.libraries, Kind::Printer, &preset, &edits(&[(name, value)]), &facts)
            .unwrap_err()
    };
    for name in ["retraction.length", "nozzle.diameter"] {
        let error = save(name, vec![0.4, 0.4, 0.4].into());
        assert!(matches!(error, OwnError::Save(SaveError::Count { found: 3, .. })), "{error}");
    }
}

/// Lists go along to a printer with other tools.
#[test]
fn changes_follow_to_other_tools() {
    let home = home();
    let mut setup = home.setup.clone();
    setup.process.edits = edits(&[("speed.outer_wall", vec![70.0, 71.0, 50.0, 51.0].into())]);
    setup.filaments[0].edits = edits(&[("temperature.nozzle", vec![211, 231, 212, 232].into())]);
    setup.project =
        edits(&[("nozzle.diameter", vec![0.6].into()), ("retraction.length", vec![1.0, 2.0].into())]);
    let before = setup.clone();
    let adapted = home.libraries.adapt(&mut setup, key("one").into()).unwrap();
    let dropped: Vec<_> = adapted.dropped.iter().map(|one| (one.slot, one.id)).collect();
    assert_eq!(dropped, [(Slot::Project, id("nozzle.diameter"))]);
    let composed = home.libraries.compose(&setup).unwrap();
    let text = |config: &DynamicConfig, name: &str| config.text(id(name)).unwrap();
    assert_eq!(text(&composed.process.settings, "speed.outer_wall"), "70");
    assert_eq!(text(&composed.filaments[0].settings, "temperature.nozzle"), "211");
    assert_eq!(text(&composed.config, "retraction.length"), "1");

    // The other way, all tools begin with what the only one had.
    home.libraries.adapt(&mut setup, before.printer.clone()).unwrap();
    let composed = home.libraries.compose(&setup).unwrap();
    assert_eq!(text(&composed.process.settings, "speed.outer_wall"), "70,70,70,70");

    // Nobody knows what lists were for if the old printer is gone.
    let mut setup = before;
    setup.printer = key("gone").into();
    let adapted = home.libraries.adapt(&mut setup, key("one").into()).unwrap();
    assert!(adapted.dropped.iter().any(|one| one.slot == Slot::Process), "{adapted:?}");
    home.libraries.compose(&setup).unwrap();
}

/// What a change means does not depend on what the next presets say, or on the order of their tools.
#[test]
fn changes_mean_the_same_on_the_next_printer() {
    let mut home = home();
    let swapped = TWO.replace(r#"["direct_drive", "bowden"]"#, r#"["bowden", "direct_drive"]"#);
    let slower = "[settings.speed]\nouter_wall = 75\n";
    let more = [
        (Kind::Printer, "swapped", &*swapped),
        (Kind::Printer, "other", "[printer]\nnozzles = [0.4]\nmaker = \"Other\"\n"),
        (Kind::Process, "slower", slower),
    ];
    home.libraries.insert(library(&home.folder.path().join("more"), "more", &more));
    let two = home.setup.printer.clone();
    let to = |setup: &mut Setup, printer: &str| {
        let printer = if printer == "two" { two.clone() } else { key(printer).into() };
        let adapted = home.libraries.adapt(setup, printer).unwrap();
        assert_eq!(adapted.dropped, [], "{setup:?}");
    };
    let speed = |setup: &Setup| {
        let composed = home.libraries.compose(setup).unwrap();
        composed.process.settings.text(id("speed.outer_wall")).unwrap()
    };

    // One value for all nozzles stays one, whichever tools come and go.
    let mut setup = home.setup.clone();
    setup.process.edits = edits(&[("speed.outer_wall", vec![75.0].into())]);
    for (printer, meant) in [("one", "75"), ("two", "75,75,75,75"), ("one", "75")] {
        to(&mut setup, printer);
        assert_eq!(setup.process.edits, edits(&[("speed.outer_wall", vec![75.0].into())]));
        assert_eq!(speed(&setup), meant);
    }
    // It also stays a change while the preset says the same, so that it is there again afterward.
    let before = std::mem::replace(&mut setup.process.preset, key("more:slower"));
    assert_eq!(speed(&setup), "75");
    to(&mut setup, "more:other");
    setup.process.preset = before;
    assert_eq!(speed(&setup), "75");

    // What nobody changed for a nozzle is that of the preset, not of the printer before.
    let mut setup = home.setup.clone();
    let partly = Value::Floats([None, None, Some(51.0), Some(51.0)].into());
    setup.process.edits = edits(&[("speed.outer_wall", partly)]);
    assert_eq!(speed(&setup), "60,60,51,51");
    to(&mut setup, "one");
    assert_eq!(speed(&setup), "60", "the second tool is gone, and its value with it");

    // Tools stay what they are, and what a filament needs goes to the nozzle of the same kind.
    let mut setup = home.setup.clone();
    setup.process.edits = edits(&[("speed.outer_wall", vec![70.0, 71.0, 50.0, 51.0].into())]);
    setup.filaments[0].edits = edits(&[("temperature.nozzle", vec![211, 231, 212, 232].into())]);
    to(&mut setup, "more:swapped");
    assert_eq!(speed(&setup), "70,71,50,51");
    let composed = home.libraries.compose(&setup).unwrap();
    let temperatures = composed.filaments[0].settings.text(id("temperature.nozzle")).unwrap();
    assert_eq!(temperatures, "212,232,211,231");
}

#[test]
fn a_copy_takes_the_changes_along() {
    let mut home = home();
    let change = edits(&[("temperature.nozzle", vec![211, 231, 212, 232].into())]);
    let part = home.part(&home.with(Kind::Filament, &change), Kind::Filament);
    let saved = home.own.save_as(
        &mut home.libraries,
        Kind::Filament,
        &key("pla"),
        "Copy",
        CopyAs::Standalone,
        &change,
        &part.facts(),
    );
    home.setup.filaments[0].preset = saved.unwrap().key;
    assert_eq!(home.setup.filaments[0].preset.id, preset_id("copy"));
    assert_eq!(home.values(Kind::Filament, "temperature.nozzle"), "211,231,212,232");
    assert!(home.folder.path().join("presets/filaments/copy.toml").is_file());
}
