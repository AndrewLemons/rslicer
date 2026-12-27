//! What the program says when it may not take the memory that it needs.

use crate::common;

use std::process::Command;

#[test]
fn too_much_memory_ends_with_advice() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("box.stl");
    std::fs::write(&path, common::model()).unwrap();
    let run = |gb: &str| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_rslicer"));
        command.args(["slice", "--max-memory", gb, "--printer", "bambu/p1s", "--datadir"]);
        command.arg(folder.path().join("data")).arg("--output-dir");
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
