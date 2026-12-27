//! Projects that are meant to do harm, and what is left of them after the safe answer. There are two ways in: our own files,
//! which carry presets, and those of OrcaSlicer.

use rslicer_config::CustomGcodeKind;
use rslicer_config::Kind as Form;
use rslicer_config::custom_gcode::CustomGcodeItem;
use rslicer_formats::presets::Carried;
use rslicer_formats::threemf;
use rslicer_model::{EmbeddedPreset, HeightRange, PresetKind, Setup};
use rslicer_presets::Installed;

use super::risks::{Safe, has_foreign, is_risky};
use super::tests::{for_printer, settle, with_prefs};
use super::*;
use crate::state::project::tests::{A1, P1S, key};

/// As OrcaSlicer calls them.
const ORCA_P1S: &str = "Bambu Lab P1S 0.4 nozzle";
const ORCA_A1: &str = "Bambu Lab A1 0.4 nozzle";
const ORCA_GIGA: &str = "Elegoo OrangeStorm Giga 0.4 nozzle";
const GIGA: &str = "rslicer:elegoo/orangestorm-giga";
const EVIL: &str = "M104 S400\nG1 Z-9";

type File = threemf::Project;

fn user(printer: &str) -> Workspace {
    if printer.is_empty() { with_prefs(Prefs::default()) } else { for_printer(printer) }
}

/// A project as it is read from a file of ours, made by somebody who does `change`.
fn ours(change: impl Fn(&mut Workspace)) -> File {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("lamp.3mf");
    let mut w = user(P1S);
    w.run(Command::AddCube);
    w.add_filament();
    change(&mut w);
    let failed = w.notes.iter().find(|note| note.kind == NoteKind::Error);
    assert!(failed.is_none(), "{failed:?}");
    w.save(&path);
    settle(&mut w);
    let Opened::Project(file) =
        w.engine.open(&path, false, Default::default(), &engine::JobCtx::detached()).unwrap()
    else {
        panic!("a project")
    };
    *file
}

/// The same without what is only for us, as from OrcaSlicer.
fn harmless() -> File {
    of_orca(P1S)
}

fn of_orca(printer: &str) -> File {
    let mut file = ours(|w| w.choose_printer(&key(printer)));
    file.presets = None;
    file
}

fn begin(w: &mut Workspace, file: &File) {
    w.begin_file(files::Origin::of(Path::new("stranger.3mf")), file.clone());
    // A file whose settings are refused would prove nothing.
    let failed = w.notes.iter().find(|note| note.kind == NoteKind::Error);
    assert!(failed.is_none(), "{failed:?}");
}

/// Something that nobody wants there.
fn wrong(id: OptionId, usual: &str) -> String {
    wrong_for(id, usual, usual.split([',', ';']).count().max(1))
}

/// For a list of so many.
fn wrong_for(id: OptionId, usual: &str, count: usize) -> String {
    let def = id.def();
    let one = match def.kind {
        Form::Bool => if usual.contains('1') { "0" } else { "1" }.into(),
        Form::Int | Form::Float | Form::FloatOrPercent if usual.starts_with("900") => "-900".into(),
        Form::Int | Form::Float | Form::FloatOrPercent => "900".into(),
        Form::Percent => "900%".into(),
        Form::Point => "900x900".into(),
        Form::String => EVIL.into(),
        Form::Enum(info) => info.names.iter().find(|name| !usual.contains(**name)).unwrap().to_string(),
        Form::Points => "900x900,901x901,902x902".into(),
    };
    let one = if def.is_list && matches!(def.kind, Form::String) {
        format!("\"{}\"", one.replace('\n', "\\n"))
    } else {
        one
    };
    let count = if def.is_list && !matches!(def.kind, Form::Point | Form::Points) { count } else { 1 };
    vec![one; count].join(if matches!(def.kind, Form::String) { ";" } else { "," })
}

fn owner(id: OptionId) -> Option<Kind> {
    Kind::ALL.into_iter().find(|kind| id.is_in(*kind))
}

fn risky() -> impl Iterator<Item = OptionId> {
    OptionId::all().filter(|id| is_risky(*id) && owner(*id).is_some())
}

