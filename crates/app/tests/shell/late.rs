//! What is typed, asked and ordered counts for what it was meant for, whatever happens in the meantime.

use std::path::Path;

use rslicer_app::printers::Chosen;
use rslicer_app::printers::spools::spools;
use rslicer_app::state::settings_list::Target;
use rslicer_app::state::workspace::{Parcel, Pending, Sent, SentObject};
use rslicer_config::{Lookup, keys};
use rslicer_device::{Activity, AfterUpload, Command as Order, JobState, PrinterStatus, UploadJob};

use super::*;

/// With a printer that is on show.
pub fn with_printer(id: &str) -> Harness<'static, App> {
    let connections = vec![pretend::config(id, "Workshop")];
    let prefs = Prefs { printer: P1S.into(), connections, ..Prefs::default() };
    let mut harness = window_with(1400.0, 1000.0, prefs);
    harness.state_mut().shell.workspace.show(Surface::Place(Place::Printers));
    harness
}

pub fn until(harness: &mut Harness<'static, App>, what: &str, is_so: impl Fn(&mut App) -> bool) {
    // The pretended printers take their time, and other tests run beside this one.
    for _ in 0..3000 {
        harness.step();
        if is_so(harness.state_mut()) {
            harness.run_steps(3);
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("it never came to this: {what}");
}

pub fn status(app: &App, id: &str) -> Option<Arc<PrinterStatus>> {
    app.shell.printers.status(id)
}

pub fn is_online(app: &App, id: &str) -> bool {
    status(app, id).is_some_and(|status| status.link == rslicer_device::Link::Online)
}

pub fn parcel(printer: &str, file: &Path, sent: Option<Sent>) -> Parcel {
    let name = file.file_name().unwrap().to_string_lossy().into_owned();
    let job =
        UploadJob { file: file.into(), remote_name: name, after: AfterUpload::Print, ..UploadJob::default() };
    Parcel {
        printer: printer.into(),
        job,
        folder: None,
        sent,
        spools: Vec::new(),
        picture: None,
        lines: None,
    }
}

/// Two objects, of which one can be skipped.
pub fn sent(name: &str) -> Sent {
    let object = |number, name: &str| SentObject { number, name: name.into(), outline: Vec::new() };
    Sent { name: name.into(), objects: vec![object(1, "Cube"), object(2, "Ball")], ..Sent::default() }
}

pub fn has(harness: &Harness<'static, App>, label: &str) -> bool {
    harness.query_all_by_label(label).next().is_some()
}

pub fn says(harness: &Harness<'static, App>, text: &str) -> bool {
    // The words of a card are the label of the card.
    let has = |words: Option<String>| words.is_some_and(|words| words.contains(text));
    harness.query_all_by(|node| has(node.value()) || has(node.label())).next().is_some()
}

/// Clicks on a button or an item of a menu.
pub fn click(harness: &mut Harness<'static, App>, label: &str) {
    let is_it = |node: &egui_kittest::kittest::AccessKitNode| {
        [Role::Button, Role::MenuItem].contains(&node.role()) && node.label().as_deref() == Some(label)
    };
    harness.query_by(is_it).unwrap_or_else(|| panic!("no button “{label}”")).click();
    harness.run_steps(4);
}

// ---- What is typed ----

/// Types 7 as the number of walls, and leaves the text field open.
fn type_walls(harness: &mut Harness<'static, App>) {
    harness.state_mut().shell.find_setting("wall loops");
    harness.run_steps(3);
    harness.get_by_role_and_label(Role::SpinButton, "Wall loops").focus();
    harness.run_steps(3);
    press(harness, Modifiers::COMMAND, Key::A);
    harness.event(egui::Event::Text("7".into()));
    harness.run_steps(2);
    assert_ne!(walls(harness), 7, "it is still being typed");
}

fn walls(harness: &mut Harness<'static, App>) -> i32 {
    workspace(harness).config().get_or_default(keys::WALL_LOOPS)
}

fn with_cube() -> Harness<'static, App> {
    let mut harness = window(1400.0, 900.0);
    workspace(&mut harness).run(Command::AddCube);
    settle(&mut harness);
    harness
}

#[test]
fn typed_values_count_before_what_is_done_next() {
    let sliced_walls = |harness: &mut Harness<'static, App>| {
        settle(harness);
        let w = workspace(harness);
        assert!(w.is_sliced(w.plate()), "it was sliced, with what counts now");
        w.result(w.plate()).unwrap().sliced.gcode.settings().unwrap().get_or_default(keys::WALL_LOOPS)
    };
    let mut harness = with_cube();
    type_walls(&mut harness);
    press(&mut harness, Modifiers::COMMAND, Key::R);
    assert_eq!(sliced_walls(&mut harness), 7, "by keyboard");

    let mut harness = with_cube();
    type_walls(&mut harness);
    harness.get_by_label("Slice plate").click();
    harness.run_steps(3);
    assert_eq!(sliced_walls(&mut harness), 7, "by a button");

    let mut harness = with_cube();
    type_walls(&mut harness);
    harness.state_mut().shell.command(Command::Slice);
    harness.run_steps(3);
    assert_eq!(sliced_walls(&mut harness), 7, "from the menu bar");
}

