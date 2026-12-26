//! Projects that are meant to do harm, and what is left of them after the safe answer.

use rslicer_config::CustomGcodeKind;
use rslicer_config::Kind as Form;
use rslicer_config::custom_gcode::CustomGcodeItem;
use rslicer_formats::threemf;
use rslicer_model::HeightRange;
use rslicer_orca::Library;

use super::risks::{Safe, has_foreign, is_risky, risks};
use super::tests::{settle, with_catalog};
use super::*;

const P1S: &str = "Bambu Lab P1S 0.4 nozzle";
const A1: &str = "Bambu Lab A1 0.4 nozzle";
const GIGA: &str = "Elegoo OrangeStorm Giga 0.4 nozzle";
const EVIL: &str = "M104 S400\nG1 Z-9";

type File = threemf::Project;

fn user(printer: &str) -> Workspace {
    let prefs = Prefs { printer: printer.into(), ..Prefs::default() };
    with_catalog(Catalog::new(Library::embedded()), prefs)
}

/// A harmless project as it is read from a file.
fn harmless() -> File {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("lamp.3mf");
    let mut w = user(P1S);
    w.run(Command::AddCube);
    w.add_filament();
    w.save(&path);
    settle(&mut w);
    let Opened::Project(file) =
        w.engine.open(&path, false, Default::default(), &engine::JobCtx::detached()).unwrap()
    else {
        panic!("a project")
    };
    *file
}

fn begin(w: &mut Workspace, file: &File) {
    w.begin_file(files::Origin::of(Path::new("stranger.3mf")), file.clone());
    // A file whose settings are refused would prove nothing.
    let failed = w.notes.iter().find(|note| note.kind == NoteKind::Error);
    assert!(failed.is_none(), "{failed:?}");
}

/// Something that nobody wants there.
fn wrong(id: OptionId, usual: &str) -> String {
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
    let count = if def.is_list && !matches!(def.kind, Form::Point | Form::Points) {
        usual.split([',', ';']).count().max(1)
    } else {
        1
    };
    vec![one; count].join(if matches!(def.kind, Form::String) { ";" } else { "," })
}

fn owner(id: OptionId) -> Option<Kind> {
    Kind::ALL.into_iter().find(|kind| kind.has(id))
}

/// Changes settings as if somebody had done so in the presets.
fn change(file: &mut File, ids: impl Iterator<Item = OptionId>) {
    let settings = &mut file.document.profiles.edit().project;
    let mut declared = vec![String::new(); 4];
    for id in ids {
        let usual = settings.text(id).unwrap_or_default();
        if settings.set_text(id, &wrong(id, &usual)).is_err() {
            continue;
        }
        for slot in match owner(id) {
            Some(Kind::Process) => 0..1,
            Some(Kind::Filament) => 1..3,
            Some(Kind::Printer) => 3..4,
            None => 0..0,
        } {
            declared[slot] += &format!("{};", id.key());
        }
    }
    let declared = declared.into_iter().map(Arc::from).collect();
    settings.set(keys::DIFFERENT_SETTINGS_TO_SYSTEM, declared);
}

