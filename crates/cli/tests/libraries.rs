//! `rslicer library` and `rslicer preset`, as scripts use them.

use std::path::Path;
use std::process::{Command, Output};

use serde_json::Value;

struct Home(tempfile::TempDir);

impl Home {
    fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    fn path(&self, name: &str) -> String {
        self.0.path().join(name).to_str().unwrap().into()
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.0.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.0.path().join(name)).unwrap()
    }

    fn run(&self, args: &[&str]) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_rslicer"));
        command.args(args).args(["--datadir", &self.path("data")]);
        command.stdin(std::process::Stdio::null()).output().unwrap()
    }

    /// What a command says, which must end with `code`.
    fn text(&self, code: i32, args: &[&str]) -> String {
        let output = self.run(args);
        let text = String::from_utf8(output.stdout).unwrap();
        let errors = String::from_utf8(output.stderr).unwrap();
        assert_eq!(output.status.code(), Some(code), "{args:?}: {text}{errors}");
        text + &errors
    }

    /// One JSON value, whether it works or not.
    fn json(&self, code: i32, args: &[&str]) -> Value {
        let output = self.run(&[args, &["--json"]].concat());
        let text = String::from_utf8(output.stdout).unwrap();
        assert_eq!(output.status.code(), Some(code), "{args:?}: {text}");
        serde_json::from_str(&text).unwrap_or_else(|error| panic!("{args:?}: {error}: {text}"))
    }

    /// A library with one filament.
    fn library(&self) -> String {
        let folder = self.path("acme");
        self.text(0, &["library", "new", &folder, "--author", "Ann"]);
        self.write(
            "acme/filaments/acme/pla.toml",
            "schema = 1\nkind = \"filament\"\nid = \"acme/pla\"\nname = \"Acme PLA\"\n\
             extends = \"rslicer:generic/pla\"\n\n[settings.temperature]\nnozzle = 215\n\n\
             [[when]]\nnozzle = 0.2\n[when.settings.temperature]\nnozzle = 205\n",
        );
        folder
    }
}

#[test]
fn a_folder_is_added_after_an_agreement() {
    let home = Home::new();
    let folder = home.library();
    let added = home.json(4, &["library", "add", &folder]);
    assert_eq!(added["libraries"][0]["outcome"], "waits");
    let list = home.json(0, &["library", "list"]);
    assert_eq!(list["pending"][0]["id"], "acme");
    assert_eq!(list["libraries"].as_array().unwrap().len(), 1);

    home.text(0, &["library", "accept", "acme"]);
    let list = home.json(0, &["library", "list"]);
    assert_eq!(list["libraries"][1]["presets"]["filament"], 1);
    assert!(home.text(1, &["library", "add", &folder]).contains("library update acme"));
    assert!(home.text(0, &["library", "update"]).is_empty());
    home.text(0, &["library", "remove", "acme"]);
    assert!(Path::new(&folder).join("library.toml").exists());
    assert_eq!(home.json(0, &["library", "add", &folder, "--yes"])["libraries"][0]["outcome"], "accepted");
}

#[test]
fn what_could_do_harm_is_told_before() {
    let home = Home::new();
    let folder = home.library();
    let quiet = home.json(4, &["library", "add", &folder]);
    assert_eq!(quiet["libraries"][0]["risks"].as_array().unwrap().len(), 0, "{quiet}");
    home.write(
        "acme/filaments/acme/hot.toml",
        "schema = 1\nkind = \"filament\"\nid = \"acme/hot\"\nname = \"Hot\\u001b[2J\"\n\
         extends = \"rslicer:generic/pla\"\n\n[settings.temperature]\nnozzle = 330\n",
    );
    let text = home.text(4, &["library", "add", &folder]);
    assert!(text.contains("line 8: heat: temperature.nozzle = 330, usual is 220"), "{text}");
    assert!(!text.contains('\u{1b}'), "{text}");
    let risks = home.json(4, &["library", "add", &folder])["libraries"][0]["risks"].clone();
    assert_eq!((risks[0]["preset"].as_str(), risks[0]["line"].as_u64()), (Some("acme:acme/hot"), Some(8)));
}

#[test]
fn errors_are_one_json_value_too() {
    let home = Home::new();
    let error = home.json(1, &["library", "add", "http://example.org/a.zip"]);
    assert!(error["error"].as_str().unwrap().contains("HTTPS"));
    assert!(home.json(1, &["library", "remove", "nobody"])["error"].is_string());
    assert_eq!(home.json(1, &["library", "update", "rslicer"])["failed"][0]["id"], "rslicer");
    home.text(2, &["library", "remove", "Not an id"]);
}

