//! Files of strangers: nothing in them runs, heats or moves without having been on the screen.

use std::path::Path;

use rslicer_app::state::catalog::Scope;
use rslicer_app::state::settings_list::Target;
use rslicer_app::state::workspace::Offered;
use rslicer_config::{Lookup, keys};

use super::late::{click, has, is_online, says, until, with_printer};
use super::*;

const RUN: &str = "Run once";
const USUAL: &str = "Use the preset’s values";

/// Asks to export a plate with these commands.
fn ask(harness: &mut Harness<'static, App>, commands: &[String], path: &Path) {
    let w = workspace(harness);
    w.set_setting(&Target::Print, "output.post_processing_scripts", Some(&commands.join(";")), None);
    w.run(Command::Slice);
    settle(harness);
    let finished = workspace(harness).finished().unwrap();
    workspace(harness).export_gcode(finished, path);
}

fn harmless(count: usize) -> Vec<String> {
    (0..count).map(|n| format!("/usr/bin/true {n}")).collect()
}

fn click_at(harness: &mut Harness<'static, App>, pos: egui::Pos2) {
    harness.event(egui::Event::PointerMoved(pos));
    for pressed in [true, false] {
        let modifiers = Modifiers::NONE;
        harness.event(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        });
        harness.step();
    }
}

#[test]
fn commands_run_only_if_all_of_them_are_on_the_screen() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("out.gcode");
    let mut harness = window(1200.0, 780.0);
    workspace(&mut harness).run(Command::AddCube);
    // Neither many commands nor a long one.
    let long = vec![format!("/usr/bin/true{}", " and-on".repeat(200))];
    let wide = vec![format!("/usr/bin/true{}", " W".repeat(900))];
    for commands in [harmless(40), long, wide] {
        ask(&mut harness, &commands, &path);
        harness.run_steps(8);
        assert!(!has(&harness, RUN) && has(&harness, "Export without running"), "{}", commands[0]);
        assert!(says(&harness, "more than fits on the screen"));
        click(&mut harness, "Cancel");
    }
    // The next question shows its first line, whatever the last one looked like.
    let mut commands = harmless(6);
    commands[0] = format!("/usr/bin/true the-first{} the-end-of-the-line", " and-on".repeat(40));
    ask(&mut harness, &commands, &path);
    harness.run_steps(8);
    let right = harness.get_by_label("Export without running").rect().right();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(1200.0, 780.0));
    for word in ["the-end-of-the-line", "true 1", "true 5"] {
        let line = harness.get_by(|node| node.value().is_some_and(|text| text.contains(word))).rect();
        assert!(screen.contains_rect(line) && line.right() <= right + 1.0, "{word}: {line}");
    }
    assert!(!path.exists());
    click(&mut harness, RUN);
    settle(&mut harness);
    assert!(path.exists());
}

#[test]
fn haste_runs_no_commands() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("out.gcode");
    let proof = folder.path().join("ran");
    let mut harness = window(1200.0, 780.0);
    workspace(&mut harness).run(Command::AddCube);
    let with = |last: &str| [harmless(2), vec![format!("{last} {}", proof.display())]].concat();
    ask(&mut harness, &with("/usr/bin/true "), &path);
    harness.run_steps(8);
    let run = harness.get_by_label(RUN).rect().center();
    click_at(&mut harness, run);
    settle(&mut harness);
    assert!(path.exists(), "it is where it was clicked");
    // Somebody goes on clicking there when the next question comes, with as many commands and so in the same place.
    ask(&mut harness, &with("/usr/bin/touch"), &path);
    for _ in 0..6 {
        click_at(&mut harness, run);
    }
    harness.run_steps(40);
    assert!(has(&harness, RUN), "it still waits for an answer");
    assert_eq!(harness.get_by_label(RUN).rect().center(), run);
    // Enter means no.
    for _ in 0..6 {
        press(&mut harness, Modifiers::NONE, Key::Enter);
    }
    settle(&mut harness);
    assert!(!has(&harness, RUN) && !proof.exists());
}

