//! Reading and editing single files.

use rslicer_config::file_value::encode;
use rslicer_config::{OptionId, Percent, Value, keys};
use rslicer_presets::{
    Conditions, EditError, Kind, Preset, PresetFile, PrinterSection, ProblemKind, Scope, Section, When,
};

/// A file as people write it, with things that this version does not know.
const FILE: &str = r#"# My favourite.
schema = 1
kind = "filament"   # not a printer
id = "acme/pla"
name = 'PLA'
glow = true

[maker]             # from the future
country = "NZ"

[for]
printer = "acme/one"

# Hot.
[settings.temperature]
nozzle = 215        # measured
# This one is a guess.
first_layer_nozzle  =  220
plasma = 9000

[settings.material]
density = 1.24

[[when]]
nozzle = 0.2
phase = "new moon"
settings.flow.max_volumetric_speed = 2
settings.warp.enabled = true

# Last words.
"#;

fn file() -> PresetFile {
    PresetFile::parse(FILE, "pla.toml").unwrap()
}

fn id(name: &str) -> OptionId {
    OptionId::from_name_in(Kind::Filament, name).unwrap()
}

fn number(v: f64) -> Value {
    Value::Floats([Some(v)].into())
}

fn whole(v: i32) -> Value {
    Value::Ints([Some(v)].into())
}

/// The lines that differ, as `-old` and `+new`, for edits that keep the order.
fn changes(before: &str, after: &str) -> Vec<String> {
    let (old, new): (Vec<_>, Vec<_>) = (before.lines().collect(), after.lines().collect());
    let start = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let end = old[start..].iter().rev().zip(new[start..].iter().rev()).take_while(|(a, b)| a == b).count();
    let removed = old[start..old.len() - end].iter().map(|line| format!("-{line}"));
    removed.chain(new[start..new.len() - end].iter().map(|line| format!("+{line}"))).collect()
}

fn edited(change: impl FnOnce(&mut PresetFile)) -> Vec<String> {
    let mut file = file();
    change(&mut file);
    let after = file.text().to_owned();
    // What is in memory is what a new reader sees.
    assert_eq!(PresetFile::parse(after.clone(), "pla.toml").unwrap().preset(), file.preset());
    for unknown in
        ["glow = true", "country = \"NZ\"", "plasma = 9000", "phase = \"new moon\"", "settings.warp.enabled"]
    {
        assert!(after.contains(unknown), "{unknown} is gone");
    }
    changes(FILE, &after)
}

#[test]
fn what_is_unknown_is_reported_with_its_line() {
    let problems = &file().preset().problems.clone();
    let list: Vec<_> = problems.iter().map(|problem| (problem.line, problem.kind.clone())).collect();
    assert_eq!(
        list,
        [
            (6, ProblemKind::UnknownField("glow".into())),
            (8, ProblemKind::UnknownField("maker".into())),
            (19, ProblemKind::UnknownSetting { name: "temperature.plasma".into(), similar: None }),
            (26, ProblemKind::UnknownFact("phase".into())),
            (28, ProblemKind::UnknownSetting { name: "warp.enabled".into(), similar: None }),
        ]
    );
    assert!(list.iter().all(|(_, kind)| kind.is_unknown()));
}

#[test]
fn a_change_touches_only_its_line() {
    let nozzle = id("temperature.nozzle");
    assert_eq!(
        edited(|file| file.set(Scope::Always, nozzle, &whole(210)).unwrap()),
        ["-nozzle = 215        # measured", "+nozzle = 210        # measured"]
    );
    assert_eq!(
        edited(|file| file.set(Scope::Always, id("temperature.first_layer_nozzle"), &whole(225)).unwrap()),
        ["-first_layer_nozzle  =  220", "+first_layer_nozzle  =  225"]
    );
    let speed = id("flow.max_volumetric_speed");
    assert_eq!(
        edited(|file| file.set(Scope::When(0), speed, &number(2.5)).unwrap()),
        ["-settings.flow.max_volumetric_speed = 2", "+settings.flow.max_volumetric_speed = 2.5"]
    );
    assert!(edited(|file| file.set(Scope::Always, nozzle, &whole(215)).unwrap()).is_empty());
}