#[test]
fn a_library_is_checked_and_packed() {
    let home = Home::new();
    let folder = home.library();
    home.text(0, &["library", "check", &folder]);
    let packed = home.json(0, &["library", "pack", &folder, "--output", &home.path("out")]);
    assert_eq!(packed["release"]["url"], "acme-1.0.0.zip");
    assert!(home.read("out/index.toml").contains(packed["release"]["sha256"].as_str().unwrap()));

    home.write("acme/filaments/acme/bad.toml", "schema = 1\nkind = \"filament\"\n");
    let checked = home.json(1, &["library", "check", &folder]);
    assert_eq!(
        (checked["ok"].as_bool(), checked["findings"][0]["severity"].as_str()),
        (Some(false), Some("error"))
    );
    assert!(
        home.text(1, &["library", "pack", &folder, "--output", &home.path("out")]).contains("library check")
    );
}

#[test]
fn presets_are_found_shown_and_explained() {
    let home = Home::new();
    let folder = home.library();
    home.text(0, &["library", "add", &folder, "--yes"]);
    let list = home.json(0, &["preset", "list", "--kind", "filament", "--for", "bambu/p1s"]);
    let has = |id: &str| list.as_array().unwrap().iter().any(|one| one["id"] == id);
    assert!(
        has("acme/pla") && has("bambu/generic-pla") && !has("generic/pla"),
        "the maker has its own of the last"
    );
    assert!(home.text(0, &["preset", "list", "--search", "acme pla"]).contains("acme:acme/pla  Acme PLA"));

    let shown = home.text(0, &["preset", "show", "acme/pla"]);
    assert!(
        shown.contains("# acme:acme/pla extends rslicer:generic/pla extends rslicer:base/pla\n")
            && shown.contains("nozzle = 215")
    );
    let explain = |more: &[&str]| {
        let args = [&["preset", "explain", "acme/pla", "temperature.nozzle", "--printer", "bambu/p1s"], more];
        home.json(0, &args.concat())["settings"][0].clone()
    };
    let usual = explain(&[]);
    assert_eq!((usual["value"].as_f64(), usual["line"].as_u64()), (Some(215.0), Some(8)));
    assert_eq!(usual["replaced"][0]["preset"], "rslicer:base/pla");
    let small = explain(&["--nozzle", "0.2"]);
    assert_eq!((small["value"].as_f64(), small["when"].as_str()), (Some(205.0), Some("nozzle is 0.2")));

    assert!(home.text(1, &["preset", "explain", "acme/pla", "temperature.nozle"]).contains("no setting"));
    assert!(home.text(1, &["preset", "show", "acme/gone"]).contains("there is no preset"));
}

#[test]
fn a_preset_of_ones_own_builds_on_another() {
    let home = Home::new();
    let set = ["--set", "temperature.nozzle=222", "--set", "material.vendor=Me"];
    let new = [&["preset", "new", "My PLA", "--extends", "generic/pla"], &set[..]].concat();
    let made = home.json(0, &new);
    assert_eq!(made["id"], "my:my-pla");
    let explained = home.json(0, &["preset", "explain", "my-pla", "temperature.nozzle"]);
    assert_eq!(explained["settings"][0]["value"].as_f64(), Some(222.0));
    let file = made["file"].as_str().unwrap();
    home.text(0, &["preset", "validate", file]);
    home.text(1, &new);
    let group = ["preset", "new", "Other", "--extends", "generic/pla", "--set", "temperature=1"];
    assert!(home.text(1, &group).contains("group"));
}

#[test]
fn files_are_validated_and_upgraded() {
    let home = Home::new();
    let text = "schema = 1\nkind = \"filament\"\nid = \"x\"\nname = \"X\"\nextends = \"rslicer:nothing\"\n";
    home.write("x.toml", text);
    let file = home.path("x.toml");
    let checked = home.json(1, &["preset", "validate", &file]);
    assert_eq!(checked["findings"][0]["line"], 5);
    assert_eq!(home.json(0, &["preset", "upgrade", &file])["backup"], Value::Null);
    assert_eq!(home.read("x.toml"), text);
    home.text(1, &["preset", "validate", &home.path("gone.toml")]);
}