/// Saves a cube with these settings, as somebody else with presets of their own.
fn project(path: &Path, change: impl Fn(&mut Workspace)) {
    let prefs = Prefs { printer: X1C.into(), ..Prefs::default() };
    let mut w = Workspace::new(Shelf::temporary(rslicer_library::official()).unwrap(), prefs, || {});
    w.run(Command::AddCube);
    change(&mut w);
    w.save(path);
    while !w.is_idle() {
        w.tick();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(path.exists());
}

#[test]
fn a_project_that_could_damage_the_printer_says_so_once() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("lamp.3mf");
    project(&path, |w| {
        w.set_setting(&Target::Filament(0), "temperature.nozzle", Some("320"), None);
        w.set_setting(&Target::Filament(0), "gcode.filament_start", Some("M104 S400"), None);
        w.set_setting(&Target::Printer, "bed.z_offset", Some("-2"), None);
        w.set_setting(&Target::Printer, "limits.max_acceleration.x", Some("90000"), None);
        w.set_setting(&Target::Print, "wall.loops", Some("5"), None);
    });
    let mut harness = window(1200.0, 780.0);
    workspace(&mut harness).open(&path, None);
    settle(&mut harness);
    assert!(harness.state().shell.workspace.is_asking());
    for text in ["320 °C instead of 220 °C", "M104 S400", "−2 mm instead of 0", "90000"] {
        assert!(says(&harness, text), "{text}");
    }
    assert!(!says(&harness, "Wall loops:"), "ordinary changes are nobody's concern");
    // A click beside it and Escape decide nothing.
    click_at(&mut harness, egui::pos2(20.0, 400.0));
    press(&mut harness, Modifiers::NONE, Key::Escape);
    assert!(has(&harness, USUAL));
    click(&mut harness, USUAL);
    let values = |w: &Workspace| {
        let config = w.config();
        let heat = config.get_or_default(keys::TEMPERATURE_NOZZLE)[0];
        (heat, config.get_or_default(keys::BED_Z_OFFSET), config.get_or_default(keys::WALL_LOOPS))
    };
    assert_eq!(values(workspace(&mut harness)), (220, 0.0, 5));
    workspace(&mut harness).run(Command::Undo);
    assert_eq!(values(workspace(&mut harness)), (320, -2.0, 5), "it is one step");
    workspace(&mut harness).run(Command::Redo);
    // Once they are kept, they are known.
    let mut harness = window(1200.0, 780.0);
    for is_first in [true, false] {
        workspace(&mut harness).open(&path, None);
        settle(&mut harness);
        assert_eq!(has(&harness, USUAL), is_first);
        if is_first {
            click(&mut harness, "Keep them");
            assert_eq!(values(workspace(&mut harness)), (320, -2.0, 5));
        }
    }
}

#[test]
fn long_lists_say_what_they_leave_out() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("lamp.3mf");
    project(&path, |w| {
        let gcode: String = (0..12).map(|i| format!("G1 X{i}\n")).collect();
        w.set_setting(
            &Target::Filament(0),
            "gcode.filament_end",
            Some(&format!("M117 Thank you\n{gcode}")),
            None,
        );
        for axis in ["x", "y", "z", "e"] {
            w.set_setting(&Target::Printer, &format!("limits.max_acceleration.{axis}"), Some("90000"), None);
            w.set_setting(&Target::Printer, &format!("limits.max_speed.{axis}"), Some("9000"), None);
        }
    });
    let mut harness = window(1200.0, 1100.0);
    workspace(&mut harness).open(&path, None);
    settle(&mut harness);
    assert!(says(&harness, "+ G1 X0") && !says(&harness, "+ M117 Thank you"), "what moves comes first");
    assert!(says(&harness, "Speeds and limits: 8 values"));
    let more = harness.query_all_by(|node| node.label().is_some_and(|label| label.starts_with("Show all ")));
    let label = more.last().unwrap().accesskit_node().label().unwrap();
    click(&mut harness, &label);
    harness.run_steps(4);
    assert!(says(&harness, "+ M117 Thank you") && says(&harness, "+ G1 X11"));
    // It scrolls there, as the user would.
    harness.get_by_label("Show 4 more").scroll_to_me();
    harness.run_steps(4);
    click(&mut harness, "Show 4 more");
    harness.run_steps(4);
    let speeds = harness.query_all_by(|node| node.value().is_some_and(|text| text.contains(": 9000 mm/s")));
    assert_eq!(speeds.count(), 4);
}