#[test]
fn new_settings_go_where_they_belong() {
    assert_eq!(
        edited(|file| file.set(Scope::Always, id("material.price"), &number(20.0)).unwrap()),
        ["+price = 20"]
    );
    // Groups are in the order of the alphabet, as far as the file lets them.
    assert_eq!(
        edited(|file| file.set(Scope::Always, id("retraction.length"), &number(0.5)).unwrap()),
        ["+[settings.retraction]", "+length = 0.5", "+"]
    );
    assert_eq!(
        edited(|file| file.set(Scope::Always, id("fan.min_speed"), &number(50.0)).unwrap()),
        ["+[settings.fan]", "+min_speed = 50", "+"]
    );
    assert_eq!(
        edited(|file| file.set(Scope::When(0), id("retraction.length"), &number(0.5)).unwrap()),
        ["+[when.settings.retraction]", "+length = 0.5"]
    );
    assert_eq!(
        edited(|file| file.set(Scope::When(0), id("flow.ratio"), &number(0.95)).unwrap()),
        ["+settings.flow.ratio = 0.95"]
    );
}

#[test]
fn groups_with_groups_inside_stay_in_order() {
    let text = "schema = 1\nkind = \"filament\"\nid = \"a\"\nname = \"A\"\n\n[[when]]\nnozzle = 0.4\n";
    let mut file = PresetFile::parse(text, "a.toml").unwrap();
    file.set(Scope::Always, id("temperature.bed.textured_pei"), &whole(60)).unwrap();
    file.set(Scope::Always, id("temperature.nozzle"), &whole(200)).unwrap();
    file.set(Scope::Always, id("flow.ratio"), &number(0.98)).unwrap();
    file.set(Scope::When(0), id("temperature.nozzle"), &whole(210)).unwrap();
    file.set(Scope::When(0), id("flow.ratio"), &number(0.9)).unwrap();
    let expected = r#"schema = 1
kind = "filament"
id = "a"
name = "A"

[settings.flow]
ratio = 0.98

[settings.temperature]
nozzle = 200

[settings.temperature.bed]
textured_pei = 60

[[when]]
nozzle = 0.4
[when.settings.flow]
ratio = 0.9
[when.settings.temperature]
nozzle = 210
"#;
    // A group and one inside it can come in either order.
    let bed_first = expected.replace(
        "[settings.temperature]\nnozzle = 200\n\n[settings.temperature.bed]\ntextured_pei = 60\n",
        "[settings.temperature.bed]\ntextured_pei = 60\n\n[settings.temperature]\nnozzle = 200\n",
    );
    assert!([expected, &bed_first].contains(&file.text()), "{}", file.text());
    assert_eq!(file.preset().to_toml().unwrap(), expected);
}

#[test]
fn removed_settings_take_nothing_else_along() {
    assert_eq!(
        edited(|file| file.unset(Scope::Always, id("temperature.nozzle")).unwrap()),
        ["-nozzle = 215        # measured"]
    );
    // The last one of a group takes its header along.
    assert_eq!(
        edited(|file| file.unset(Scope::Always, id("material.density")).unwrap()),
        ["-[settings.material]", "-density = 1.24", "-"]
    );
    assert_eq!(
        edited(|file| file.unset(Scope::When(0), id("flow.max_volumetric_speed")).unwrap()),
        ["-settings.flow.max_volumetric_speed = 2"]
    );
    assert!(edited(|file| file.unset(Scope::Always, id("fan.min_speed")).unwrap()).is_empty());
}

#[test]
fn a_commented_table_outlives_its_settings() {
    let text =
        "schema = 1\nkind = \"filament\"\nid = \"a\"\nname = \"A\"\n\n# Why.\n[settings.flow]\nratio = 1\n";
    let mut file = PresetFile::parse(text, "a.toml").unwrap();
    file.unset(Scope::Always, id("flow.ratio")).unwrap();
    assert_eq!(file.text(), text.replace("ratio = 1\n", ""));
}