#[test]
fn typed_values_are_saved_and_stay_with_what_they_are_for() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("a.3mf");
    let mut harness = with_cube();
    workspace(&mut harness).save(&path);
    settle(&mut harness);
    type_walls(&mut harness);
    press(&mut harness, Modifiers::COMMAND, Key::S);
    settle(&mut harness);
    assert_eq!(walls(&mut harness), 7);
    assert!(!workspace(&mut harness).is_modified(), "it was saved with the value");

    // The next object is selected while the field is open.
    let mut harness = with_cube();
    workspace(&mut harness).run(Command::AddSphere);
    workspace(&mut harness).run(Command::Deselect);
    settle(&mut harness);
    type_walls(&mut harness);
    workspace(&mut harness).run(Command::SelectAll);
    harness.run_steps(6);
    press(&mut harness, Modifiers::NONE, Key::Enter);
    let w = workspace(&mut harness);
    assert!(w.document().objects.iter().all(|object| object.settings.get(keys::WALL_LOOPS).is_none()));
    assert_eq!(walls(&mut harness), 7, "it was typed for the print");
}

/// Laying out all of it would take more memory than there is.
#[test]
fn texts_of_any_length_can_be_looked_at() {
    let mut harness = with_cube();
    let text = "a comment that goes on ".repeat(20_000);
    workspace(&mut harness).set_setting(&Target::Print, "output.post_processing_scripts", Some(&text), None);
    harness.state_mut().shell.find_setting("post-processing scripts");
    harness.run_steps(4);
    harness
        .get_by(|node| {
            node.role() == Role::Button && node.label().is_some_and(|label| label.contains("a comment that"))
        })
        .click();
    harness.run_steps(4);
    assert!(says(&harness, "too long to edit here"));
    assert!(!has(&harness, "Apply"));
}

// ---- Questions ----

#[test]
fn questions_wait_for_each_other_and_hold_back_the_menu() {
    let folder = tempfile::tempdir().unwrap();
    let mut harness = window(1200.0, 780.0);
    workspace(&mut harness).run(Command::AddCube);
    workspace(&mut harness).save(&folder.path().join("Vase.v2.3mf"));
    settle(&mut harness);
    workspace(&mut harness).run(Command::AddSphere);
    workspace(&mut harness).run(Command::Slice);
    settle(&mut harness);
    workspace(&mut harness).run(Command::New);
    harness.run_steps(3);
    harness.state_mut().shell.wants_quit = true;
    harness.run_steps(6);
    assert!(says(&harness, "“Vase.v2” has changes"), "it is the project that would be lost, not the G-code");
    harness.state_mut().shell.command(Command::AddCylinder);
    harness.run_steps(4);
    assert_eq!(workspace(&mut harness).document().objects.len(), 2, "the menu waits for the answer");
    click(&mut harness, "Cancel");
    harness.run_steps(4);
    assert!(has(&harness, "Quit without saving"), "the second question was not lost");
    assert!(!harness.state().is_quitting());
    click(&mut harness, "Cancel");
    harness.run_steps(6);
    assert!(!harness.state_mut().shell.workspace.is_asking());
    harness.state_mut().shell.command(Command::AddCylinder);
    harness.run_steps(4);
    assert_eq!(workspace(&mut harness).document().objects.len(), 3);
}

