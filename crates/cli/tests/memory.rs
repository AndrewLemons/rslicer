//! What the program says when it may not take the memory that it needs.

use std::fmt::Write;
use std::process::Command;

/// A box of 20 mm as an STL file with text.
fn model() -> String {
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

#[test]
fn too_much_memory_ends_with_advice() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("box.stl");
    std::fs::write(&path, model()).unwrap();
    let run = |gb: &str| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_rslicer"));
        command.args(["slice", "--max-memory", gb, "--machine", "Bambu Lab P1S 0.4 nozzle"]);
        command.args(["--process", "0.20mm Standard @BBL X1C"]);
        command.args(["--filament", "Bambu PLA Basic @BBL P1S 0.4 nozzle", "--output-dir"]);
        let output = command.arg(folder.path()).arg(&path).output().unwrap();
        (output.status.code(), String::from_utf8(output.stderr).unwrap())
    };
    let gcode = folder.path().join("plate_1.gcode");

    let (code, text) = run("0.001");
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("GB of memory") && text.contains("--max-memory allows more"), "{text}");
    assert!(!gcode.exists());

    let (code, text) = run("2");
    assert_eq!(code, Some(0), "{text}");
    assert!(gcode.exists());

    let (code, _) = run("0");
    assert_eq!(code, Some(2));
}