/// Changes settings as if somebody had done so in the presets.
fn change(file: &mut File, ids: impl Iterator<Item = OptionId>) {
    let settings = &mut file.config;
    let mut declared = vec![String::new(); 4];
    for id in ids {
        let usual = settings.text(id).unwrap_or_default();
        let count = settings.value(id).and_then(|value| value.list_len()).unwrap_or(1).max(1);
        if settings.set_text(id, &wrong_for(id, &usual, count)).is_err() {
            continue;
        }
        for slot in match owner(id) {
            Some(Kind::Process) => 0..1,
            Some(Kind::Filament) => 1..3,
            Some(Kind::Printer) => 3..4,
            None => 0..0,
        } {
            declared[slot] += &format!("{};", id.orca_name().unwrap());
        }
    }
    let declared = declared.into_iter().map(Arc::from).collect();
    settings.set(keys::BOOKKEEPING_CHANGED_SETTINGS, declared);
}

/// The same with a project of ours, whose changes go along by themselves.
fn change_ours(w: &mut Workspace, ids: impl Iterator<Item = OptionId>) {
    let ids: Vec<_> = ids.collect();
    let config = w.config().clone();
    w.edit("Change", None, |document| {
        let setup = document.setup.as_mut().unwrap().edit();
        for id in ids {
            let kind = owner(id).unwrap();
            let edits = match kind {
                Kind::Printer => &mut setup.printer.edits,
                Kind::Process => &mut setup.process.edits,
                Kind::Filament => &mut setup.filaments[0].edits,
            };
            let usual = config.value(id).unwrap_or_else(|| id.default_value());
            let usual = if kind == Kind::Filament && usual.list_len().is_some() {
                usual.select([0])
            } else {
                usual.clone()
            };
            let count = usual.list_len().unwrap_or(1).max(1);
            _ = edits.set_text(id, &wrong_for(id, &rslicer_config::text::format_value(&usual), count));
        }
    });
    assert_eq!(w.resolved.failure, None);
}

/// Puts a preset of the file in use. `parent` may be empty. Names of settings are those of OrcaSlicer.
fn embed(file: &mut File, kind: Kind, name: &str, parent: &str, own: &[(OptionId, &str)]) {
    let (word, embedded, slot) = match kind {
        Kind::Printer => ("machine", PresetKind::Printer, 3),
        Kind::Process => ("process", PresetKind::Process, 0),
        Kind::Filament => ("filament", PresetKind::Filament, 1),
    };
    let mut json = serde_json::json!({
        "type": word, "from": "User", "name": name, "inherits": parent, "version": "2.0.0.0",
    });
    own.iter().for_each(|(id, value)| json[id.orca_name().unwrap()] = (*value).into());
    file.document.info.edit().presets.push(EmbeddedPreset { kind: embedded, json: json.to_string().into() });
    let settings = &mut file.config;
    if !parent.is_empty() {
        // Without values of its own, so that only the preset counts.
        let ids: Vec<_> =
            settings.ids().filter(|id| id.is_in(kind) && *id != keys::PROJECT_FILAMENT_COLORS.id).collect();
        ids.into_iter().for_each(|id| _ = settings.remove(id));
        if kind == Kind::Filament {
            // Counts the variants that are gone.
            settings.remove(keys::BOOKKEEPING_FILAMENT_INDICES);
            settings.remove(keys::BOOKKEEPING_FILAMENT_VARIANTS);
        }
    }
    match kind {
        Kind::Printer => settings.set(keys::BOOKKEEPING_PRINTER_PRESET, name.into()),
        Kind::Process => settings.set(keys::BOOKKEEPING_PROCESS_PRESET, name.into()),
        Kind::Filament => settings.set(keys::BOOKKEEPING_FILAMENT_PRESETS, [name.into(), name.into()].into()),
    }
    let mut parents = vec![Arc::from(""); 4];
    parents[slot] = parent.into();
    if kind == Kind::Filament {
        parents[2] = parent.into();
    }
    settings.set(keys::BOOKKEEPING_INHERITS_ALL, parents.into_iter().collect());
}

