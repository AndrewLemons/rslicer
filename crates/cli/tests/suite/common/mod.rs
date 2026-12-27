//! The program as scripts use it, with data of its own.
#![allow(dead_code, reason = "each test file uses a part")]

use std::fmt::Write;
use std::process::{Command, Output};

use serde_json::Value;

pub struct Home(tempfile::TempDir);

impl Home {
    pub fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    pub fn path(&self, name: &str) -> String {
        self.0.path().join(name).to_str().unwrap().into()
    }

    pub fn write(&self, name: &str, text: &str) {
        let path = self.0.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    pub fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.0.path().join(name)).unwrap()
    }

    pub fn run(&self, args: &[&str]) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_rslicer"));
        command.args(args).args(["--datadir", &self.path("data")]);
        command.stdin(std::process::Stdio::null()).output().unwrap()
    }

    /// What a command says, which must end with `code`.
    pub fn text(&self, code: i32, args: &[&str]) -> String {
        let output = self.run(args);
        let text = String::from_utf8(output.stdout).unwrap();
        let errors = String::from_utf8(output.stderr).unwrap();
        assert_eq!(output.status.code(), Some(code), "{args:?}: {text}{errors}");
        text + &errors
    }

    /// One JSON value, whether it works or not.
    pub fn json(&self, code: i32, args: &[&str]) -> Value {
        let output = self.run(&[args, &["--json"]].concat());
        let text = String::from_utf8(output.stdout).unwrap();
        assert_eq!(output.status.code(), Some(code), "{args:?}: {text}");
        serde_json::from_str(&text).unwrap_or_else(|error| panic!("{args:?}: {error}: {text}"))
    }

    /// A library with one filament.
    pub fn library(&self) -> String {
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

/// A box of 20 mm as an STL file with text.
pub fn model() -> String {
    let corner = |i: usize| [i & 1, i >> 1 & 1, i >> 2 & 1].map(|bit| bit * 20);
    let quads = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
    let mut text = "solid box\n".to_owned();
    for triangle in quads.iter().flat_map(|[a, b, c, d]| [[*a, *b, *c], [*a, *c, *d]]) {
        text += "facet normal 0 0 0\nouter loop\n";
        for [x, y, z] in triangle.map(corner) {
            writeln!(text, "vertex {x} {y} {z}").unwrap();
        }
        text += "endloop\nendfacet\n";
    }
    text + "endsolid box\n"
}