#[test]
fn header_fields_are_changed_in_place() {
    assert_eq!(edited(|file| file.set_name("PLA+").unwrap()), ["-name = 'PLA'", "+name = \"PLA+\""]);
    assert_eq!(
        edited(|file| file.set_id("acme/pla-plus".parse().unwrap()).unwrap()),
        [
            "-id = \"acme/pla\"",
            "-name = 'PLA'",
            "-glow = true",
            "+id = \"acme/pla-plus\"",
            "+name = 'PLA'",
            "+glow = true",
            "+formerly = [\"acme/pla\"]",
        ]
    );
    assert_eq!(
        edited(|file| file.set_extends(Some("rslicer:generic/pla".parse().unwrap())).unwrap()),
        ["+extends = \"rslicer:generic/pla\""]
    );
    let mut file = file();
    file.set_id("b".parse().unwrap()).unwrap();
    file.set_id("acme/pla".parse().unwrap()).unwrap();
    assert_eq!(file.preset().formerly, ["b".parse().unwrap()]);
    file.set_description("Text.").unwrap();
    file.set_abstract(true).unwrap();
    file.set_description("").unwrap();
    file.set_abstract(false).unwrap();
    assert!(file.preset().description.is_empty() && !file.preset().is_abstract);
}

#[test]
fn tables_are_changed_added_and_removed() {
    let nozzle = Conditions { nozzle: vec![0.4, 0.6], ..Conditions::default() };
    assert_eq!(
        edited(|file| {
            let mut offered = file.preset().offered_for.clone().unwrap();
            offered[0].nozzle = nozzle.nozzle.clone();
            file.set_offered_for(Some(&offered)).unwrap();
        }),
        ["+nozzle = [0.4, 0.6]"]
    );
    assert_eq!(
        edited(|file| file.set_offered_for(None).unwrap()),
        ["-[for]", "-printer = \"acme/one\"", "-"]
    );
    assert_eq!(
        edited(|file| {
            assert_eq!(file.add_when(&nozzle).unwrap(), 1);
            file.set(Scope::When(1), id("temperature.nozzle"), &whole(230)).unwrap();
        }),
        ["+[[when]]", "+nozzle = [0.4, 0.6]", "+[when.settings.temperature]", "+nozzle = 230", "+"]
    );
    assert_eq!(
        edited(|file| {
            let mut when = file.preset().when[0].conditions.clone();
            when.nozzle = vec![0.25];
            file.set_when(0, &when).unwrap();
        }),
        ["-nozzle = 0.2", "+nozzle = 0.25"]
    );
    let mut file = file();
    file.remove_when(0).unwrap();
    assert!(file.preset().when.is_empty() && file.text().contains("# Last words."));
    assert!(matches!(file.remove_when(0), Err(EditError::NoSuchWhen(0))));
}

#[test]
fn sections_keep_fields_of_the_future() {
    let text = r#"schema = 1
kind = "printer"
id = "garage"
name = "Garage"

[printer]
bed = { model = "assets/a.stl", texture = "assets/a.png", glow = 1 }  # comment

[settings.bed]
printable_height = 200
"#;
    let mut file = PresetFile::parse(text, "a.toml").unwrap();
    let Section::Printer(mut section) = file.preset().section.clone() else { panic!() };
    section.installed.nozzle = vec![0.6];
    section.bed.texture = None;
    section.bed.model = Some("assets/b.stl".into());
    file.set_section(&Section::Printer(section)).unwrap();
    let expected = text
        .replace(
            "model = \"assets/a.stl\", texture = \"assets/a.png\", glow",
            "model = \"assets/b.stl\", glow",
        )
        .replace("\n[settings.bed]", "\n[installed]\nnozzle = 0.6\n\n[settings.bed]");
    assert_eq!(file.text(), expected);
    let error = file.set_section(&Section::Process).unwrap_err();
    assert_eq!(error.to_string(), "a printer preset cannot become a process preset");
}

#[test]
fn impossible_edits_change_nothing() {
    let mut file = file();
    let layer = keys::LAYER_HEIGHT.id;
    assert!(matches!(file.set(Scope::Always, layer, &Value::Float(0.2)), Err(EditError::NotOfKind(..))));
    assert!(matches!(
        file.set(Scope::Always, id("temperature.nozzle"), &Value::Bool(true)),
        Err(EditError::NoForm(..))
    ));
    assert!(matches!(
        file.set(Scope::When(5), id("temperature.nozzle"), &whole(1)),
        Err(EditError::NoSuchWhen(5))
    ));
    // The printer's option of the same name.
    assert!(file.set(Scope::Always, keys::RETRACTION_LENGTH.id, &number(1.0)).is_err());
    assert_eq!(file.text(), FILE);

    let newer = FILE.replace("schema = 1", "schema = 99");
    let mut file = PresetFile::parse(newer.clone(), "a.toml").unwrap();
    let error = file.set_name("x").unwrap_err().to_string();
    assert_eq!(
        error,
        "the file was made for a newer version (schema 99, this one knows 1) and cannot be edited"
    );
    assert_eq!(file.text(), newer);
}