/// Puts a preset of the file in use. `parent` may be empty.
fn embed(file: &mut File, kind: Kind, name: &str, parent: &str, own: &[(&str, &str)]) {
    let (word, embedded, slot) = match kind {
        Kind::Printer => ("machine", PresetKind::Printer, 3),
        Kind::Process => ("process", PresetKind::Process, 0),
        Kind::Filament => ("filament", PresetKind::Filament, 1),
    };
    let mut json = serde_json::json!({
        "type": word, "from": "User", "name": name, "inherits": parent, "version": "2.0.0.0",
    });
    own.iter().for_each(|(key, value)| json[*key] = (*value).into());
    file.document.info.edit().presets.push(EmbeddedPreset { kind: embedded, json: json.to_string().into() });
    let settings = &mut file.document.profiles.edit().project;
    if !parent.is_empty() {
        // Without values of its own, so that only the preset counts.
        let ids: Vec<_> =
            settings.ids().filter(|id| kind.has(*id) && *id != keys::FILAMENT_COLOUR.id).collect();
        ids.into_iter().for_each(|id| _ = settings.remove(id));
        if kind == Kind::Filament {
            // Counts the variants that are gone.
            settings.remove(keys::FILAMENT_SELF_INDEX);
        }
    }
    match kind {
        Kind::Printer => settings.set(keys::PRINTER_SETTINGS_ID, name.into()),
        Kind::Process => settings.set(keys::PRINT_SETTINGS_ID, name.into()),
        Kind::Filament => settings.set(keys::FILAMENT_SETTINGS_ID, [name.into(), name.into()].into()),
    }
    let mut parents = vec![Arc::from(""); 4];
    parents[slot] = parent.into();
    if kind == Kind::Filament {
        parents[2] = parent.into();
    }
    settings.set(keys::INHERITS_GROUP, parents.into_iter().collect());
}