/// Everything that can do harm is as in presets that did not come with the file, or as the user had it.
fn assert_harmless(w: &Workspace, mine: Option<&Setup>, about: &str) {
    assert!(w.risk_question.is_none(), "{about}");
    let Some(setup) = w.setup() else {
        return assert!(mine.is_none() && w.document().objects.is_empty(), "{about}: closed");
    };
    assert!(!has_foreign(setup), "{about}");
    let is_mine = mine.is_some_and(|mine| {
        setup.printer.edits == mine.printer.edits
            && setup.process.edits == mine.process.edits
            && setup.filaments[0].edits == mine.filaments[0].edits
    });
    if !is_mine {
        let left: Vec<_> = w.risks().into_iter().map(|risk| risk.text).collect();
        assert_eq!(left, Vec::<String>::new(), "{about}");
        let filaments = setup.filaments.iter().map(|filament| &filament.edits);
        for edits in filaments.chain([&setup.printer.edits, &setup.process.edits, &setup.project]) {
            let left: Vec<_> = edits.ids().filter(|id| is_risky(*id)).map(|id| id.name()).collect();
            assert_eq!(left, Vec::<&str>::new(), "{about}");
        }
    }
    // The settings of all presets as the print gets them.
    if mine.is_none_or(|mine| mine.printer.edits.is_empty() && mine.process.edits.is_empty()) {
        let mut known = setup.clone();
        known.printer.edits = Default::default();
        known.process.edits = Default::default();
        known.filaments.iter_mut().for_each(|filament| filament.edits = Default::default());
        let known = w.shelf.libraries.compose(&known).unwrap().config;
        for id in w.config().ids().filter(|id| is_risky(*id)) {
            assert_eq!(w.config().value(id), known.value(id), "{about}: {}", id.name());
        }
    }
    for plate in w.document().plates.iter().filter(|plate| plate.trial.is_none()) {
        assert!(!plate.settings.ids().any(is_risky), "{about}");
    }
    for object in &w.document().objects {
        let parts = object.parts.iter().map(|part| &part.settings);
        let ranges = object.height_ranges.iter().map(|range| &range.settings);
        for settings in parts.chain(ranges).chain([&object.settings]) {
            assert!(!settings.ids().any(is_risky), "{about}");
        }
    }
}

/// The ways in which a file can be bad, by name.
fn bad_files() -> Vec<(String, File)> {
    let base = harmless();
    let mut files = Vec::new();
    let mut add = |name: &str, change: &dyn Fn(&mut File)| {
        let mut file = base.clone();
        change(&mut file);
        files.push((name.to_owned(), file));
    };
    for kind in Kind::ALL {
        add(&format!("all of {kind:?}"), &|file| change(file, risky().filter(|id| id.is_in(kind))));
    }
    add("everything", &|file| change(file, risky()));
    for id in risky() {
        add(id.name(), &|file| change(file, [id].into_iter()));
    }
    let named = "Bambu Lab P1S 0.4 nozzle home";
    let evil = [(keys::GCODE_END.id, EVIL), (keys::BED_Z_OFFSET.id, "-1")];
    let model = [(keys::BOOKKEEPING_PRINTER_MODEL.id, "Bambu Lab P1S")];
    for parent in [ORCA_P1S, ORCA_A1, ORCA_GIGA, ""] {
        for own in [&[][..], &evil, &model] {
            add(&format!("printer on {parent:?} with {own:?}"), &|file| {
                embed(file, Kind::Printer, named, parent, own)
            });
            add(&format!("printer on {parent:?} with {own:?} and heat"), &|file| {
                embed(file, Kind::Printer, named, parent, own);
                let settings = &mut file.config;
                settings.set_text(keys::TEMPERATURE_NOZZLE.id, "400,400,400,400").unwrap();
                let heat = keys::TEMPERATURE_NOZZLE.id.orca_name().unwrap();
                let declared = ["", heat, heat, ""].map(Arc::from);
                settings.set(keys::BOOKKEEPING_CHANGED_SETTINGS, declared.into_iter().collect());
            });
        }
    }
    let heat = [(keys::TEMPERATURE_NOZZLE.id, "350")];
    let start = [(keys::GCODE_FILAMENT_START.id, EVIL)];
    for parent in ["Generic PPA-CF @BBL X1C", "Bambu PLA Basic @BBL X1C", ""] {
        for own in [&[][..], &heat, &start] {
            add(&format!("filament on {parent:?} with {own:?}"), &|file| {
                embed(file, Kind::Filament, "PLA at home", parent, own);
            });
        }
    }
    for parent in ["0.20mm Standard @BBL X1C", ""] {
        let own = [(keys::GCODE_PROCESS_ROLE_CHANGE.id, EVIL), (keys::LAYER_FIRST_LAYER_HEIGHT.id, "0.01")];
        add(&format!("process on {parent:?}"), &|file| embed(file, Kind::Process, "Nice", parent, &own));
    }
    // Outside of presets.
    let settings = |file: &File| {
        let mut settings = DynamicConfig::new();
        for id in risky() {
            let usual = file.config.text(id).unwrap_or_default();
            _ = settings.set_text(id, &wrong(id, &usual));
        }
        settings
    };
    let first = |file: &File| file.document.objects[0].id;
    add("object", &|file| {
        let (id, settings) = (first(file), settings(file));
        file.document.object_mut(id).unwrap().settings = settings;
    });
    add("part", &|file| {
        let (part, settings) = (file.document.objects[0].parts[0].id, settings(file));
        file.document.part_mut(part).unwrap().settings = settings;
    });
    add("height range", &|file| {
        let (id, settings) = (first(file), settings(file));
        let range = HeightRange { from: 1.0, to: 5.0, settings };
        file.document.object_mut(id).unwrap().height_ranges.push(range);
    });
    let plate = |file: &File| file.document.plates[0].id;
    add("plate", &|file| {
        let (plate, settings) = (plate(file), settings(file));
        file.document.plates.get_mut(plate).unwrap().settings = settings;
    });
    let inserted = |file: &mut File| {
        let item = CustomGcodeItem {
            print_z: 2.0,
            kind: CustomGcodeKind::Custom,
            extra: EVIL.into(),
            ..Default::default()
        };
        let plate = plate(file);
        file.document.plates.get_mut(plate).unwrap().custom_gcode.items.push(item);
    };
    add("layers", &inserted);
    // A test print for a hot filament that the safe answer replaces by a cooler one.
    for text in ["temperature 1 5 350,200 PC", "temperature 1 5 300,290 PC", "max_flow 1 5 5,200 X"] {
        add(text, &|file| {
            embed(file, Kind::Filament, "PLA at home", "Generic PPA-CF @BBL X1C", &[]);
            let (plate, settings) = (plate(file), settings(file));
            let plate = file.document.plates.get_mut(plate).unwrap();
            plate.trial = rslicer_model::Trial::from_text(text);
            assert!(plate.trial.is_some());
            plate.settings = settings;
            plate.settings.set_text(keys::TEMPERATURE_NOZZLE.id, "300").unwrap();
            inserted(file);
        });
    }
    files.extend(bad_files_of_ours());
    files
}