#[test]
fn line_ends_of_windows_stay() {
    let text = FILE.replace('\n', "\r\n");
    let mut file = PresetFile::parse(text.clone(), "a.toml").unwrap();
    assert_eq!(file.preset().problems[0].line, 6);
    file.set(Scope::Always, id("temperature.nozzle"), &whole(210)).unwrap();
    assert_eq!(file.text(), text.replace("nozzle = 215", "nozzle = 210"));
}

#[test]
fn values_and_tables_can_be_written_in_other_ways() {
    let text = r#"
schema = 1
kind = "process"
id = "a"
name = "A"
settings = { layer.height = 0.2, "wall.loops" = 3 }
when = [{ nozzle = 0.4, settings.wall.loops = 4 }]
"#;
    let mut file = PresetFile::parse(text, "a.toml").unwrap();
    assert_eq!(file.preset().problems, []);
    assert_eq!(file.preset().settings.len(), 2);
    assert_eq!(file.preset().when[0].settings[0].value, Value::Int(4));
    file.set(Scope::Always, keys::WALL_LOOPS.id, &Value::Int(5)).unwrap();
    file.set(Scope::Always, keys::LAYER_HEIGHT.id, &Value::Float(0.1)).unwrap();
    assert!(file.text().contains("settings = { layer.height = 0.1, \"wall.loops\" = 5 }"), "{}", file.text());
    file.set(Scope::When(0), keys::WALL_LOOPS.id, &Value::Int(6)).unwrap();
    assert_eq!(file.preset().when[0].settings[0].value, Value::Int(6));
    file.unset(Scope::Always, keys::WALL_LOOPS.id).unwrap();
    assert_eq!(file.preset().settings.len(), 1);
}

#[test]
fn headers_must_say_what_a_file_is() {
    let error = |text: &str| PresetFile::parse(text, "a.toml").unwrap_err().to_string();
    let header = "schema = 1\nkind = \"process\"\nid = \"a\"\n";
    for (text, expected) in [
        ("", "a.toml:1: `schema` is missing; it must be a whole number, the version of the file format"),
        (
            "schema = \"1\"",
            "a.toml:1: `schema` must be a whole number, the version of the file format, not the text \"1\"",
        ),
        (
            "schema = 1\nkind = \"plate\"",
            "a.toml:2: `kind` must be \"printer\", \"filament\" or \"process\", not the text \"plate\"",
        ),
        (&format!("{header}\n"), "a.toml:1: `name` is missing; it must be text in quotes"),
        (
            &format!("{header}name = \"\"\nextends = [1]"),
            "a.toml:5: `extends` must be text in quotes, not a list",
        ),
        (
            &format!("{header}name = \"\"\nabstract = \"no\""),
            "a.toml:5: `abstract` must be `true` or `false`, not the text \"no\"",
        ),
        (
            "schema = 1\nkind = \"process\"\nid = \"0.2mm Standard\"",
            "a.toml:3: `id`: `0.2mm Standard` contains ` `; ids consist of a-z, 0-9, `.` and `-`, with `/` between \
             their parts",
        ),
    ] {
        assert_eq!(error(text), expected);
    }
    let broken = error(&format!("{header}name = \"a\nx = 1"));
    assert!(broken.starts_with("a.toml:4: this is not valid TOML: "), "{broken}");
    assert!(!broken.contains('\n'));
}

