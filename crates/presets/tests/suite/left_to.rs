//! Filaments replace settings of the printer and the process. These are the ways to take that back.

use crate::common;

use common::{key, library};
use rslicer_config::{DynamicConfig, Lookup, OptionId, Value, keys};
use rslicer_presets::{CopyAs, Kind, Libraries, OwnLibrary, PresetKey, Setup, Source};

const PRINTER: &str = "[printer]\nnozzles = [0.4, 0.6]\nnozzle_flows = [\"standard\", \"high\"]\n\
                       [settings.retraction]\nlength = 0.8\n";
const PLA: &str = "[settings.retraction]\nlength = 2\n[settings.ironing]\nspeed = 25\n";
/// The parent's value counts for high flow nozzles, and the printer's elsewhere.
const CHILD: &str = "extends = \"pla\"\n[settings.retraction]\nlength = \"printer\"\n[settings.ironing]\n\
                     speed = \"process\"\n[[when]]\nnozzle_flow = \"high\"\n[when.settings.retraction]\nlength = 3\n";
const TABLE: &str =
    "extends = \"pla\"\n[[when]]\nnozzle_flow = \"high\"\n[when.settings.retraction]\nlength = \"printer\"\n";

const LENGTH: OptionId = keys::FILAMENT_RETRACTION_LENGTH.id;

struct Home {
    _folder: tempfile::TempDir,
    libraries: Libraries,
    own: OwnLibrary,
}

fn home() -> Home {
    let folder = tempfile::tempdir().unwrap();
    let mut libraries = Libraries::new();
    let presets = [
        (Kind::Printer, "one", PRINTER),
        (Kind::Process, "fine", ""),
        (Kind::Filament, "pla", PLA),
        (Kind::Filament, "child", CHILD),
        (Kind::Filament, "table", TABLE),
        (Kind::Filament, "petg", ""),
    ];
    libraries.insert(library(&folder.path().join("official"), "rslicer", &presets));
    let own = OwnLibrary::open(folder.path().join("presets"), &mut libraries).unwrap();
    Home { _folder: folder, libraries, own }
}

fn setup(filament: PresetKey, edit: Option<Value>) -> Setup {
    let mut setup = Setup::new(key("one"), key("fine"), [filament]);
    setup.filaments[0].edits = edit.map(|value| (LENGTH, value)).into_iter().collect();
    setup
}

fn lengths(libraries: &Libraries, setup: &Setup) -> String {
    libraries.compose(setup).unwrap().config.text(LENGTH).unwrap()
}

fn list(values: &[Option<f64>]) -> Value {
    Value::Floats(values.iter().copied().collect())
}

#[test]
fn files_name_whose_value_counts() {
    let home = home();
    let length = |filament: &str| lengths(&home.libraries, &setup(key(filament), None));
    assert_eq!(length("pla"), "2,2");
    assert_eq!(length("child"), "nil,3");
    assert_eq!(length("table"), "2,nil");
    let config = home.libraries.compose(&setup(key("child"), None)).unwrap().config;
    assert_eq!(config.text(keys::FILAMENT_IRONING_SPEED.id).unwrap(), "nil,nil");
}

#[test]
fn unsaved_changes_can_leave_it_to_the_printer() {
    let home = home();
    let with = |edit| setup(key("pla"), Some(edit));
    assert_eq!(lengths(&home.libraries, &with(list(&[None]))), "nil,nil");
    assert_eq!(lengths(&home.libraries, &with(list(&[None, Some(1.0)]))), "nil,1");
    let composed = home.libraries.compose(&with(list(&[None, Some(1.0)]))).unwrap();
    let trace = composed.trace(LENGTH, 0).unwrap();
    let last = trace.layers.last().unwrap();
    assert_eq!((&last.source, &last.value), (&Source::Edit, &list(&[None])));
    // A project does it in the same way.
    let mut project = setup(key("pla"), None);
    project.project.set_value(LENGTH, list(&[None])).unwrap();
    assert_eq!(lengths(&home.libraries, &project), "nil,nil");
}

#[test]
fn saving_writes_the_word_only_where_it_is_needed() {
    let mut home = home();
    for (parent, name) in [("pla", "Mine"), ("petg", "Other")] {
        let none = DynamicConfig::new();
        let saved = home.own.save_as(
            &mut home.libraries,
            Kind::Filament,
            &key(parent),
            name,
            CopyAs::Linked,
            &none,
            &[],
        );
        let mine = saved.unwrap().key;
        let mut save = |edit: &[Option<f64>]| {
            let edited = setup(mine.clone(), Some(list(edit)));
            let part = home.libraries.compose(&edited).unwrap().filaments[0].clone();
            let edits = &edited.filaments[0].edits;
            home.own.save(&mut home.libraries, Kind::Filament, &mine, edits, &part.facts()).unwrap();
            // Whatever the file says, it means what the change meant.
            let composed = home.libraries.compose(&setup(mine.clone(), None)).unwrap();
            assert_eq!(composed.filaments[0].settings.value(LENGTH), part.settings.value(LENGTH), "{edit:?}");
            let path = rslicer_presets::usual_path(Kind::Filament, &mine.id);
            let text = std::fs::read_to_string(home.own.folder().join(path)).unwrap();
            text.split_once("\n\n").map(|(_, rest)| rest.trim().to_owned()).unwrap_or_default()
        };
        let replaces = parent == "pla";
        let taken_back = if replaces { "[settings.retraction]\nlength = \"printer\"" } else { "" };
        assert_eq!(save(&[None]), taken_back);
        let table = "[[when]]\nnozzle_flow = \"high\"\n[when.settings.retraction]\nlength = 1";
        let all = [taken_back, table].map(str::to_owned);
        assert_eq!(save(&[None, Some(1.0)]), all.join("\n\n").trim());
        save(&[Some(1.0), None]);
        // What the parent has need not be said.
        assert_eq!(save(&if replaces { [Some(2.0); 2] } else { [None; 2] }), "");
    }
}