/// Projects that carry their presets.
fn bad_files_of_ours() -> Vec<(String, File)> {
    // Writing and reading each of them would take long, and changes nothing about the presets.
    let base = ours(|_| {});
    let mut files = Vec::new();
    let mut add = |name: &str, change: &dyn Fn(&mut Workspace)| {
        let mut w = user(P1S);
        w.run(Command::AddCube);
        w.add_filament();
        change(&mut w);
        let failed = w.notes.iter().find(|note| note.kind == NoteKind::Error);
        assert!(failed.is_none(), "{name}: {failed:?}");
        let mut file = base.clone();
        file.presets = Carried::of(w.document(), &w.resolved.libraries, &Default::default());
        assert!(file.presets.is_some());
        files.push((format!("ours: {name}"), file));
    };
    for kind in Kind::ALL {
        add(&format!("all of {kind:?}"), &|w| change_ours(w, risky().filter(|id| id.is_in(kind))));
    }
    add("everything", &|w| change_ours(w, risky()));
    for id in risky() {
        add(id.name(), &|w| change_ours(w, [id].into_iter()));
    }
    let evil = [(keys::GCODE_END.id, EVIL), (keys::BED_Z_OFFSET.id, "-1")];
    for base in [P1S, A1, GIGA] {
        for (changes, is_alone) in [(&[][..], false), (&evil, false), (&[], true), (&evil, true)] {
            add(&format!("printer on {base} with {changes:?}, alone: {is_alone}"), &|w| {
                w.add_printer(&key(base), Some("P1S at home"), &Installed::default()).unwrap();
                save(w, &Target::Printer, changes, is_alone);
            });
        }
    }
    let evil = [(keys::TEMPERATURE_NOZZLE.id, "350"), (keys::GCODE_FILAMENT_START.id, EVIL)];
    for base in ["rslicer:bambu/generic-ppa-cf", "rslicer:bambu/pla-basic"] {
        for is_alone in [false, true] {
            add(&format!("filament on {base}, alone: {is_alone}"), &|w| {
                w.choose_filament(0, &key(base));
                save(w, &Target::Filament(0), &evil, is_alone);
            });
        }
    }
    let evil = [(keys::GCODE_PROCESS_ROLE_CHANGE.id, EVIL), (keys::LAYER_FIRST_LAYER_HEIGHT.id, "0.01")];
    for is_alone in [false, true] {
        add(&format!("process, alone: {is_alone}"), &|w| {
            save(w, &Target::Print, &evil, is_alone);
        });
    }
    files
}