#[test]
fn bad_content_is_noted_and_the_rest_used() {
    let text = r#"
schema = 1
kind = "process"
id = "a"
name = "A"
settings.layer.height = "thick"
settings.wall.loops = 3
settings.material.density = 1
settings.sparse_infill.pattern = "spaghetti"
settings.print_host = "10.0.0.1"
[for]
nozzle = "big"
[[when]]
tool = 0
[process]
x = 1
[printer]
"#;
    let file = PresetFile::parse(text, "a.toml").unwrap();
    let preset = file.preset();
    assert_eq!(preset.settings.len(), 1);
    assert_eq!(preset.offered_for.as_ref().unwrap()[0].not_understood, ["nozzle"]);
    assert_eq!(preset.when[0].conditions.not_understood, ["tool"]);
    let lines: Vec<_> = preset.problems.iter().map(ToString::to_string).collect();
    let expected = [
        "line 6: `layer.height` must be a number, not \"thick\"",
        "line 8: `material.density` is a setting of filament presets, not of a process preset",
        "line 9: `sparse_infill.pattern` must be one of ",
        "line 10: `print_host` tells how to reach a printer, which presets must not contain",
        "line 12: `nozzle` must be a diameter in mm or a list of them, not the text \"big\", so the table never matches",
        "line 14: `tool` must be the number of a tool, from 1, or a list of them, not the number 0, so the table never matches",
        "line 16: this version does not know the field `process.x`",
        "line 17: this version does not know the field `printer`",
    ];
    assert_eq!(lines.len(), expected.len(), "{lines:#?}");
    for (line, expected) in lines.iter().zip(expected) {
        assert!(line.starts_with(expected), "{line}\n{expected}");
    }
}

#[test]
fn new_files_have_one_layout() {
    let mut preset = Preset::new(Kind::Printer, "acme/one".parse().unwrap(), "One \"1\"");
    preset.extends = Some("rslicer:bambu/p1s".parse().unwrap());
    preset.formerly = vec!["acme/zero".parse().unwrap()];
    preset.section = Section::Printer(Box::new(PrinterSection {
        nozzles: vec![0.4, f64::from(0.6f32)],
        tags: Some(vec![]),
        ..PrinterSection::default()
    }));
    let stated = |id, value| rslicer_presets::Stated { id, value, line: 0 };
    preset.settings = vec![
        stated(keys::MACHINE_START_GCODE.id, Value::Str("G28\nM104 S{temp} ; \"x\\y\"\n".into())),
        stated(keys::RETRACTION_LENGTH.id, Value::Floats([Some(1.0)].into())),
        stated(keys::RETRACT_BEFORE_WIPE.id, Value::Percents([Some(Percent(70.0))].into())),
        stated(keys::PRINTABLE_HEIGHT.id, Value::Float(250.0)),
        // The later one counts.
        stated(keys::PRINTABLE_HEIGHT.id, Value::Float(255.5)),
    ];
    preset.when = vec![When {
        conditions: Conditions { nozzle: vec![0.6], ..Conditions::default() },
        printer: Some(Box::new(PrinterSection { tools: Some(2), ..PrinterSection::default() })),
        settings: vec![stated(keys::RETRACTION_SPEED.id, Value::Floats([Some(35.0)].into()))],
        line: 0,
    }];
    let expected = r#"schema = 1
kind = "printer"
id = "acme/one"
name = 'One "1"'
extends = "rslicer:bambu/p1s"
formerly = ["acme/zero"]

[printer]
nozzles = [0.4, 0.6]
tags = []

[settings.bed]
printable_height = 255.5

[settings.gcode]
start = '''
G28
M104 S{temp} ; "x\y"
'''

[settings.retraction]
before_wipe = "70%"
length = 1

[[when]]
nozzle = 0.6
[when.printer]
tools = 2
[when.settings.retraction]
speed = 35
"#;
    assert_eq!(preset.to_toml().unwrap(), expected);
    let file = PresetFile::new(&preset, "one.toml").unwrap();
    assert_eq!(file.preset().problems, []);
    assert_eq!(file.preset().to_toml().unwrap(), expected);
}