#[test]
fn a_strange_printer_is_swapped_for_that_of_the_user() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("lamp.3mf");
    project(&path, |w| {
        w.set_setting(&Target::Printer, "bed.z_offset", Some("-2"), None);
        w.save_preset(Scope::Printer, 0, Some(("Mine", Offered::Model)));
        let mine = w.key(Scope::Printer, 0).cloned().unwrap();
        w.detach_preset(Kind::Printer, &mine);
        assert_eq!(w.printer_name(), "Mine");
    });
    let mut harness = window(1200.0, 780.0);
    workspace(&mut harness).open(&path, None);
    settle(&mut harness);
    assert!(says(&harness, "is not known here") && !has(&harness, USUAL));
    // Enter is safe.
    press(&mut harness, Modifiers::NONE, Key::Enter);
    settle(&mut harness);
    let w = workspace(&mut harness);
    assert_eq!(w.key(Scope::Printer, 0), Some(&key(X1C)));
    assert_eq!(w.config().get_or_default(keys::BED_Z_OFFSET), 0.0);
    assert!(!harness.state().shell.workspace.is_asking());
}

#[test]
fn ordinary_projects_open_without_a_question() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("lamp.3mf");
    project(&path, |w| {
        w.set_setting(&Target::Filament(0), "temperature.nozzle", Some("235"), None);
        w.set_setting(&Target::Filament(0), "temperature.bed.textured_pei", Some("65"), None);
        w.set_setting(&Target::Printer, "bed.z_offset", Some("-0.05"), None);
        w.set_setting(&Target::Print, "speed.outer_wall", Some("300"), None);
        w.set_setting(&Target::Print, "layer.height", Some("0.24"), None);
    });
    let mut harness = window(1200.0, 780.0);
    workspace(&mut harness).open(&path, None);
    settle(&mut harness);
    assert_eq!(workspace(&mut harness).config().get_or_default(keys::BED_Z_OFFSET), -0.05);
    assert!(!harness.state().shell.workspace.is_asking());
}

#[test]
fn what_only_a_plate_has_is_on_the_screen() {
    let mut harness = window(1400.0, 900.0);
    let w = workspace(&mut harness);
    w.run(Command::AddCube);
    let (plate, object) = (w.plate(), w.document().objects[0].id);
    w.edit("Change", None, |document| {
        let plate = document.plates.get_mut(plate).unwrap();
        for (name, value) in [("temperature.nozzle", "300"), ("bed.z_offset", "-0.1"), ("fan.max_speed", "0")]
        {
            let id = rslicer_config::OptionId::from_name(name).unwrap();
            plate.settings.set_text(id, value).unwrap();
        }
        document.object_mut(object).unwrap().settings.set(keys::WALL_LOOPS, 9);
    });
    w.run(Command::Deselect);
    settle(&mut harness);
    let seen = ["Nozzle temperature: 300 °C", "Z offset: −0.10 mm"];
    for text in seen {
        assert!(says(&harness, text), "{text}");
    }
    assert!(says(&harness, "has 1 setting of its own"));
    harness.get_by_label("Show").click();
    harness.run_steps(4);
    assert!(says(&harness, "“Cube”: Wall loops: 9"));
    click(&mut harness, "Close");
    workspace(&mut harness).run(Command::Slice);
    settle(&mut harness);
    let w = workspace(&mut harness);
    assert!(w.is_sliced(plate), "{:?} {:?}", w.notes, w.problems(plate).collect::<Vec<_>>());
    harness.state_mut().shell.workspace.show(Surface::Page(InspectorPage::Send));
    harness.run_steps(4);
    for text in seen {
        assert!(says(&harness, text), "{text} before sending");
    }
    harness.state_mut().shell.workspace.escape();
    harness.run_steps(4);
    harness.query_all_by_label("Use the setting of the print").next().unwrap().click();
    harness.run_steps(4);
    let w = workspace(&mut harness);
    assert_eq!(w.document().plate(plate).unwrap().settings.len(), 2);
}