/// Sixteen commands, one of which starts with something harmless and goes on far to the right.
// ---- Leaving ----

#[test]
fn quitting_asks_and_keeps_the_copy_until_then() {
    let folder = tempfile::tempdir().unwrap();
    let mut harness = window(1200.0, 780.0);
    workspace(&mut harness).keep_copies(&folder.path().join("unsaved"));
    workspace(&mut harness).run(Command::AddCube);
    settle(&mut harness);
    let copies = |folder: &Path| {
        let slots = std::fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().path());
        slots.filter(|slot| slot.is_dir() && std::fs::read_dir(slot).unwrap().count() > 0).count()
    };
    // The system ends the application, and nobody was asked.
    eframe::App::on_exit(harness.state_mut());
    assert_eq!(copies(&folder.path().join("unsaved")), 1, "the work of the last minute is in it");
    harness.state_mut().shell.wants_quit = true;
    harness.run_steps(6);
    assert!(has(&harness, "Quit without saving"));
    click(&mut harness, "Quit without saving");
    eframe::App::on_exit(harness.state_mut());
    assert_eq!(copies(&folder.path().join("unsaved")), 0, "the user gave it up");
}

#[test]
fn quitting_while_a_file_is_on_its_way_asks_first() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("part.gcode.3mf");
    std::fs::write(&file, vec![b'x'; 4000]).unwrap();
    let mut harness = with_printer("p1s");
    until(&mut harness, "a connection", |app| is_online(app, "p1s"));
    assert!(harness.state().shell.is_safe_to_quit());
    assert!(harness.state_mut().shell.printers.send(parcel("p1s", &file, None)));
    assert!(!harness.state().shell.is_safe_to_quit());
    harness.state_mut().shell.wants_quit = true;
    harness.run_steps(4);
    assert!(says(&harness, "A file is on its way to a printer."));
    assert!(!harness.state().is_quitting());
}

// ---- Printers ----

#[test]
fn a_print_is_not_sent_to_a_slot_that_ran_out() {
    let mut harness = with_printer("fault");
    until(&mut harness, "a connection", |app| is_online(app, "fault"));
    workspace(&mut harness).run(Command::AddCube);
    workspace(&mut harness).run(Command::Slice);
    settle(&mut harness);
    harness.state_mut().shell.workspace.show(Surface::Page(InspectorPage::Send));
    harness.run_steps(6);
    assert!(says(&harness, "The filament in slot 1 has run out."));
    let offered = |harness: &Harness<'static, App>, name: &str| {
        let has = |text: Option<String>| text.is_some_and(|text| text.contains(name));
        harness.query_all_by(|node| has(node.value()) || has(node.label())).next().is_some()
    };
    assert!(offered(&harness, "A2  PLA") && !offered(&harness, "A1  PLA"), "the other PLA takes its place");
}

#[test]
fn filament_from_the_holder_has_to_come_out_first() {
    let mut harness = with_printer("holder");
    until(&mut harness, "a connection", |app| is_online(app, "holder"));
    workspace(&mut harness).run(Command::AddCube);
    workspace(&mut harness).run(Command::Slice);
    settle(&mut harness);
    harness.state_mut().shell.workspace.show(Surface::Page(InspectorPage::Send));
    harness.run_steps(6);
    let text = "Filament from the spool holder is still in the extruder.";
    assert!(says(&harness, text) && !has(&harness, "Start print"));
    let anyway = harness.get_by_label("Print anyway");
    assert!(!anyway.accesskit_node().is_disabled(), "the user may know better");
    // One order does both, one after the other.
    click(&mut harness, "Unload and print");
    until(&mut harness, "a print", |app| status(app, "holder").unwrap().activity.is_busy());
}

