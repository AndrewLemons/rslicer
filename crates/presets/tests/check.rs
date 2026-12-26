//! Every kind of finding, with the place it names.

use rslicer_presets::check::{FindingKind, Severity, check_file, check_library};
use rslicer_presets::{Libraries, Library, PresetFile};

const MANIFEST: &str = "schema = 1\nid = \"lib\"\nname = \"Test\"\n";

struct Folder(tempfile::TempDir);

impl Folder {
    fn new(files: &[(&str, &str)]) -> Self {
        let folder = Self(tempfile::tempdir().unwrap());
        folder.write("library.toml", MANIFEST);
        files.iter().for_each(|(path, text)| folder.write(path, text));
        folder
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.0.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// All findings as `file:line: severity: text`, with paths from the top of the library.
    fn check(&self) -> Vec<String> {
        let findings = check_library(self.0.path(), &Libraries::new()).unwrap();
        let top = format!("{}/", self.0.path().display());
        findings.iter().map(|finding| finding.to_string().replace(&top, "")).collect()
    }
}

/// Each with four lines of header.
fn preset(kind: &str, id: &str, rest: &str) -> String {
    format!("schema = 1\nkind = \"{kind}\"\nid = \"{id}\"\nname = \"{id}\"\n{rest}")
}

fn check(files: &[(&str, &str, &str)]) -> Vec<String> {
    let folder = Folder::new(&[]);
    for (kind, id, rest) in files {
        let plural = if *kind == "process" { "processes" } else { &format!("{kind}s") };
        folder.write(&format!("{plural}/{id}.toml"), &preset(kind, id, rest));
    }
    folder.check()
}

const PRINTER: (&str, &str, &str) =
    ("printer", "one", "[printer]\nnozzles = [0.4, 0.6]\nnozzle_flows = [\"standard\"]\ntags = [\"ams\"]\n");

#[test]
fn a_good_library_has_no_findings() {
    let when = "[for]\nprinter = \"one\"\n[settings.flow]\nratio = 1\n[[when]]\nnozzle = 0.6\ntags = \"ams\"\n\
                nozzle_flow = \"standard\"\nextruder = \"direct_drive\"\ntool = 2\nsettings.flow.ratio = 0.9\n";
    let quiet = "extends = \"one\"\n[[when]]\nmode = \"quiet\"\nsettings.z_hop.height = 0.3\n";
    assert_eq!(check(&[PRINTER, ("filament", "x", when), ("printer", "two", quiet)]), [""; 0]);
}

#[test]
fn places_and_ids() {
    let folder = Folder::new(&[
        ("printers/a.toml", &preset("printer", "b", "")),
        ("printers/b/c.toml", &preset("printer", "b", "")),
        ("printers/d.toml", &preset("printer", "d", "formerly = [\"b\", \"old\"]\n")),
        ("printers/e.toml", &preset("printer", "e", "\nformerly = \"old\"\n")),
        ("printers/f.toml", "schema = 1\nkind = \"printer\"\nid = \"F\""),
        ("filaments/g.toml", &preset("printer", "g", "")),
    ]);
    let top = folder.0.path().display();
    assert_eq!(
        folder.check(),
        [
            "filaments/g.toml:3: error: this file belongs at `printers/g.toml`",
            "printers/a.toml:3: error: this file belongs at `printers/b.toml`",
            "printers/b/c.toml:1: error: `b` is also the id of printers/a.toml, which is used instead",
            "printers/b/c.toml:3: error: this file belongs at `printers/b.toml`",
            "printers/d.toml:5: error: `b` cannot be a former id: it is that of printers/a.toml",
            "printers/e.toml:6: error: `old` cannot be a former id: it is that of printers/d.toml",
            "printers/f.toml:3: error: `id`: `F` contains `F`; ids consist of a-z, 0-9, `.` and `-`, with `/` between \
             their parts",
        ],
        "{top}"
    );
}

#[test]
fn references() {
    let findings = check(&[
        ("printer", "new", "formerly = \"old\"\n"),
        ("process", "a", "extends = \"none\"\n"),
        ("process", "b", "extends = \"new\"\n"),
        ("process", "c", "extends = \"other:x\"\n[for]\nprinter = [\"old\", \"gone\"]\n"),
        ("process", "d", "extends = \"e\"\n"),
        ("process", "e", "extends = \"d\"\n"),
        ("process", "f", "extends = \"d\"\n"),
        ("process", "g", "extends = \"rslicer:x\"\n"),
        ("process", "h", "[[when]]\nprinter = \"gone\"\nsettings.wall.loops = 1\n"),
    ]);
    assert_eq!(
        findings,
        [
            "processes/a.toml:5: error: `extends`: there is no process `lib:none`",
            "processes/b.toml:5: error: `extends`: `lib:new` is a printer, not a process",
            "processes/c.toml:5: error: `extends`: the library `other` is not listed under [dependencies] of \
             library.toml",
            "processes/c.toml:5: warning: `extends`: the library `other` is not here, so this was not checked",
            "processes/c.toml:6: hint: `for.printer`: `old` is called `new` now",
            "processes/c.toml:6: error: `for.printer`: there is no printer `lib:gone`",
            "processes/d.toml:5: error: these presets extend each other in a circle: lib:e -> lib:d -> lib:e",
            "processes/e.toml:5: error: these presets extend each other in a circle: lib:d -> lib:e -> lib:d",
            "processes/g.toml:5: warning: `extends`: the library `rslicer` is not here, so this was not checked",
            "processes/h.toml:6: error: `when.printer`: there is no printer `lib:gone`",
        ]
    );
}

#[test]
fn only_what_somebody_said_can_be_taken_back() {
    let back = "[settings.retraction]\nlength = \"printer\"\n";
    let findings = check(&[
        ("filament", "base", "[settings.retraction]\nlength = 2\n"),
        ("filament", "a", &format!("extends = \"base\"\n{back}")),
        ("filament", "b", back),
    ]);
    assert_eq!(findings, ["filaments/b.toml:6: hint: `retraction.length` has this value already without it"]);
}

#[test]
fn settings() {
    let findings = check(&[
        (
            "process",
            "base",
            "[settings.wall]\nloops = 3\n[[when]]\nnozzle = 0.4\nsettings.layer.height = 0.2\n",
        ),
        (
            "process",
            "x",
            "extends = \"base\"\n[settings]\nwall.loops = 3\nlayer.height = 0.2\nwall.lops = 1\nwall_loops = 1\n\
             material.density = 1\nseam.position = \"front\"\nseam.gap = \"900000%\"\n\
             [[when]]\nnozzle = 0.4\n[when.settings]\nwall.loops = 3\nlayer.height = 0.2\n\
             [[when]]\nnozzle = 0.6\nsettings.wall.loops = 2\n[[when]]\nnozzle = 0.8\nsettings.wall.loops = 3\n",
        ),
    ]);
    let expected = [
        "processes/x.toml:7: hint: `wall.loops` has this value already without it",
        "processes/x.toml:9: warning: this version does not know the setting `wall.lops`; did you mean `wall.loops`?",
        "processes/x.toml:10: warning: this version does not know the setting `wall_loops`; did you mean `wall.loops`?",
        "processes/x.toml:11: error: `material.density` is a setting of filament presets, not of a process preset",
        "processes/x.toml:12: error: `seam.position` must be one of ",
        "processes/x.toml:13: error: `seam.gap` must be from ",
        "processes/x.toml:17: hint: `wall.loops` has this value already without it",
        "processes/x.toml:18: hint: `layer.height` has this value already without it",
        // Not the last table: the one before it may match too.
    ];
    assert_eq!(findings.len(), expected.len(), "{findings:#?}");
    for (finding, expected) in findings.iter().zip(expected) {
        assert!(finding.starts_with(expected), "{finding}\n{expected}");
    }
}

#[test]
fn conditions() {
    let when = |head: &str| format!("[[when]]\n{head}\nsettings.flow.ratio = 0.9\n");
    let filament = [
        "[for]\nprinter = \"one\"\nnozzle = [0.4, 0.6]\n".to_owned(),
        when("nozzle = 0.2"),
        when("printer = \"two\""),
        when("tags = \"enclosed\""),
        when("nozzle_flow = \"high\""),
        when("nozzle_flow = \"giant\"\nmode = \"quiet\""),
        when("phase = 1"),
        "[[when]]\nnozzle = 0.4\n".into(),
    ]
    .concat();
    let printer =
        format!("[for]\nnozzle = 0.4\n{}", "[[when]]\nnozzle = 0.25\nsettings.z_hop.height = 0.3\n");
    let findings = check(&[
        PRINTER,
        ("printer", "two", &format!("[printer]\nnozzles = 0.4\n{printer}")),
        ("filament", "x", &filament),
        ("filament", "y", "[for]\nnozzle = 1.2\n"),
    ]);
    assert_eq!(
        findings,
        [
            "filaments/x.toml:9: warning: this table never matches: its `nozzle` contradicts that of [for]",
            "filaments/x.toml:12: warning: this table matches none of the printers and nozzles that are known",
            "filaments/x.toml:15: warning: this table matches none of the printers and nozzles that are known",
            "filaments/x.toml:18: warning: this table matches none of the printers and nozzles that are known",
            "filaments/x.toml:21: warning: `nozzle_flow`: this version does not know `giant`; known are standard, \
             high, hybrid, tpu_high, e3d_high, extra_high",
            "filaments/x.toml:21: warning: only printer presets can ask for a `mode`",
            "filaments/x.toml:21: warning: this table matches none of the printers and nozzles that are known",
            "filaments/x.toml:25: warning: this version does not know the fact `phase`, so the table never matches",
            "filaments/x.toml:28: hint: this table has no settings",
            "filaments/y.toml:5: warning: this table matches none of the printers and nozzles that are known",
            "printers/two.toml:7: warning: [for] says for which printers a preset is; it means nothing in the preset of \
             a printer",
            "printers/two.toml:10: warning: this table matches none of the printers and nozzles that are known",
        ]
    );
}

#[test]
fn printers() {
    let folder = Folder::new(&[
        (
            "printers/a.toml",
            &preset(
                "printer",
                "a",
                "[printer]\nnozzles = [0.4]\ndefault_nozzle = 0.6\nimage = \"assets/no.png\"\n\
                 bed = { model = \"../x.stl\", texture = \"assets/yes.svg\" }\n\
                 default = { process = \"fine\", filaments = [\"base\", \"none\", \"b\"] }\n",
            ),
        ),
        ("printers/b.toml", &preset("printer", "b", "")),
        ("processes/fine.toml", &preset("process", "fine", "[for]\nprinter = \"b\"\n")),
        ("filaments/base.toml", &preset("filament", "base", "abstract = true\n")),
        ("assets/yes.svg", ""),
    ]);
    assert_eq!(
        folder.check(),
        [
            "printers/a.toml:7: warning: the default nozzle of 0.6 mm is not among `nozzles`",
            "printers/a.toml:8: error: `printer.image`: the library has no file `assets/no.png`",
            "printers/a.toml:9: error: `printer.bed.model`: `../x.stl` must be a path below `assets/`",
            "printers/a.toml:10: error: `printer.default.filaments`: there is no filament `lib:none`",
            "printers/a.toml:10: error: `printer.default.filaments`: `lib:b` is a printer, not a filament",
            "printers/a.toml:10: warning: `printer.default.filaments`: `lib:base` is not offered for this printer with a \
             nozzle of 0.4 mm",
            "printers/a.toml:10: warning: `printer.default.process`: `lib:fine` is not offered for this printer with a \
             nozzle of 0.4 mm",
        ]
    );
}

#[test]
fn schemas_names_and_manifests() {
    let folder =
        Folder::new(&[("printers/a.toml", "schema = 9\nkind = \"printer\"\nid = \"a\"\nname = \" \"\n")]);
    folder.write("library.toml", &format!("{MANIFEST}mirror = 1\n"));
    assert_eq!(
        folder.check(),
        [
            "library.toml:4: warning: this version does not know the field `mirror`",
            "printers/a.toml:1: error: the file has schema 9, but its library has 1",
            "printers/a.toml:1: warning: the file has schema 9, which is newer than what this version knows (1)",
            "printers/a.toml:4: error: the name is empty",
        ]
    );
    folder.write("library.toml", "id = 1");
    assert_eq!(
        folder.check(),
        [
            "library.toml:1: error: `schema` is missing; it must be a whole number, the version of the file format"
        ]
    );
}

#[test]
fn a_file_alone() {
    let folder = Folder::new(&[("printers/one.toml", &preset(PRINTER.0, PRINTER.1, PRINTER.2))]);
    let mut libraries = Libraries::new();
    libraries.insert(Library::open_folder(folder.0.path()).unwrap());
    let text = preset(
        "process",
        "x",
        "[for]\nprinter = \"lib:one\"\n[[when]]\nprinter = \"garage\"\nnozzle = 0.4\n",
    );
    let file = PresetFile::parse(text, "x.toml").unwrap();
    let findings = check_file(&file, &"my".parse().unwrap(), &libraries);
    let kinds: Vec<_> = findings.iter().map(|finding| (finding.line, finding.severity())).collect();
    assert_eq!(kinds, [(8, Severity::Hint), (8, Severity::Warning)], "{findings:?}");
    assert!(
        matches!(&findings[1].kind, FindingKind::LibraryAbsent { library, .. } if library.as_str() == "my")
    );
}

#[test]
fn stand_ins_offers_and_nozzles() {
    let findings = check(&[
        ("filament", "a", "replaces = \"b\"\n"),
        ("filament", "b", "replaces = \"a\"\n"),
        (
            "filament",
            "c",
            "replaces = \"fine\"\n[[for]]\nprocess = \"coarse\"\n[[for]]\nnozzle_material = \"wood\"\n",
        ),
        ("filament", "d", "[for]\nnozzle = 0.4\n"),
        (
            "filament",
            "e",
            "extends = \"d\"\n[[when]]\nnozzle = 0.2\nprocess = \"fine\"\nsettings.flow.ratio = 1.1\n",
        ),
        ("process", "fine", "[for]\nprocess = \"fine\"\n"),
        (
            "printer",
            "p",
            "[printer]\nnozzles = [0.2, 0.4, 0.6]\ndefault = { filaments = [\"d\"] }\nunsupported_plates = \"wood\"\n\
             [settings]\nnozzle.flow = \"high\"\n[[when]]\nnozzle = 0.2\n[when.printer]\nruns_gcode_of = \"q\"\n",
        ),
    ]);
    assert_eq!(
        findings,
        [
            "filaments/a.toml:5: error: a preset cannot replace itself, not even by way of others",
            "filaments/b.toml:5: error: a preset cannot replace itself, not even by way of others",
            "filaments/c.toml:5: error: `replaces`: `lib:fine` is a process, not a filament",
            "filaments/c.toml:6: error: `for.process`: there is no process `lib:coarse`",
            "filaments/c.toml:6: warning: `nozzle_material`: this version does not know `wood`; known are undefined, \
             hardened_steel, stainless_steel, tungsten_carbide, brass",
            "filaments/e.toml:7: warning: only the [for] of a filament can ask for a `process`",
            "filaments/e.toml:7: warning: this table never matches: its `nozzle` contradicts that of [for]",
            "printers/p.toml:7: warning: `printer.default.filaments`: `lib:d` is not offered for this printer with a \
             nozzle of 0.2, 0.6 mm",
            "printers/p.toml:8: warning: `printer.unsupported_plates`: this version does not know `wood`; known are \
             default, cool, engineering, high_temperature, textured_pei, textured_cool, supertack",
            "printers/p.toml:10: hint: `nozzle.flow` comes from what is installed in the printer; what is written here \
             is not used",
            "printers/p.toml:12: error: `printer.runs_gcode_of`: there is no printer `lib:q`",
            "processes/fine.toml:5: warning: only the [for] of a filament can ask for a `process`",
        ]
    );
}

#[test]
fn what_fits_a_printer_can_depend_on_the_nozzle() {
    let printer = "[printer]\nnozzles = [0.4, 0.6]\nnozzle_flows = \"standard\"\n[[when]]\nnozzle = 0.6\n\
                   [when.printer]\nnozzle_flows = [\"standard\", \"high\"]\ntags = \"big\"\n";
    let of = |rest| check(&[("printer", "one", printer), ("filament", "x", rest)]);
    for fits in [
        "[for]\nprinter = \"one\"\nnozzle_flow = \"high\"\n",
        "[for]\nprinter = \"one\"\nnozzle = 0.6\nnozzle_flow = \"high\"\ntags = \"big\"\n",
        "[for]\nprinter = \"one\"\nnozzle = 0.4\n",
    ] {
        assert_eq!(of(fits), [""; 0]);
    }
    for never in [
        "[for]\nprinter = \"one\"\nnozzle = 0.4\nnozzle_flow = \"high\"\n",
        "[for]\nprinter = \"one\"\nnozzle = 0.4\ntags = \"big\"\n",
    ] {
        assert_eq!(of(never).len(), 1, "{never}");
    }
}

#[test]
fn words_and_files_of_a_printer() {
    let printer = "[printer]\ndefault_nozzle_material = \"wood\"\nhost_type = \"pigeon\"\n\
                   hotend_model = \"assets/no.stl\"\n";
    let found = check(&[("printer", "one", printer)]);
    assert_eq!(found.len(), 3, "{found:#?}");
    for (line, field) in ["default_nozzle_material", "host_type", "hotend_model"].iter().enumerate() {
        assert!(
            found[line].contains(&format!("toml:{}:", line + 6)) && found[line].contains(field),
            "{found:#?}"
        );
    }
    let good =
        "[printer]\ndefault_nozzle_material = [\"brass\", \"hardened_steel\"]\nhost_type = \"moonraker\"\n";
    assert_eq!(check(&[("printer", "one", good)]), [""; 0]);
}