/// Draws a cube after a change with its rows open, and returns how long a frame takes.
fn crowded(change: impl FnOnce(&mut rslicer_model::Object)) -> Duration {
    let mut harness = window(1400.0, 900.0);
    let w = workspace(&mut harness);
    w.run(Command::AddCube);
    let object = w.document().objects[0].id;
    w.edit("Change", None, |document| change(document.object_mut(object).unwrap()));
    harness.run_steps(4);
    harness.get_by_role_and_label(Role::TreeItem, "Cube").focus();
    press(&mut harness, Modifiers::NONE, Key::ArrowRight);
    harness.run_steps(4);
    let rows = harness.query_all_by_role(Role::TreeItem).count();
    assert!((10..80).contains(&rows), "{rows} rows");
    let start = std::time::Instant::now();
    harness.run_steps(20);
    start.elapsed() / 20
}

#[test]
#[cfg_attr(target_os = "linux", ignore = "CI has no graphics card, and draws 90,000 cubes for minutes")]
fn only_rows_in_view_are_drawn() {
    let ranges = crowded(|object| {
        let mut settings = rslicer_config::DynamicConfig::new();
        settings.set(keys::LAYER_HEIGHT, 0.1);
        let range = |i: u32| rslicer_model::HeightRange {
            from: f64::from(i) * 1e-4,
            to: f64::from(i + 1) * 1e-4,
            settings: settings.clone(),
        };
        object.height_ranges = (0..200_000).map(range).collect();
    });
    let parts = crowded(|object| {
        let mesh = object.parts[0].mesh.clone();
        for i in 0..90_000 {
            let mut part = rslicer_model::Part::new(format!("Part {i}"), mesh.clone());
            part.id = rslicer_model::PartId(1000 + i);
            object.parts.push(part);
        }
    });
    println!("{ranges:?} and {parts:?} for a frame");
    assert!(ranges.max(parts) < Duration::from_millis(100));
}

#[test]
fn many_filaments_leave_room_for_the_settings() {
    let mut harness = window(1200.0, 780.0);
    for _ in 0..40 {
        workspace(&mut harness).add_filament();
    }
    harness.run_steps(4);
    let search = harness.get_by_label("Find a setting").rect();
    assert!(search.bottom() < 700.0, "{search}");
}

#[test]
fn a_double_click_deletes_only_one_copy() {
    let data = tempfile::tempdir().unwrap();
    for name in ["a", "b", "c"] {
        let folder = data.path().join("unsaved").join(name);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("project.3mf"), "x").unwrap();
    }
    let mut harness = window(1200.0, 780.0);
    workspace(&mut harness).keep_copies(data.path());
    harness.run_steps(6);
    // The dialog is centered, so the next row comes only halfway up: under the lower edge.
    let button = harness.query_all_by_label("Delete").next().unwrap().rect();
    let pos = button.center_bottom() - vec2(0.0, 2.0);
    let modifiers = Modifiers::NONE;
    harness.event(egui::Event::PointerMoved(pos));
    harness.step();
    for pressed in [true, false, true, false] {
        harness.event(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        });
        harness.step();
    }
    harness.run_steps(4);
    assert_eq!(workspace(&mut harness).session.found.len(), 2);
}

