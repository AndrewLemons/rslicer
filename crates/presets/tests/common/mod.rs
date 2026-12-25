//! A small library with all that the user's side of presets deals with.
#![allow(dead_code, reason = "each test file uses a part")]

use std::fs;
use std::path::{Path, PathBuf};

use rslicer_config::{DynamicConfig, OptionId, Value};
use rslicer_presets::{Facts, Kind, Libraries, Library, OwnLibrary, PresetId, PresetKey, Reference};

const PRINTERS: &[(&str, &str)] = &[
    (
        "acme/base",
        r#"abstract = true
[printer]
nozzles = [0.4, 0.2, 0.6]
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
    (
        "acme/one",
        r#"extends = "acme/base"
[printer]
image = "assets/one.png"
default = { process = "acme/standard", filaments = ["acme/pla"] }
starter_filaments = ["acme/pla", "generic/petg"]
"#,
    ),
    (
        "acme/two",
        r#"extends = "acme/base"
[printer]
tools = 2
default = { process = "acme/standard", filaments = ["acme/pla"] }
"#,
    ),
    (
        "bee/delta",
        r#"[printer]
nozzles = [0.4]
default = { process = "bee/normal" }
[settings.bed]
printable_height = 400
"#,
    ),
    ("cee/bare", "[printer]\nnozzles = [0.4]\n"),
];

const FILAMENTS: &[(&str, &str)] = &[
    (
        "generic/pla",
        r#"[settings.flow]
max_volumetric_speed = 12
ratio = 0.98
[settings.material]
type = "PLA"
vendor = "Generic"
[settings.temperature]
nozzle = 210
nozzle_range_high = 230
[[when]]
nozzle = 0.2
[when.settings.flow]
max_volumetric_speed = 2
"#,
    ),
    (
        "generic/petg",
        "[settings.material]\ntype = \"PETG\"\nvendor = \"Generic\"\n[settings.temperature]\nnozzle = 240\nnozzle_range_high = 260\n",
    ),
    (
        "acme/pla",
        r#"extends = "generic/pla"
replaces = "generic/pla"
[for]
printer = "acme/base"
[settings.flow]
max_volumetric_speed = 20
[settings.material]
vendor = "Acme"
[[when]]
nozzle = 0.2
[when.settings.flow]
max_volumetric_speed = 3
[[when]]
printer = "acme/two"
[when.settings.temperature]
nozzle = 215
"#,
    ),
    (
        "acme/petg-hf",
        "extends = \"generic/petg\"\n[for]\nprinter = \"acme/base\"\nnozzle = [0.4, 0.6]\n[settings.material]\nvendor = \"Acme\"\n",
    ),
];

const PROCESSES: &[(&str, &str)] = &[
    (
        "acme/standard",
        "[for]\nprinter = \"acme/base\"\nnozzle = 0.4\n[settings.layer]\nheight = 0.2\nfirst_layer_height = 0.2\n",
    ),
    ("acme/draft", "[for]\nprinter = \"acme/base\"\nnozzle = 0.4\n[settings.layer]\nheight = 0.28\n"),
    ("acme/small", "[for]\nprinter = \"acme/base\"\nnozzle = 0.2\n[settings.layer]\nheight = 0.1\n"),
    ("bee/normal", "[for]\nprinter = \"bee/delta\"\n[settings.layer]\nheight = 0.2\n"),
    ("bee/coarse", "[for]\nprinter = \"bee/delta\"\n[settings.layer]\nheight = 0.3\n"),
    ("generic/normal", "[settings.layer]\nheight = 0.2\n"),
];

pub fn preset(kind: Kind, id: &str, rest: &str) -> String {
    format!("schema = 1\nkind = \"{kind}\"\nid = \"{id}\"\nname = \"{}\"\n{rest}", id.replace('/', " "))
}

pub fn write(folder: &Path, path: &str, text: &str) {
    let path = folder.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

pub fn library(folder: &Path, id: &str, presets: &[(Kind, &str, &str)]) -> Library {
    write(folder, "library.toml", &format!("schema = 1\nid = \"{id}\"\nname = \"Test\"\n"));
    for (kind, id, rest) in presets {
        let path = rslicer_presets::usual_path(*kind, &id.parse().unwrap());
        write(folder, &path, &preset(*kind, id, rest));
    }
    Library::open_folder(folder).unwrap()
}

pub struct Home {
    pub temporary: tempfile::TempDir,
    pub libraries: Libraries,
    pub own: OwnLibrary,
}

impl Home {
    pub fn new() -> Self {
        let temporary = tempfile::tempdir().unwrap();
        let all = [(Kind::Printer, PRINTERS), (Kind::Filament, FILAMENTS), (Kind::Process, PROCESSES)];
        let all: Vec<_> =
            all.iter().flat_map(|(kind, list)| list.iter().map(|(id, text)| (*kind, *id, *text))).collect();
        let mut libraries = Libraries::new();
        libraries.insert(library(&temporary.path().join("official"), "rslicer", &all));
        let own = OwnLibrary::open(temporary.path().join("presets"), &mut libraries).unwrap();
        Self { temporary, libraries, own }
    }

    pub fn folder(&self) -> PathBuf {
        self.own.folder().to_owned()
    }

    /// Opens everything again, as the next start of the program does.
    pub fn reopen(&mut self) {
        self.own = OwnLibrary::open(self.folder(), &mut self.libraries).unwrap();
    }

    pub fn text(&self, path: &str) -> String {
        fs::read_to_string(self.folder().join(path)).unwrap()
    }

    pub fn has(&self, path: &str) -> bool {
        self.folder().join(path).exists()
    }

    pub fn facts(&self, printer: &str) -> Facts {
        self.libraries.facts(&key(printer), None).unwrap()
    }

    pub fn resolve(&self, kind: Kind, preset: &str, facts: &Facts) -> DynamicConfig {
        self.libraries.chain(kind, &key(preset)).unwrap().resolve(facts)
    }

    pub fn value(&self, kind: Kind, preset: &str, facts: &Facts, setting: &str) -> Option<String> {
        self.resolve(kind, preset, facts).text(id(setting))
    }
}

/// `rslicer:` can be left out.
pub fn key(text: &str) -> PresetKey {
    text.parse::<Reference>().unwrap().within(&"rslicer".parse().unwrap())
}

pub fn preset_id(text: &str) -> PresetId {
    text.parse().unwrap()
}

/// A setting by our name.
pub fn id(name: &str) -> OptionId {
    OptionId::from_name(name).unwrap_or_else(|| panic!("{name}"))
}

pub fn edits(list: &[(&str, Value)]) -> DynamicConfig {
    list.iter().map(|(name, value)| (id(name), value.clone())).collect()
}

/// Every file below a folder with its content.
pub fn files(folder: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut all = Vec::new();
    let mut folders = vec![folder.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).into_iter().flatten() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else {
                all.push((path.clone(), fs::read(path).unwrap()));
            }
        }
    }
    all.sort();
    all
}