#[test]
fn only_what_is_being_printed_can_be_skipped() {
    let folder = tempfile::tempdir().unwrap();
    let file = |name: &str| {
        let path = folder.path().join(name);
        std::fs::write(&path, "x").unwrap();
        path
    };
    let mut harness = with_printer("p1s");
    until(&mut harness, "a connection", |app| is_online(app, "p1s"));
    let first = sent("part.gcode.3mf");
    let print = |harness: &mut Harness<'static, App>, name: &str, sent| {
        assert!(harness.state_mut().shell.printers.send(parcel("p1s", &file(name), sent)));
    };
    print(&mut harness, "part.gcode.3mf", Some(first));
    until(&mut harness, "a print with a map", |app| app.shell.workspace.prefs.sent.contains_key("p1s"));
    let can_skip = |harness: &Harness<'static, App>| has(harness, "Skip objects…");
    harness.run_steps(3);
    assert!(can_skip(&harness));

    // A file that is only stored, under the same name. The map of the running print stays.
    let mut other = sent("part.gcode.3mf");
    other.objects[0].name = "Something else".into();
    let mut stored = parcel("p1s", &file("part.gcode.3mf"), Some(other));
    stored.job.after = AfterUpload::Nothing;
    assert!(harness.state_mut().shell.printers.send(stored));
    until(&mut harness, "the file is there", |app| !app.shell.printers.is_sending());
    assert_eq!(workspace(&mut harness).prefs.sent["p1s"].objects[0].name, "Cube");

    // The same name again, from somewhere else.
    harness.state_mut().shell.printers.command("p1s", Order::Stop);
    until(&mut harness, "the print ends", |app| !status(app, "p1s").unwrap().activity.is_busy());
    print(&mut harness, "part.gcode.3mf", None);
    until(&mut harness, "the next print", |app| status(app, "p1s").unwrap().activity.is_busy());
    harness.run_steps(3);
    assert!(!can_skip(&harness), "these are other objects");
}

#[test]
fn stopping_is_for_the_print_that_was_asked_about() {
    let folder = tempfile::tempdir().unwrap();
    let mut harness = with_printer("p1s");
    until(&mut harness, "a connection", |app| is_online(app, "p1s"));
    let print = |harness: &mut Harness<'static, App>, name: &str| {
        let file = folder.path().join(name);
        std::fs::write(&file, "x").unwrap();
        assert!(harness.state_mut().shell.printers.send(parcel("p1s", &file, None)));
        let name = name.to_owned();
        until(harness, "it prints", |app| {
            let status = status(app, "p1s").unwrap();
            status.activity.is_busy() && status.job.as_ref().is_some_and(|job| job.name == name)
        });
    };
    print(&mut harness, "first.gcode.3mf");
    click(&mut harness, "Stop…");
    assert!(has(&harness, "Stop the print"));
    // Somebody stops it at the printer and starts another.
    harness.state_mut().shell.printers.command("p1s", Order::Stop);
    until(&mut harness, "the question goes away", |app| !app.shell.workspace.is_asking());
    print(&mut harness, "second.gcode.3mf");
    assert!(!has(&harness, "Stop the print"));
    let first = Some(rslicer_device::PrintId { text: "1".into(), is_unique: true });
    harness.state_mut().shell.printers.command_on("p1s", first, Order::Stop);
    until(&mut harness, "an answer", |app| {
        app.shell.printers.wished("p1s", |order| (*order == Order::Stop).then_some(())).is_none()
    });
    assert!(status(harness.state(), "p1s").unwrap().activity.is_busy(), "the second one goes on");
}

/// In the sheet, not in the message.
fn dismiss(harness: &mut Harness<'static, App>) {
    harness.query_all_by_label("Dismiss").next().unwrap().click();
    harness.run_steps(4);
}