/// Opens a file for printers with these commands, with the print sheet beside it.
fn ready_made(commands: &str, folder: &Path) -> Harness<'static, App> {
    use rslicer_formats::threemf::{Export, SliceInfo, SlicedPlate};
    let path = folder.join("lamp.gcode.3mf");
    let document = rslicer_model::Document::default();
    let mut export = Export::new(&document, None);
    let text = format!("G28\nG1 X100 Y100 Z0.2\nM83\nG1 X120 E1\n{commands}\n");
    export.sliced.push(SlicedPlate {
        info: SliceInfo { plate: 1, ..SliceInfo::default() },
        gcode: Box::new(std::io::Cursor::new(text.into_bytes())),
        layout: None,
    });
    export.is_only_gcode = true;
    export.save(&path).unwrap();
    let mut harness = with_printer("p1s");
    until(&mut harness, "a connection", |app| is_online(app, "p1s"));
    workspace(&mut harness).open(&path, None);
    settle(&mut harness);
    harness.state_mut().shell.workspace.show(Surface::Page(InspectorPage::Send));
    wait_for(&mut harness, "Send without printing");
    settle(&mut harness);
    harness.run_steps(4);
    harness
}

#[test]
fn a_file_from_elsewhere_is_looked_through_before_it_is_sent() {
    let folder = tempfile::tempdir().unwrap();
    let is_off = |harness: &Harness<'static, App>, label: &str| {
        harness.get_by_label(label).accesskit_node().is_disabled()
    };
    let not_here = "This file was not sliced here, so it cannot be checked completely.";
    let mut harness = ready_made("M302 P1", folder.path());
    assert!(says(&harness, not_here) && !says(&harness, "can harm the printer"));
    assert!(says(&harness, "extrusion with a cold nozzle (M302, line 5)"));
    assert!(!is_off(&harness, "Send without printing") && !has(&harness, "Print anyway"));

    let mut harness_bad = ready_made("M104 S400\nG1 X240\nG1 Z-9", folder.path());
    assert!(says(&harness_bad, not_here) && says(&harness_bad, "can harm the printer"));
    assert!(says(&harness_bad, "400 °C") && says(&harness_bad, "9.0 mm below"));
    let jobs = |harness: &Harness<'static, App>| harness.state().shell.printers.jobs().len();
    for label in ["Print anyway", "Send without printing"] {
        assert!(is_off(&harness_bad, label), "{label}");
        harness_bad.get_by_label(label).click();
        harness_bad.run_steps(4);
        assert_eq!(jobs(&harness_bad), 0);
    }
    harness_bad.get_by_role_and_label(Role::Switch, "Send it anyway").click();
    harness_bad.run_steps(4);
    assert!(!is_off(&harness_bad, "Send without printing"));
    // For a smaller printer there is more to say yes to.
    workspace(&mut harness_bad).prefs.connections[0].model = "N1".into();
    harness_bad.run_steps(2);
    // It connects anew, and only then the file is looked through again.
    wait_for(&mut harness_bad, "Send it anyway");
    harness_bad.run_steps(4);
    assert!(is_off(&harness_bad, "Send without printing"));
    harness_bad.get_by_role_and_label(Role::Switch, "Send it anyway").click();
    harness_bad.run_steps(4);
    click(&mut harness_bad, "Send without printing");
    assert_eq!(jobs(&harness_bad), 1);

    // What is sliced here needs none of this.
    workspace(&mut harness).close_view();
    workspace(&mut harness).run(Command::AddCube);
    workspace(&mut harness).run(Command::Slice);
    settle(&mut harness);
    harness.run_steps(4);
    assert!(has(&harness, "Start print") && !says(&harness, "not sliced here"));
}