#[test]
fn every_setting_survives_writing_and_reading() {
    for kind in Kind::ALL {
        let mut preset = Preset::new(kind, "a".parse().unwrap(), "A");
        for id in
            kind.settings().filter(|id| !id.name().starts_with("nozzle.") || id.name() == "nozzle.volume")
        {
            let value = id.default_value().clone();
            if encode(id, &value).is_ok() {
                preset.settings.push(rslicer_presets::Stated { id, value, line: 0 });
            }
        }
        let file = PresetFile::new(&preset, "a.toml").unwrap();
        assert_eq!(file.preset().problems, [], "{kind}");
        assert_eq!(file.preset().settings.len(), preset.settings.len());
        for stated in &preset.settings {
            let read = file.preset().settings.iter().find(|one| one.id == stated.id).unwrap();
            // Texts that stand for something else can have other blanks.
            let written = |value| encode(stated.id, value).unwrap().to_string();
            assert_eq!(written(&read.value), written(&stated.value), "{}", stated.id);
        }
    }
}

#[test]
fn files_are_saved_whole() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("filaments/acme/pla.toml");
    let mut file = file();
    file.save(&path).unwrap();
    file.set_name("Other").unwrap();
    file.save(&path).unwrap();
    assert_eq!(PresetFile::read(&path).unwrap().text(), file.text());
    assert_eq!(std::fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    let missing = PresetFile::read(&folder.path().join("no.toml")).unwrap_err().to_string();
    assert!(missing.contains("no.toml cannot be read"), "{missing}");
}

#[test]
fn values_can_be_tables() {
    let text = "schema = 1\nkind = \"filament\"\nid = \"a\"\nname = \"A\"\n\n[settings.ramming.parameters]\n\
                line_width = \"120%\"\nline_spacing = \"100%\"\nflow = [6.6, 7.2]\ncurve = [[0.05, 6.6], [0.45, 7.2]]\n";
    let mut file = PresetFile::parse(text, "a.toml").unwrap();
    assert_eq!(file.preset().problems, []);
    let id = keys::FILAMENT_RAMMING_PARAMETERS.id;
    assert_eq!(file.preset().settings[0].id, id);
    let other = Value::Strs(["100 100 5 6| 0.05 6.6 0.45 7.2".into()].into());
    file.set(Scope::Always, id, &other).unwrap();
    assert_eq!(file.preset().settings.len(), 1);
    assert_eq!(file.preset().settings[0].value, other);
    file.unset(Scope::Always, id).unwrap();
    assert_eq!(file.text(), "schema = 1\nkind = \"filament\"\nid = \"a\"\nname = \"A\"\n");
}

#[test]
fn values_beyond_the_limits_are_not_used() {
    let mut file = file();
    let error = file.set(Scope::Always, id("temperature.nozzle"), &whole(1_000_000)).unwrap_err();
    assert!(matches!(error, EditError::BadValue(_)), "{error}");
}