#[test]
fn failed_files_are_dismissed_one_by_one() {
    let mut harness = with_printer("p1s");
    until(&mut harness, "a connection", |app| is_online(app, "p1s"));
    for name in ["one.gcode.3mf", "two.gcode.3mf"] {
        let missing = parcel("p1s", &Path::new("/nowhere").join(name), None);
        assert!(harness.state_mut().shell.printers.send(missing));
    }
    let failed = |app: &mut App| -> usize {
        let jobs = app.shell.printers.jobs();
        jobs.iter().filter(|job| matches!(job.state, JobState::Failed(_))).count()
    };
    until(&mut harness, "both fail", |app| failed(app) == 2);
    for left in [1, 0] {
        dismiss(&mut harness);
        assert_eq!(failed(harness.state_mut()), left);
    }
}

#[test]
fn a_file_is_not_sent_again_for_spools_that_are_gone() {
    let mut harness = with_printer("p1s");
    until(&mut harness, "a connection", |app| is_online(app, "p1s"));
    let there = spools(&status(harness.state(), "p1s").unwrap());
    // It is there, but it cannot be read.
    let folder = tempfile::tempdir().unwrap();
    for (is_changed, name) in [(false, "one.gcode.3mf"), (true, "two.gcode.3mf")] {
        std::fs::create_dir(folder.path().join(name)).unwrap();
        let mut order = parcel("p1s", &folder.path().join(name), None);
        order.spools = vec![there[0].clone()];
        if is_changed {
            order.spools[0].filament.colors = vec![[1, 2, 3, 255]];
        }
        assert!(harness.state_mut().shell.printers.send(order));
        // Not until something says so: the message about the first file is still there when the second one fails.
        let name = name.to_owned();
        until(&mut harness, "it fails", |app| {
            let jobs = app.shell.printers.jobs();
            jobs.iter().any(|job| job.name == name && matches!(job.state, JobState::Failed(_)))
        });
        harness.run_steps(3);
        assert_eq!(has(&harness, "Try again"), !is_changed);
        assert_eq!(says(&harness, "Other spools are in the printer now"), is_changed);
        dismiss(&mut harness);
        until(&mut harness, "it is gone", |app| app.shell.printers.jobs().is_empty());
    }
}

/// The spools may have been changed while the printer could not be asked.
#[test]
fn a_file_waits_for_a_look_at_the_spools() {
    let mut harness = with_printer("p1s");
    until(&mut harness, "a connection", |app| is_online(app, "p1s"));
    let folder = tempfile::tempdir().unwrap();
    let mut order = parcel("p1s", folder.path(), None);
    order.spools = vec![spools(&status(harness.state(), "p1s").unwrap())[0].clone()];
    let printers = &mut harness.state_mut().shell.printers;
    assert!(printers.send(order));
    let is_failed = |app: &mut App| matches!(app.shell.printers.jobs()[0].state, JobState::Failed(_));
    until(&mut harness, "it fails", is_failed);
    assert!(!harness.get_by_label("Try again").accesskit_node().is_disabled());
    workspace(&mut harness).prefs.connections.clear();
    harness.run_steps(3);
    let printers = &mut harness.state_mut().shell.printers;
    let job = printers.jobs().remove(0);
    assert_eq!(printers.spools_for(&job), Chosen::Unknown);
    printers.retry(job.id);
    assert!(is_failed(harness.state_mut()), "it was not sent");
}

#[test]
fn a_paused_print_is_not_run_into() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("part.gcode.3mf");
    std::fs::write(&file, "x").unwrap();
    let mut harness = with_printer("p1s");
    until(&mut harness, "a connection", |app| is_online(app, "p1s"));
    harness.get_by_label("Move").click();
    harness.run_steps(20);
    assert!(!harness.get_by_label("Home").accesskit_node().is_disabled());
    assert!(harness.state_mut().shell.printers.send(parcel("p1s", &file, None)));
    until(&mut harness, "it prints", |app| status(app, "p1s").unwrap().activity == Activity::Printing);
    harness.state_mut().shell.printers.command("p1s", Order::Pause);
    until(&mut harness, "it pauses", |app| status(app, "p1s").unwrap().activity == Activity::Paused);
    assert!(harness.get_by_label("Home").accesskit_node().is_disabled());
    assert!(says(&harness, "the print is on the bed"));
    harness.state_mut().shell.printers.command("p1s", Order::Stop);
    until(&mut harness, "it stops", |app| status(app, "p1s").unwrap().activity == Activity::Failed);
    click(&mut harness, "Home");
    assert!(has(&harness, "Is the bed clear?"), "what was printed so far is still there");
}