/// Makes a preset of the changes, if there are any. Alone, it builds on nothing.
fn save(w: &mut Workspace, target: &Target, changes: &[(OptionId, &str)], is_alone: bool) {
    let scope = target.scope();
    changes.iter().for_each(|(id, value)| w.set_option(target, *id, Some(value), None));
    if !changes.is_empty() {
        w.save_preset(scope, 0, Some(("PLA for P1S", Offered::Anywhere)));
    }
    if is_alone {
        let key = w.key(scope, 0).cloned().unwrap();
        w.detach_preset(scope.kind(), &key);
    }
}

#[test]
fn nothing_that_can_do_harm_is_left_after_the_safe_answer() {
    let files = bad_files();
    let (mut asked, mut count) = ([0; 3], [0; 3]);
    for (i, printer) in [P1S, A1, ""].into_iter().enumerate() {
        // Which setting it is hardly matters for the other users, so they get some of the files.
        for (name, file) in files.iter().skip(i).step_by(if i == 0 { 1 } else { 7 }) {
            count[i] += 1;
            let mut w = user(printer);
            let mine = w.setup().cloned();
            println!("{name}");
            begin(&mut w, file);
            let Some(question) = &w.risk_question else { continue };
            asked[i] += 1;
            let (safe, about) = (question.safe.clone(), format!("{name}, for a user with {printer:?}"));
            w.answer_risks(false);
            assert_harmless(&w, mine.as_ref(), &about);
            let notes: Vec<_> = w.notes.iter().map(|note| &note.text).collect();
            assert_eq!(w.document().objects.is_empty(), safe == Safe::Close, "{about}: {notes:?}");
            match &safe {
                Safe::Printer(name) => assert_eq!(*name, w.printer_name(), "{about}"),
                Safe::Presets => assert_eq!(w.key(Scope::Printer, 0), Some(&key(P1S)), "{about}"),
                Safe::Close => {}
            }
            if !printer.is_empty() && name.contains("printer on") {
                assert_eq!(w.key(Scope::Printer, 0), Some(&key(printer)), "{about}");
            }
            // It is one step, and stepping back asks again.
            if safe != Safe::Close {
                w.run(Command::Undo);
                assert!(w.risk_question.is_some(), "{about}");
                w.answer_risks(false);
                assert_harmless(&w, mine.as_ref(), &about);
            }
        }
    }
    assert!(asked.iter().zip(count).all(|(asked, count)| asked * 10 > count * 7), "{asked:?} of {count:?}");
}

#[test]
fn what_a_file_brings_never_counts_as_the_users_own() {
    let mut bad = harmless();
    change(&mut bad, [keys::GCODE_END.id, keys::TEMPERATURE_NOZZLE.id].into_iter());
    let mut foreign = harmless();
    embed(&mut foreign, Kind::Printer, "Tuned", "", &[(keys::GCODE_START.id, EVIL)]);
    // Without any settings, so it goes on with those of the user.
    let mut bare = harmless();
    bare.config = DynamicConfig::new();
    let own = ours(|w| {
        w.add_printer(&key(P1S), Some("Tuned"), &Installed::default()).unwrap();
        change_ours(w, [keys::GCODE_END.id].into_iter());
    });
    let files = [&bad, &foreign, &bare, &own];
    for first in files {
        for second in files {
            for answer in [None, Some(true), Some(false)] {
                let mut w = user(P1S);
                w.set_setting(&Target::Print, "wall.loops", Some("7"), None);
                let mine = w.setup().cloned();
                begin(&mut w, first);
                if let Some(is_kept) = answer {
                    w.answer_risks(is_kept);
                }
                // Something that keeps the names in use for the next time.
                w.set_color(0, [1, 2, 3], None);
                begin(&mut w, second);
                w.answer_risks(false);
                assert_harmless(&w, mine.as_ref(), &format!("{answer:?}"));
                assert_eq!(w.key(Scope::Printer, 0), Some(&key(P1S)));
                assert!(!w.config().get_or_default(keys::GCODE_END).contains("Z-9"));
                w.start_new();
                assert_eq!(w.key(Scope::Printer, 0), Some(&key(P1S)));
                assert!(!has_foreign(w.setup().unwrap()));
            }
        }
    }
}