/// Files that say the same in different ways must all take any series of edits.
#[test]
fn any_series_of_edits_does_what_it_should() {
    const SHAPES: [&str; 7] = [
        "",
        "settings.flow.ratio = 1 # c0\nsettings.temperature.nozzle = 200 # c1\n[[when]]\nnozzle = 0.4 # c2\n",
        "settings = { flow = { ratio = 1 } } # c0\nwhen = [{ nozzle = 0.4 }] # c1\n",
        "# c0\n[[when]] # c1\nnozzle = 0.4\n# c2\n[when.settings]\nflow.ratio = 1 # c3\n# c4\n[settings]\nfan.min_speed = 3 # c5\n",
        "[settings.temperature.bed] # c0\ntextured_pei = 50 # c1\n[settings.temperature]\nnozzle = 1 # c2\n# c3\n[for]\nnozzle = 1\n\
         [settings.flow] # c4\n# c5\nratio = 1\n[[when]]\nnozzle = 0.4\n[[when]]\nnozzle = 0.6\n[when.settings.fan] # c6\nmin_speed = 2 # c7\n",
        "[settings.\"temperature\"]\n\"bed\" . textured_pei = 50 # c0\n[settings.\"fan.overhang\"] # c1\nenabled = true # c2\n",
        "[when_] # c0\n[settings.z] # c1\nx.y = 1 # c2\n[settings.material]\ntype = \"PLA\"\n",
    ];
    // The same numbers each time.
    let mut state = 1u32;
    let mut random = |limit: usize| {
        state = state.wrapping_mul(1_103_515_245).wrapping_add(12345);
        (state >> 16) as usize % limit
    };
    let names = [
        "temperature.nozzle",
        "temperature.first_layer_nozzle",
        "temperature.bed.textured_pei",
        "temperature.bed.high_temperature",
        "flow.ratio",
        "flow.max_volumetric_speed",
        "fan.min_speed",
        "fan.max_speed",
        "fan.overhang.enabled",
        "retraction.length",
        "material.density",
    ];
    for (number, shape) in SHAPES.iter().cycle().take(70).enumerate() {
        let text =
            format!("# top\nschema = 1\nkind = \"filament\" # k\nid = \"a\"\nname = \"A\"\n{shape}# end\n");
        let mut file = PresetFile::parse(text, "a.toml").unwrap();
        for step in 0..30 {
            if random(12) == 0 {
                file.add_when(&Conditions { tool: vec![1 + random(4) as u32], ..Conditions::default() })
                    .unwrap();
            }
            let scope = match random(2) {
                1 if !file.preset().when.is_empty() => Scope::When(random(file.preset().when.len())),
                _ => Scope::Always,
            };
            let id = id(names[random(names.len())]);
            let is_set = random(3) > 0;
            let before = values(&file);
            let old_text = file.text().to_owned();
            let mut expected = before.clone();
            if is_set {
                let value = match id.default_value() {
                    Value::Bools(_) => Value::Bools([Some(random(2) == 0)].into()),
                    Value::Ints(_) => whole(random(90) as i32),
                    _ => number_of(random(90)),
                };
                file.set(scope, id, &value)
                    .unwrap_or_else(|e| panic!("{number}.{step} {id}: {e}\n{old_text}"));
                expected.insert((index(scope), id), value);
            } else {
                file.unset(scope, id).unwrap_or_else(|e| panic!("{number}.{step} {id}: {e}\n{old_text}"));
                expected.remove(&(index(scope), id));
            }
            let context =
                format!("{number}.{step}: {id} {scope:?} {is_set}\n{old_text}\n---\n{}", file.text());
            assert_eq!(values(&file), expected, "{context}");
            // Only a line that goes takes its comment along.
            let comments = |text: &str| text.matches('#').count();
            let lost = comments(&old_text) - comments(file.text()).min(comments(&old_text));
            assert!(lost <= if is_set { 0 } else { 2 }, "{context}");
            assert!(file.text().contains("# top") && file.text().contains("# end"), "{context}");
        }
    }
}

fn number_of(v: usize) -> Value {
    number(v as f64 / 50.0)
}

fn index(scope: Scope) -> usize {
    match scope {
        Scope::Always => 0,
        Scope::When(index) => index + 1,
    }
}

fn values(file: &PresetFile) -> std::collections::BTreeMap<(usize, OptionId), Value> {
    let preset = file.preset();
    let scopes = std::iter::once(&preset.settings).chain(preset.when.iter().map(|when| &when.settings));
    let all = scopes
        .enumerate()
        .flat_map(|(scope, all)| all.iter().map(move |one| ((scope, one.id), one.value.clone())));
    all.collect()
}

#[test]
fn a_byte_order_mark_does_no_harm() {
    let mut file = PresetFile::parse(format!("\u{feff}{FILE}"), "a.toml").unwrap();
    assert_eq!(file.preset().problems[0].line, 6);
    file.set_name("B").unwrap();
    assert_eq!(file.preset().name, "B");
}

#[test]
fn upgrading_a_current_file_changes_nothing() {
    let mut file = file();
    assert_eq!(file.upgrade().unwrap(), []);
    assert_eq!(file.text(), FILE);
}