#[test]
fn another_nozzle_in_the_printer_is_noticed() {
    for (id, is_other) in [("p1s", false), ("p1s-nozzle", true)] {
        let mut harness = with_printer(id);
        workspace(&mut harness).run(Command::AddCube);
        workspace(&mut harness).run(Command::Slice);
        settle(&mut harness);
        harness.state_mut().shell.workspace.show(Surface::Page(InspectorPage::Send));
        until(&mut harness, "a connection", |app| is_online(app, id));
        assert_eq!(says(&harness, "There is a 0.6 mm nozzle in the printer."), is_other);
        assert_eq!(says(&harness, "This was sliced for 0.4 mm."), is_other);
        assert_eq!((has(&harness, "Start print"), has(&harness, "Print anyway")), (!is_other, is_other));
    }
}

#[test]
fn a_stored_code_does_not_go_to_another_address() {
    let mut harness = with_printer("p1s");
    // A host that does not prove who it is.
    workspace(&mut harness).prefs.connections[0].trust.pins.clear();
    harness.run_steps(3);
    wait_for(&mut harness, "Change or remove this printer");
    click(&mut harness, "Change or remove this printer");
    harness.get_by_label("Change the connection…").click();
    harness.run_steps(4);
    let save = |harness: &Harness<'static, App>| !harness.get_by_label("Save").accesskit_node().is_disabled();
    assert!(!save(&harness), "nothing has changed yet");
    fill(&mut harness, "Name", " 2");
    assert!(save(&harness), "nothing has to be entered again");
    harness.get_by_role_and_label(Role::TextInput, "Address").focus();
    harness.run_steps(2);
    press(&mut harness, Modifiers::COMMAND, Key::A);
    harness.event(egui::Event::Text("elsewhere.example".into()));
    harness.run_steps(4);
    assert!(says(&harness, "not sent to the new one"));
    assert!(!save(&harness), "the code is missing");
    fill(&mut harness, "Access code", pretend::ACCESS_CODE);
    assert!(save(&harness));
}

#[test]
fn messages_without_room_are_counted_and_can_all_go() {
    let mut harness = with_cube();
    for n in 0..5 {
        workspace(&mut harness).fail(format!("File {n} could not be read."));
    }
    harness.run_steps(4);
    assert!(says(&harness, "2 more messages"));
    assert!(!says(&harness, "File 1") && says(&harness, "File 4"));
    click(&mut harness, "Dismiss all");
    assert!(!says(&harness, "File 4") && !says(&harness, "File 0"));
}

#[test]
fn questions_about_nothing_answer_themselves() {
    let mut harness = window(1200.0, 780.0);
    workspace(&mut harness).run(Command::AddCube);
    workspace(&mut harness).run(Command::New);
    workspace(&mut harness).proceed(&Pending::New);
    harness.run_steps(6);
    assert!(!harness.state_mut().shell.workspace.is_asking(), "the work that it asked about is gone");
}

// ---- Keyboard ----

#[test]
fn every_stop_of_the_keyboard_says_what_it_is() {
    let mut harness = with_cube();
    let mut unnamed = Vec::new();
    for sheet in [None, Some(Sheet::Preferences), Some(Sheet::Library(LibraryTab::Printers))] {
        if let Some(sheet) = sheet {
            workspace(&mut harness).show(Surface::Sheet(sheet));
        }
        harness.run_steps(4);
        for stop in 0..60 {
            press(&mut harness, Modifiers::NONE, Key::Tab);
            let Some(id) = harness.ctx.memory(|m| m.focused()) else { continue };
            let nodes: Vec<_> = harness.root().children_recursive().collect();
            let node = nodes.iter().find(|n| n.accesskit_node().is_focused());
            let is_named = node.is_some_and(|node| {
                let node = node.accesskit_node();
                node.role() != Role::Unknown && node.label().is_some_and(|label| !label.trim().is_empty())
            });
            if !is_named {
                unnamed.push((sheet, stop, id, harness.ctx.read_response(id).map(|r| r.rect)));
            }
        }
    }
    assert!(unnamed.is_empty(), "{unnamed:#?}");
}