/// Everything that can do harm is as in presets that did not come with the file, or as the user had it.
fn assert_harmless(w: &Workspace, mine: &rslicer_orca::Selection, about: &str) {
    assert!(w.risk_question.is_none(), "{about}");
    let presets = w.presets();
    assert!(!has_foreign(presets), "{about}");
    let is_mine = presets.printer.edits == mine.printer.edits
        && presets.process.edits == mine.process.edits
        && presets.filaments[0].edits == mine.filaments[0].edits;
    if !is_mine {
        let left: Vec<_> =
            risks(w.project(), &Default::default()).into_iter().map(|risk| risk.text).collect();
        assert_eq!(left, Vec::<String>::new(), "{about}");
        for (kind, choice) in presets.choices() {
            let left: Vec<_> = choice.edits.ids().filter(|id| is_risky(*id)).map(|id| id.key()).collect();
            assert_eq!(left, Vec::<&str>::new(), "{about}, {kind:?}");
        }
    }
    // The settings of all presets as the print gets them.
    let mut known = presets.clone();
    known.printer = known.printer.preset.into();
    known.process = known.process.preset.into();
    known.filaments = known.filaments.into_iter().map(|filament| filament.preset.into()).collect();
    if mine.choices().all(|(_, choice)| !choice.is_modified()) {
        let (used, known) = (presets.full_config(), known.full_config());
        for id in used.ids().filter(|id| is_risky(*id)) {
            assert_eq!(used.value(id), known.value(id), "{about}: {}", id.key());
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
    let risky = || OptionId::all().filter(|id| is_risky(*id) && owner(*id).is_some());
    for kind in Kind::ALL {
        add(&format!("all of {kind:?}"), &|file| change(file, risky().filter(|id| kind.has(*id))));
    }
    add("everything", &|file| change(file, risky()));
    for id in risky() {
        add(id.key(), &|file| change(file, [id].into_iter()));
    }
    let named = "Bambu Lab P1S 0.4 nozzle home";
    let evil = [("machine_end_gcode", EVIL), ("z_offset", "-1")];
    for parent in [P1S, A1, GIGA, ""] {
        for own in [&[][..], &evil, &[("printer_model", "Bambu Lab P1S")]] {
            add(&format!("printer on {parent:?} with {own:?}"), &|file| {
                embed(file, Kind::Printer, named, parent, own)
            });
            add(&format!("printer on {parent:?} with {own:?} and heat"), &|file| {
                embed(file, Kind::Printer, named, parent, own);
                let settings = &mut file.document.profiles.edit().project;
                settings.set_text(keys::NOZZLE_TEMPERATURE.id, "400,400,400,400").unwrap();
                let declared = ["", "nozzle_temperature", "nozzle_temperature", ""].map(Arc::from);
                settings.set(keys::DIFFERENT_SETTINGS_TO_SYSTEM, declared.into_iter().collect());
            });
        }
    }
    for parent in ["Generic PPA-CF @BBL X1C", "Bambu PLA Basic @BBL X1C", ""] {
        for own in [&[][..], &[("nozzle_temperature", "350")], &[("filament_start_gcode", EVIL)]] {
            add(&format!("filament on {parent:?} with {own:?}"), &|file| {
                embed(file, Kind::Filament, "PLA at home", parent, own);
            });
        }
    }
    for parent in ["0.20mm Standard @BBL X1C", ""] {
        let own = [("process_change_extrusion_role_gcode", EVIL), ("initial_layer_print_height", "0.01")];
        add(&format!("process on {parent:?}"), &|file| embed(file, Kind::Process, "Nice", parent, &own));
    }
    // Outside of presets.
    let settings = |file: &File| {
        let mut settings = DynamicConfig::new();
        for id in risky() {
            let usual = file.document.profiles.project.text(id).unwrap_or_default();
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
            plate.settings.set_text(keys::NOZZLE_TEMPERATURE.id, "300").unwrap();
            inserted(file);
        });
    }
    files
}

#[test]
fn nothing_that_can_do_harm_is_left_after_the_safe_answer() {
    let files = bad_files();
    let mut asked = [0; 3];
    for (i, printer) in [P1S, A1, ""].into_iter().enumerate() {
        for (name, file) in &files {
            let mut w = user(printer);
            let mine = w.presets().clone();
            begin(&mut w, file);
            let Some(question) = &w.risk_question else { continue };
            asked[i] += 1;
            let (safe, about) = (question.safe.clone(), format!("{name}, for a user with {printer:?}"));
            w.answer_risks(false);
            assert_harmless(&w, &mine, &about);
            let notes: Vec<_> = w.notes.iter().map(|note| &note.text).collect();
            assert_eq!(w.document().objects.is_empty(), safe == Safe::Close, "{about}: {notes:?}");
            match &safe {
                Safe::Printer(name) => assert_eq!(**name, *w.presets().printer.preset.name, "{about}"),
                Safe::Presets => assert_eq!(&*w.presets().printer.preset.name, P1S, "{about}"),
                Safe::Close => {}
            }
            if !printer.is_empty() && name.starts_with("printer on") {
                assert_eq!(&*w.presets().printer.preset.name, printer, "{about}");
            }
            // It is one step, and stepping back asks again.
            if safe != Safe::Close {
                w.run(Command::Undo);
                assert!(w.risk_question.is_some(), "{about}");
                w.answer_risks(false);
                assert_harmless(&w, &mine, &about);
            }
        }
    }
    assert!(asked.iter().all(|asked| asked * 10 > files.len() * 7), "{asked:?} of {}", files.len());
}

#[test]
fn what_a_file_brings_never_counts_as_the_users_own() {
    let mut bad = harmless();
    change(&mut bad, [keys::MACHINE_END_GCODE.id, keys::NOZZLE_TEMPERATURE.id].into_iter());
    let mut foreign = harmless();
    embed(&mut foreign, Kind::Printer, "Tuned", "", &[("machine_start_gcode", EVIL)]);
    // Without any settings, so it goes on with those of the user.
    let mut bare = harmless();
    bare.document.profiles.edit().project = DynamicConfig::new();
    let files = [&bad, &foreign, &bare];
    for first in files {
        for second in files {
            for answer in [None, Some(true), Some(false)] {
                let mut w = user(P1S);
                w.set_setting(&Target::Print, "wall_loops", Some("7"), None);
                let mine = w.presets().clone();
                begin(&mut w, first);
                if let Some(is_kept) = answer {
                    w.answer_risks(is_kept);
                }
                // Something that keeps the names in use for the next time.
                w.set_color(0, [1, 2, 3], None);
                begin(&mut w, second);
                w.answer_risks(false);
                assert_harmless(&w, &mine, &format!("{answer:?}"));
                assert_eq!(&*w.presets().printer.preset.name, P1S);
                assert!(!w.config().get_or_default(keys::MACHINE_END_GCODE).contains("Z-9"));
                w.start_new();
                assert_eq!(&*w.presets().printer.preset.name, P1S);
                assert!(!has_foreign(w.presets()));
            }
        }
    }
}

#[test]
fn a_printer_chosen_in_a_project_of_others_is_the_users() {
    let mut bad = harmless();
    change(&mut bad, [keys::MACHINE_END_GCODE.id].into_iter());
    let mut foreign = harmless();
    embed(&mut foreign, Kind::Printer, "Tuned", "", &[]);
    let mut w = user(P1S);
    begin(&mut w, &bad);
    w.answer_risks(true);
    w.choose_printer(A1);
    begin(&mut w, &foreign);
    assert_eq!(w.risk_question.as_ref().unwrap().safe, Safe::Printer(A1.into()));
    w.answer_risks(false);
    assert_eq!(&*w.presets().printer.preset.name, A1);
    assert!(!w.presets().printer.is_modified());
}

#[test]
fn presets_kept_in_a_project_do_not_get_into_the_next_one() {
    let mut w = user(P1S);
    let choice = w.presets().printer.clone();
    let save = rslicer_orca::SaveAs { name: "Tuned", in_project: true, detach: false, replace: false };
    let kept = w.catalog.save_as(&choice, save).unwrap();
    w.edit_project("Use it", None, |project| project.presets.printer = kept);
    assert!(has_foreign(w.presets()));
    let mut bare = harmless();
    bare.document.profiles.edit().project = DynamicConfig::new();
    begin(&mut w, &bare);
    assert!(!has_foreign(w.presets()));
    assert_eq!(&*w.presets().printer.preset.name, P1S);
}

/// Without the preset itself, the file has only a name for it. What is shown has to be the printer in use.
#[test]
fn a_printer_that_is_only_named_is_shown_as_what_it_is() {
    let mut file = harmless();
    embed(&mut file, Kind::Printer, "Bambu Lab P1S 0.4 nozzle home", GIGA, &[]);
    file.document.info.edit().presets.clear();
    let mut w = user(P1S);
    begin(&mut w, &file);
    assert_eq!(&*w.presets().printer.preset.name, GIGA);
    assert!(!has_foreign(w.presets()));
}

#[test]
fn an_answer_holds_for_the_same_file_only() {
    let folder = tempfile::tempdir().unwrap();
    let [first, second] = ["first.3mf", "second.3mf"].map(|name| folder.path().join(name));
    let mut w = user(P1S);
    w.run(Command::AddCube);
    w.set_setting(&Target::Printer, "z_offset", Some("-2"), None);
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
            let mine = w.presets().clone();
            let started = std::time::Instant::now();
            w.open(&path, None);
            settle(&mut w);
            if started.elapsed().as_secs() > 0 {
                println!("{:?} for {}", started.elapsed(), path.display());
            }
            counts[0] += 1;
            if w.risk_question.is_none() {
                println!("quiet {} {:?}", path.display(), w.presets().printer.preset.name);
                continue;
            }
            counts[1] += 1;
            w.answer_risks(false);
            assert_harmless(&w, &mine, &path.display().to_string());
        }
    }
    println!("{} files, {} asked", counts[0], counts[1]);
}