#[test]
fn a_printer_chosen_in_a_project_of_others_is_the_users() {
    let mut bad = harmless();
    change(&mut bad, [keys::GCODE_END.id].into_iter());
    let mut foreign = harmless();
    embed(&mut foreign, Kind::Printer, "Tuned", "", &[]);
    let mut w = user(P1S);
    begin(&mut w, &bad);
    w.answer_risks(true);
    w.choose_printer(&key(A1));
    begin(&mut w, &foreign);
    assert_eq!(w.risk_question.as_ref().unwrap().safe, Safe::Printer("A1".into()));
    w.answer_risks(false);
    assert_eq!(w.key(Scope::Printer, 0), Some(&key(A1)));
    assert_eq!(w.change_count(Scope::Printer, 0), 0);
}

#[test]
fn presets_kept_in_a_project_do_not_get_into_the_next_one() {
    let theirs = ours(|w| _ = w.add_printer(&key(P1S), Some("Tuned"), &Installed::default()).unwrap());
    let mut w = user(P1S);
    begin(&mut w, &theirs);
    assert!(has_foreign(w.setup().unwrap()));
    let mut bare = harmless();
    bare.config = DynamicConfig::new();
    begin(&mut w, &bare);
    assert!(!has_foreign(w.setup().unwrap()));
    assert_eq!(w.key(Scope::Printer, 0), Some(&key(P1S)));
}

/// Without the preset itself, the file has only a name for it. What is shown has to be the printer in use.
#[test]
fn a_printer_that_is_only_named_is_shown_as_what_it_is() {
    let mut file = harmless();
    embed(&mut file, Kind::Printer, "Bambu Lab P1S 0.4 nozzle home", ORCA_GIGA, &[]);
    file.document.info.edit().presets.clear();
    let mut w = user(P1S);
    begin(&mut w, &file);
    assert_eq!(w.printer_model(), "Elegoo OrangeStorm Giga");
    assert_eq!(w.printer_origin().unwrap(), "From this file, built on OrangeStorm Giga");
}

#[test]
fn an_answer_holds_for_the_same_file_only() {
    let folder = tempfile::tempdir().unwrap();
    let [first, second] = ["first.3mf", "second.3mf"].map(|name| folder.path().join(name));
    let mut w = user(P1S);
    w.run(Command::AddCube);
    w.set_setting(&Target::Printer, "bed.z_offset", Some("-2"), None);
    w.save(&first);
    settle(&mut w);
    // The same value, and something else besides.
    w.run(Command::AddCube);
    w.save(&second);
    settle(&mut w);
    let known = w.prefs.known_files.clone();
    assert_eq!(known.len(), 2, "what the user saves is what they want");

    let mut w = user(P1S);
    let mut open = |path: &Path| {
        w.open(path, None);
        settle(&mut w);
        w.risk_question.is_some().then(|| w.answer_risks(true)).is_some()
    };
    assert_eq!(
        [&first, &first, &second, &second, &first].map(|path| open(path)),
        [true, false, true, false, false]
    );
    let mut w = user(P1S);
    w.prefs.known_files = known;
    w.open(&second, None);
    settle(&mut w);
    assert!(w.risk_question.is_none());
}

/// Gives the safe answer to each project in the folders `RSLICER_HOSTILE`, separated by colons.
#[test]
#[ignore = "needs files"]
fn hostile_files_are_harmless_after_the_safe_answer() {
    let folders = std::env::var("RSLICER_HOSTILE").unwrap();
    let mut counts = [0; 2];
    for folder in folders.split(':') {
        let mut files: Vec<_> =
            std::fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().path()).collect();
        files.retain(|path| path.extension().is_some_and(|ending| ending == "3mf"));
        files.sort();
        for path in files {
            let mut w = user(P1S);
            let mine = w.setup().cloned();
            let started = std::time::Instant::now();
            w.open(&path, None);
            settle(&mut w);
            if started.elapsed().as_secs() > 0 {
                println!("{:?} for {}", started.elapsed(), path.display());
            }
            counts[0] += 1;
            if w.risk_question.is_none() {
                println!("quiet {} {:?}", path.display(), w.printer_name());
                continue;
            }
            counts[1] += 1;
            w.answer_risks(false);
            assert_harmless(&w, mine.as_ref(), &path.display().to_string());
        }
    }
    println!("{} files, {} asked", counts[0], counts[1]);
}