#[test]
fn a_sheet_takes_the_focus_and_gives_it_back() {
    let mut harness = with_cube();
    let focused = |harness: &Harness<'static, App>| harness.ctx.memory(|m| m.focused());
    let slice = harness.get_by_label("Slice plate");
    slice.focus();
    harness.run_steps(3);
    let before = focused(&harness).unwrap();
    press(&mut harness, Modifiers::COMMAND, Key::Comma);
    harness.run_steps(3);
    assert!(harness.get_by_role_and_label(Role::Button, "Close").accesskit_node().is_focused());
    press(&mut harness, Modifiers::NONE, Key::Tab);
    let inside =
        |harness: &Harness<'static, App>| harness.ctx.read_response(focused(harness).unwrap()).unwrap().rect;
    let sheet = harness.get_by_role_and_label(Role::Dialog, "Preferences").rect();
    assert!(sheet.contains_rect(inside(&harness)), "the next stop is in the sheet");
    click(&mut harness, "Close");
    assert_eq!(focused(&harness), Some(before));
}

// ---- Layers ----

#[test]
fn layers_of_objects_printed_in_turn_can_all_be_reached() {
    let mut harness = with_cube();
    let w = workspace(&mut harness);
    w.run(Command::AddCylinder);
    w.set_setting(&Target::Print, "sequence.mode", Some("by_object"), None);
    let pause = rslicer_config::CustomGcodeItem { print_z: 10.0, ..Default::default() };
    w.add_layer_event(pause);
    w.run(Command::Arrange);
    settle(&mut harness);
    workspace(&mut harness).run(Command::Slice);
    settle(&mut harness);
    let w = workspace(&mut harness);
    let result = w.result(w.plate()).expect("it can be sliced");
    let tops: Vec<f32> = result.sliced.toolpath.layers().iter().map(|layer| layer.z).collect();
    let second =
        1 + tops.windows(2).position(|pair| pair[1] < pair[0]).expect("the second starts at the plate");
    assert!(w.problems(w.plate()).any(|p| p.text.contains("left out")), "the pause does nothing");

    // A click on the scale puts the top handle there: one in the lower half is in the first object.
    let handle = harness.get_by_role_and_label(Role::Slider, "Top layer").rect().center();
    let bottom = harness.get_by_role_and_label(Role::Slider, "Bottom layer").rect().center();
    let mut reached = Vec::new();
    for part in [0.25, 0.75] {
        harness.state_mut().shell.workspace.show_layers([0, tops.len() - 1]);
        harness.run_steps(2);
        let at = egui::pos2(handle.x, bottom.y + (handle.y - bottom.y) * part);
        harness.drag_at(egui::pos2(handle.x, handle.y));
        harness.run_steps(2);
        harness.hover_at(at);
        harness.run_steps(2);
        harness.drop_at(at);
        harness.run_steps(2);
        reached.push(harness.state_mut().shell.workspace.layer_range()[1]);
    }
    assert!(reached[0] + 5 < second && reached[1] > second + 5, "{reached:?} of {}, {second}", tops.len());
    assert!(!has(&harness, "Pause"), "there is no mark where nothing happens");
}

#[test]
fn quitting_waits_for_the_user_even_if_the_file_never_arrived() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("part.gcode.3mf");
    std::fs::write(&file, vec![b'x'; 4000]).unwrap();
    // It is printing already, so it refuses.
    let mut harness = with_printer("busy");
    until(&mut harness, "a connection", |app| is_online(app, "busy"));
    assert!(harness.state_mut().shell.printers.send(parcel("busy", &file, None)));
    harness.state_mut().shell.wants_quit = true;
    until(&mut harness, "the end of the job", |app| app.shell.is_safe_to_quit());
    harness.run_steps(6);
    assert!(!harness.state().is_quitting(), "nobody said yes");
    assert!(!harness.state().shell.workspace.is_asking());
    assert!(says(&harness, "part") && says(&harness, "stays open"));
    // Now there is nothing to lose, so it goes.
    harness.state_mut().shell.wants_quit = true;
    harness.run_steps(3);
    assert!(harness.state().is_quitting());
}