/// Friends name the same printer as they like, which is no reason to ask. Another one behind the name is.
#[test]
fn a_printer_of_a_friend_is_named_and_only_disguised_ones_are_asked_about() {
    let long = format!("{P1S} {}A1", " ".repeat(100));
    let mine = format!("{P1S} mine");
    for (own, name, base, is_asked) in [
        (P1S, "Bobs P1S", P1S, false),
        (P1S, "Anything", P1S, false),
        (P1S, &*mine, P1S, false),
        (P1S, "Bobs A1", P1S, true),
        (P1S, "Bobs P1S", A1, true),
        (P1S, &*long, A1, true),
        (P1S, "Bambu Lab A1 0.4 nozzle of Bob", A1, false),
        (A1, "Bobs P1S", P1S, true),
    ] {
        let mut file = harmless();
        // What the file says about the model counts for nothing, and is a reason to ask.
        let model: &[_] = if is_asked { &[("printer_model", "Bambu Lab P1S")] } else { &[] };
        embed(&mut file, Kind::Printer, name, base, model);
        let mut w = user(own);
        begin(&mut w, &file);
        let model = base.trim_end_matches(" 0.4 nozzle");
        assert_eq!(w.printer_model(), model, "{name:?}");
        let about = format!("{name:?} on {base}");
        let base = short(base);
        let asked = w.risk_question.as_ref().map(|question| &question.risks);
        assert_eq!(asked.is_some(), is_asked, "{about}: {asked:?} {:?}", w.notes);
        assert_eq!(w.printer_origin().unwrap(), format!("From this file, built on {base}"), "{about}");
        assert!(w.printer_name().chars().count() <= 81, "{about}");
        let offers = w.offers();
        let offer = offers.printers.iter().find(|offer| *offer.name == *name && !offer.detail.is_empty());
        assert_eq!(offer.expect(&about).detail, format!("built on {base}"), "{about}");
        let said = w.notes.iter().find(|note| note.text.contains("is built on"));
        assert_eq!(said.is_some(), !is_asked, "{about}");
        if let Some(note) = said {
            assert!(note.kind == NoteKind::Info && note.text.contains(&base), "{note:?}");
            assert_eq!(note.text.ends_with("none of your printers"), !own.starts_with(model), "{note:?}");
        }
    }
    // Who has both printers knows what an A1 is, but not that this is one.
    let mut file = harmless();
    embed(&mut file, Kind::Printer, "Bobs printer", A1, &[]);
    let mut w = user(P1S);
    w.prefs.connections = vec![crate::printers::pretend::config("a1", "Workshop")];
    w.prefs.connections[0].model = "Bambu Lab A1".into();
    begin(&mut w, &file);
    assert!(w.risk_question.is_none());
    // Harm is asked about whoever has the printer.
    let mut file = harmless();
    embed(&mut file, Kind::Printer, "Bobs P1S", P1S, &[("machine_start_gcode", EVIL)]);
    let mut w = user(P1S);
    begin(&mut w, &file);
    let question = w.risk_question.as_ref().unwrap();
    assert!(question.risks.iter().any(|risk| risk.text.contains("built on")), "{:?}", question.risks);
}

