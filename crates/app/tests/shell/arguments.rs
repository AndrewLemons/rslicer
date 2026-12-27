//! What the program does with its command line, before it opens a window.

use std::process::{Command, Output};

fn run(home: &std::path::Path, arguments: &[&str]) -> Output {
    // A folder of its own instead of the user's, in case this ever gets further than it should.
    Command::new(env!("CARGO_BIN_EXE_rslicer-app")).args(arguments).env("HOME", home).output().unwrap()
}

#[test]
fn questions_and_mistakes_touch_no_data() {
    let home = tempfile::tempdir().unwrap();
    let help = run(home.path(), &["--help"]);
    assert!(help.status.success() && help.stderr.is_empty());
    assert!(String::from_utf8(help.stdout).unwrap().contains("--datadir DIR"));
    let version = run(home.path(), &["--version"]);
    assert!(version.status.success());
    assert_eq!(
        String::from_utf8(version.stdout).unwrap().trim(),
        concat!("rslicer ", env!("CARGO_PKG_VERSION"))
    );
    let wrong = run(home.path(), &["model.stl", "--hepl"]);
    assert_eq!(wrong.status.code(), Some(2));
    assert!(wrong.stdout.is_empty());
    assert!(String::from_utf8(wrong.stderr).unwrap().contains("unknown option \"--hepl\""));
    assert_eq!(std::fs::read_dir(home.path()).unwrap().count(), 0);
}