#[test]
fn work_can_be_saved_when_leaving() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("lamp.3mf");
    let mut harness = window(1200.0, 780.0);
    workspace(&mut harness).run(Command::AddCube);
    workspace(&mut harness).save(&path);
    settle(&mut harness);
    let written = || std::fs::metadata(&path).unwrap().modified().unwrap();
    // Into the file that it is from.
    for (question, save) in
        [("Start a new project?", "Save and start new"), ("Quit without saving?", "Save and quit")]
    {
        let before = written();
        workspace(&mut harness).run(Command::AddCube);
        std::thread::sleep(Duration::from_millis(20));
        if question.starts_with("Start") {
            workspace(&mut harness).run(Command::New);
        } else {
            harness.state_mut().shell.wants_quit = true;
        }
        harness.run_steps(4);
        assert!(says(&harness, question));
        click(&mut harness, save);
        settle(&mut harness);
        assert!(written() > before && !harness.state().shell.workspace.is_asking(), "{question}");
        if question.starts_with("Start") {
            assert!(workspace(&mut harness).document().objects.is_empty());
            workspace(&mut harness).open(&path, None);
            settle(&mut harness);
            assert_eq!(workspace(&mut harness).document().objects.len(), 2);
        }
    }
    assert!(harness.state().is_quitting());
}

#[test]
fn a_question_outlives_a_save_that_failed() {
    let folder = tempfile::tempdir().unwrap();
    let mut harness = window(1200.0, 780.0);
    let w = workspace(&mut harness);
    w.run(Command::AddCube);
    w.file = Some(folder.path().join("no/such/folder.3mf"));
    harness.state_mut().shell.wants_quit = true;
    harness.run_steps(4);
    click(&mut harness, "Save and quit");
    settle(&mut harness);
    assert!(says(&harness, "Quit without saving?") && !harness.state().is_quitting());
    click(&mut harness, "Cancel");
    assert!(says(&harness, "folder.3mf") && !harness.state().shell.workspace.is_asking());
}

// ---- Models in the wrong unit ----

#[test]
fn a_model_far_too_tall_is_shown_and_takes_a_size() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("rod.stl");
    let mesh = rslicer_mesh::shapes::cuboid(10.0, 10.0, 1e7);
    rslicer_formats::write_stl(&mesh, std::fs::File::create(&path).unwrap()).unwrap();
    let mut harness = window(1400.0, 900.0);
    workspace(&mut harness).open(&path, None);
    settle(&mut harness);
    let is_too_tall = |harness: &mut Harness<'static, App>| {
        let w = workspace(harness);
        w.problems(w.plate()).any(|problem| problem.text.contains("far taller than this printer"))
    };
    assert!(is_too_tall(&mut harness));
    workspace(&mut harness).run(Command::SelectAll);
    workspace(&mut harness).run(Command::Scale);
    harness.run_steps(4);
    harness.get_by_role_and_label(Role::Button, "Keep proportions").click();
    harness.run_steps(4);
    harness.get_by_role_and_label(Role::SpinButton, "Z").focus();
    harness.run_steps(3);
    press(&mut harness, Modifiers::COMMAND, Key::A);
    harness.event(egui::Event::Text("20".into()));
    press(&mut harness, Modifiers::NONE, Key::Enter);
    harness.run_steps(8);
    settle(&mut harness);
    // Other fields for the same thing, such as the percentage, must not take it back.
    let bounds = workspace(&mut harness).selection_bounds();
    assert!(
        (bounds.max.z - 20.0).abs() < 0.01 && (bounds.max.x - bounds.min.x - 10.0).abs() < 0.01,
        "{bounds:?}"
    );
    assert!(!is_too_tall(&mut harness));
}