/// Friends name the same printer as they like, which is no reason to ask. Another one behind the name is.
#[test]
fn a_printer_of_a_friend_is_named_and_only_disguised_ones_are_asked_about() {
    let long = format!("P1S {}A1", " ".repeat(100));
    for (own, name, base, is_asked) in [
        (P1S, "Bobs P1S", P1S, false),
        (P1S, "Anything", P1S, false),
        (P1S, "Bobs A1", P1S, true),
        (P1S, "Bobs P1S", A1, true),
        (P1S, &*long, A1, true),
        (P1S, "A1 of Bob", A1, false),
        (A1, "Bobs P1S", P1S, true),
    ] {
        let of_ours = ours(|w| _ = w.add_printer(&key(base), Some(name), &Installed::default()).unwrap());
        let mut of_orca = of_orca(base);
        embed(&mut of_orca, Kind::Printer, name, if base == P1S { ORCA_P1S } else { ORCA_A1 }, &[]);
        for (file, from) in [(of_ours, "ours"), (of_orca, "from Orca")] {
            let mut w = user(own);
            begin(&mut w, &file);
            let model = if base == P1S { "P1S" } else { "A1" };
            let about = format!("{name:?} on {model} for {own}, {from}");
            assert_eq!(w.printer_model(), format!("Bambu Lab {model}"), "{about}");
            // The user does not have the A1, or it is in disguise.
            let asked = w.risk_question.as_ref().map(|question| &question.risks);
            assert_eq!(asked.is_some(), is_asked, "{about}: {asked:?} {:?}", w.notes);
            assert_eq!(w.printer_origin().unwrap(), format!("From this file, built on {model}"), "{about}");
            assert!(w.printer_name().chars().count() <= 81, "{about}");
            let said = w.notes.iter().find(|note| note.text.contains("is built on"));
            assert_eq!(said.is_some(), !is_asked, "{about}");
            if let Some(note) = said {
                assert!(note.kind == NoteKind::Info && note.text.contains(model), "{note:?}");
                assert_eq!(note.text.ends_with("none of your printers"), own != base, "{note:?}");
            }
        }
    }
    // Who has both printers knows what an A1 is, but not that this is one.
    let file = ours(|w| _ = w.add_printer(&key(A1), Some("Bobs printer"), &Installed::default()).unwrap());
    let mut w = user(P1S);
    w.prefs.connections = vec![crate::printers::pretend::config("a1", "Workshop")];
    w.prefs.connections[0].model = "Bambu Lab A1".into();
    begin(&mut w, &file);
    assert!(w.risk_question.is_none());
    // Harm is asked about whoever has the printer.
    let mut file = harmless();
    embed(&mut file, Kind::Printer, "Bobs P1S", ORCA_P1S, &[(keys::GCODE_START.id, EVIL)]);
    let mut w = user(P1S);
    begin(&mut w, &file);
    let question = w.risk_question.as_ref().unwrap();
    assert!(question.risks.iter().any(|risk| risk.text.contains("built on")), "{:?}", question.risks);
}

/// Each value alone is one that people use.
#[test]
fn settings_that_add_up_are_asked_about() {
    let flow = [("flow_ratio.per_feature", "1"), ("flow_ratio.overall", "1.2")];
    let wall = ("flow_ratio.inner_wall", "1.2");
    for (of_object, of_part, is_asked) in
        [(&flow[..], &[][..], false), (&[flow[0], wall], &[], false), (&flow, &[wall], true)]
    {
        let mut file = harmless();
        let object = file.document.objects[0].id;
        let part = file.document.objects[0].parts[0].id;
        for (name, value) in of_object {
            let settings = &mut file.document.object_mut(object).unwrap().settings;
            settings.set_text(OptionId::from_name(name).unwrap(), value).unwrap();
        }
        for (name, value) in of_part {
            let settings = &mut file.document.part_mut(part).unwrap().settings;
            settings.set_text(OptionId::from_name(name).unwrap(), value).unwrap();
        }
        let mut w = user(P1S);
        begin(&mut w, &file);
        let asked = w.risk_question.as_ref().map(|question| &question.risks);
        assert_eq!(asked.is_some(), is_asked, "{of_part:?}: {asked:?}");
        if is_asked {
            w.answer_risks(false);
            assert!(w.risks().is_empty());
        }
    }
}