/// Each value alone is one that people use.
#[test]
fn settings_that_add_up_are_asked_about() {
    let flow = [("set_other_flow_ratios", "1"), ("print_flow_ratio", "1.2")];
    let wall = ("inner_wall_flow_ratio", "1.2");
    for (of_object, of_part, is_asked) in
        [(&flow[..], &[][..], false), (&[flow[0], wall], &[], false), (&flow, &[wall], true)]
    {
        let mut file = harmless();
        let object = file.document.objects[0].id;
        let part = file.document.objects[0].parts[0].id;
        for (key, value) in of_object {
            let settings = &mut file.document.object_mut(object).unwrap().settings;
            settings.set_text(OptionId::from_key(key).unwrap(), value).unwrap();
        }
        for (key, value) in of_part {
            let settings = &mut file.document.part_mut(part).unwrap().settings;
            settings.set_text(OptionId::from_key(key).unwrap(), value).unwrap();
        }
        let mut w = user(P1S);
        begin(&mut w, &file);
        let asked = w.risk_question.as_ref().map(|question| &question.risks);
        assert_eq!(asked.is_some(), is_asked, "{of_part:?}: {asked:?}");
        if is_asked {
            w.answer_risks(false);
            assert!(risks(w.project(), &Default::default()).is_empty());
        }
    }
}