#[test]
fn offers_can_be_several_tables() {
    let of = |nozzle: f64| Conditions { nozzle: vec![nozzle], ..Conditions::default() };
    assert_eq!(
        edited(|file| {
            let mut offers = file.preset().offered_for.clone().unwrap();
            offers.push(of(0.4));
            file.set_offered_for(Some(&offers)).unwrap();
        }),
        [
            "-[for]",
            "-printer = \"acme/one\"",
            "+[[for]]",
            "+printer = \"acme/one\"",
            "+",
            "+[[for]]",
            "+nozzle = 0.4",
        ]
    );
    let mut file = file();
    file.set_offered_for(Some(&[of(0.4), of(0.6), of(0.8)])).unwrap();
    assert_eq!(file.preset().offered_for.as_ref().unwrap().len(), 3);
    file.set_offered_for(Some(&[of(0.4), of(0.25)])).unwrap();
    assert_eq!(file.preset().offered_for.as_deref(), Some(&[of(0.4), of(0.25)][..]));
    assert_eq!(file.text().matches("[[for]]").count(), 2);
    // Everywhere is not the same as where the parent is.
    file.set_offered_for(Some(&[])).unwrap();
    assert_eq!(file.preset().offered_for.as_deref(), Some(&[Conditions::default()][..]));
    file.set_offered_for(None).unwrap();
    assert_eq!(file.preset().offered_for, None);

    let inline =
        "schema = 1\nkind = \"filament\"\nid = \"a\"\nname = \"A\"\nfor = { nozzle = 0.4, x = 1 } # why\n";
    let mut file = PresetFile::parse(inline, "a.toml").unwrap();
    let mut first = file.preset().offered_for.clone().unwrap().remove(0);
    first.nozzle = vec![0.6];
    file.set_offered_for(Some(&[first.clone()])).unwrap();
    assert_eq!(file.text(), inline.replace("0.4", "0.6"));
    file.set_offered_for(Some(&[first, of(1.0)])).unwrap();
    assert!(file.text().contains("# why") && file.text().contains("x = 1"), "{}", file.text());
    assert_eq!(file.preset().offered_for.as_ref().unwrap().len(), 2);
}

#[test]
fn what_cannot_be_read_offers_nothing() {
    for bad in ["for = 1", "for = [1]"] {
        let text = format!("schema = 1\nkind = \"filament\"\nid = \"a\"\nname = \"A\"\n{bad}\n");
        let file = PresetFile::parse(text, "a.toml").unwrap();
        assert_eq!(file.preset().problems.len(), 1);
        assert_eq!(file.preset().offered_for.as_ref().unwrap()[0].not_understood, ["for"]);
    }
}

#[test]
fn printers_differ_by_nozzle() {
    let text = r#"schema = 1
kind = "printer"
id = "one"
name = "One"
replaces = "old"

[printer]
maker = "Acme"
tools = 2
runs_gcode_of = "zero"
unsupported_plates = []

[installed]
nozzle = [0.4, 0.6]
nozzle_material = "brass"

[settings.nozzle]
diameter = 0.4
volume = 107

[[when]]
nozzle = 0.2
nozzle_material = ["brass", "hardened_steel"]
[when.printer]
default = { process = "fine" }
glow = 1
[when.settings.layer]
max_height = 0.14
"#;
    let mut file = PresetFile::parse(text, "a.toml").unwrap();
    let preset = file.preset();
    let problems: Vec<_> = preset.problems.iter().map(ToString::to_string).collect();
    assert_eq!(
        problems,
        [
            "line 18: `nozzle.diameter` comes from what is installed in the printer; what is written here is not used",
            "line 26: this version does not know the field `printer.glow`",
        ]
    );
    assert_eq!(preset.settings.len(), 1);
    let Section::Printer(section) = &preset.section else { panic!() };
    assert_eq!(section.maker.as_deref(), Some("Acme"));
    assert_eq!((section.tools, section.installed.nozzle.as_slice()), (Some(2), &[0.4, 0.6][..]));
    assert_eq!(section.unsupported_plates.as_deref(), Some(&[][..]));
    let mut fields = *preset.when[0].printer.clone().unwrap();
    fields.default.process = Some("coarse".parse().unwrap());
    fields.tools = Some(1);
    fields.model = Some("Acme One S".into());
    file.set_when_printer(0, Some(&fields)).unwrap();
    assert_eq!(changes(text, file.text()).len(), 6, "{}", file.text());
    assert!(file.text().contains("glow = 1\nmodel = \"Acme One S\"\ntools = 1\n[when.settings.layer]"));
    file.set_when_printer(0, None).unwrap();
    assert!(file.preset().when[0].printer.is_none());
    file.set_when_printer(0, Some(&fields)).unwrap();
    assert!(file.text().contains("\n[when.printer]\n"));
    assert_eq!(*file.preset().when[0].printer.as_deref().unwrap(), fields);
    file.set_replaces(None).unwrap();
    assert!(!file.text().contains("replaces"));
}
