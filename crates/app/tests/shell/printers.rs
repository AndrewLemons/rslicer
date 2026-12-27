//! Printers as a place of their own: found, connected and looked after, with and without a mouse.

use rslicer_app::state::printer;
use rslicer_device::{Activity, Command as Order, HostKind, PrinterConfig, PrinterStatus};

use super::late::{click, has, is_online, parcel, says, sent, status, until, with_printer};
use super::*;

/// Goes through the controls with the Tab key, and presses Enter on the one with this name.
fn tab_to(harness: &mut Harness<'static, App>, label: &str) {
    // As many as there can be in a window full of settings.
    for _ in 0..400 {
        let is_there = harness
            .query_all_by(|node| node.is_focused() && node.label().as_deref() == Some(label))
            .next()
            .is_some();
        if is_there {
            return press(harness, Modifiers::NONE, Key::Enter);
        }
        press(harness, Modifiers::NONE, Key::Tab);
    }
    panic!("Tab does not reach “{label}”");
}

#[test]
fn a_printer_is_added_and_printed_on_without_a_mouse() {
    let mut harness = window(1400.0, 1000.0);
    press(&mut harness, Modifiers::COMMAND, Key::Num3);
    tab_to(&mut harness, "Add a printer");
    wait_for(&mut harness, "Workshop P1S");
    tab_to(&mut harness, "Workshop P1S");
    // The code is all that is asked, so the cursor is in its field already.
    harness.event(egui::Event::Text(pretend::ACCESS_CODE.into()));
    harness.run_steps(3);
    press(&mut harness, Modifiers::NONE, Key::Enter);
    wait_for(&mut harness, "Yes, connect");
    tab_to(&mut harness, "Yes, connect");
    wait_for(&mut harness, "Spools");
    let id = workspace(&mut harness).prefs.connections[0].id.clone();
    until(&mut harness, "a connection", |app| is_online(app, &id));

    press(&mut harness, Modifiers::COMMAND, Key::Num1);
    workspace(&mut harness).run(Command::AddCube);
    press(&mut harness, Modifiers::COMMAND, Key::Num2);
    settle(&mut harness);
    tab_to(&mut harness, "Print");
    tab_to(&mut harness, "Start print");
    until(&mut harness, "a print", |app| {
        app.shell.printers.status(&id).is_some_and(|status| status.activity.is_busy())
    });
}

/// Somebody opens the app only to look after a printer. There is no model, and there is no mouse.
#[test]
fn a_printer_is_looked_after_without_a_project() {
    let connections = vec![pretend::config("p1s", "Workshop")];
    let prefs = Prefs { printer: P1S.into(), connections, ..Prefs::default() };
    let mut harness = window_with(1400.0, 1000.0, prefs);
    let reports = |harness: &mut Harness<'static, App>, what: &str, is_so: fn(&PrinterStatus) -> bool| {
        until(harness, what, |app| status(app, "p1s").is_some_and(|status| is_so(&status)));
        // Buttons that turn into other ones do not take a press at once.
        harness.run_steps(40);
    };
    harness.run_steps(6);
    assert!(workspace(&mut harness).document().objects.is_empty());

    // How is it?
    press(&mut harness, Modifiers::COMMAND, Key::Num3);
    until(&mut harness, "a connection", |app| is_online(app, "p1s"));
    assert!(says(&harness, "Ready"));
    assert!(has(&harness, "Print a file…"), "a printer that is free offers something");

    // Filament goes in and comes out.
    tab_to(&mut harness, "Load filament");
    harness.run_steps(4);
    tab_to(&mut harness, "A2 · PLA");
    reports(&mut harness, "loaded", |now| now.active_slot.is_some_and(|slot| slot.slot == 1));
    tab_to(&mut harness, "Unload");
    reports(&mut harness, "unloaded", |now| now.active_slot.is_none());

    tab_to(&mut harness, "Move");
    harness.run_steps(20);
    tab_to(&mut harness, "Move 10 mm right");
    reports(&mut harness, "moved", |now| now.position.is_some_and(|[x, ..]| x == 10.0));

    // The nozzle goes down to the bed for this, so that is asked about.
    tab_to(&mut harness, "Maintenance");
    harness.run_steps(20);
    tab_to(&mut harness, "Level the bed: Start");
    harness.run_steps(80);
    assert!(has(&harness, "Is the bed clear?"));
    assert_ne!(status(harness.state(), "p1s").unwrap().position, Some([0.0; 3]), "not before the answer");
    tab_to(&mut harness, "It is clear");
    reports(&mut harness, "leveled", |now| now.position == Some([0.0; 3]));

    tab_to(&mut harness, "PLA 220 / 55 °C");
    reports(&mut harness, "heating", |now| now.nozzles[0].target > 180.0 && now.bed.unwrap().target > 30.0);
    tab_to(&mut harness, "Cool down");
    reports(&mut harness, "cooling", |now| now.nozzles[0].target == 0.0 && now.bed.unwrap().target == 0.0);

    tab_to(&mut harness, "Connection");
    harness.run_steps(20);
    assert!(says(&harness, "p1s.example") && has(&harness, "Connect again"));
    assert_eq!(unnamed(&harness), Vec::<String>::new());

    // Later, during a print.
    press(&mut harness, Modifiers::COMMAND, Key::Num1);
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("part.gcode.3mf");
    std::fs::write(&file, "x").unwrap();
    let order = parcel("p1s", &file, Some(sent("part.gcode.3mf")));
    assert!(harness.state_mut().shell.printers.send(order));
    reports(&mut harness, "a print", |now| now.activity == Activity::Printing);
    press(&mut harness, Modifiers::COMMAND, Key::Num3);
    harness.run_steps(40);
    // No layer is done yet.
    assert!(says(&harness, "part") && says(&harness, "Getting ready"));
    tab_to(&mut harness, "Pause");
    reports(&mut harness, "a pause", |now| now.activity == Activity::Paused);
    tab_to(&mut harness, "Resume");
    reports(&mut harness, "it goes on", |now| now.activity == Activity::Printing);

    tab_to(&mut harness, "Skip objects…");
    harness.run_steps(4);
    tab_to(&mut harness, "2  Ball");
    tab_to(&mut harness, "Skip 1 object");
    reports(&mut harness, "one skipped", |now| now.job.as_ref().is_some_and(|job| job.skipped == [2]));

    tab_to(&mut harness, "Stop…");
    harness.run_steps(80);
    assert!(status(harness.state(), "p1s").unwrap().activity.is_busy(), "not before the answer");
    tab_to(&mut harness, "Stop the print");
    reports(&mut harness, "stopped", |now| now.activity == Activity::Failed);
    assert!(says(&harness, "Stopped") && has(&harness, "Print a file…"));
    assert_eq!(unnamed(&harness), Vec::<String>::new());
}

#[test]
fn a_printer_is_one_thing_with_one_name() {
    let mut harness = with_printer("p1s");
    until(&mut harness, "a connection", |app| is_online(app, "p1s"));
    let shell = &harness.state().shell;
    let entries = shell.workspace.printer_entries(&shell.printers);
    assert_eq!(entries.len(), 1, "the preset and the connection belong together");
    assert!(entries[0].preset.is_some() && entries[0].connection.is_some());
    click(&mut harness, "Change or remove this printer");
    click(&mut harness, "Rename…");
    press(&mut harness, Modifiers::COMMAND, Key::A);
    harness.event(egui::Event::Text("Attic".into()));
    harness.run_steps(3);
    press(&mut harness, Modifiers::NONE, Key::Enter);
    let shell = &harness.state().shell;
    assert_eq!(shell.workspace.printer_entries(&shell.printers)[0].name, "Attic");
    assert!(!says(&harness, "Workshop"), "the old name is nowhere");
}

#[test]
fn a_printer_that_takes_no_orders_is_not_offered_any() {
    let mut harness = with_printer("busy-locked");
    until(&mut harness, "a connection", |app| is_online(app, "busy-locked"));
    assert!(says(&harness, "can be watched but not controlled yet") && says(&harness, "Developer Mode"));
    let nozzle = harness.get_by_role_and_label(Role::SpinButton, "Nozzle temperature");
    assert!(nozzle.accesskit_node().is_disabled());
    for order in ["Stop…", "Pause", "Skip objects…"] {
        let mut buttons = harness.query_all_by_label(order);
        assert!(buttons.all(|button| button.accesskit_node().is_disabled()), "{order}");
    }
}

#[test]
fn an_emergency_stop_is_one_click_and_does_not_ask() {
    let voron = PrinterConfig {
        kind: HostKind::Moonraker,
        serial: String::new(),
        model: String::new(),
        ..pretend::config("voron", "Voron")
    };
    let prefs = Prefs { connections: vec![voron], ..Prefs::default() };
    let mut harness = window_with(1400.0, 1400.0, prefs);
    harness.state_mut().shell.workspace.show(Surface::Place(Place::Printers));
    until(&mut harness, "a connection", |app| is_online(app, "voron"));
    click(&mut harness, "Emergency stop");
    assert!(!harness.state().shell.workspace.is_asking(), "a question costs a second too many");
    assert!(printer::is_wished(&harness.state().shell.printers, "voron", &Order::EmergencyStop));
}

#[test]
fn every_state_of_a_printer_has_names_for_its_controls() {
    for id in ["idle", "busy", "busy-paused-fault", "busy-locked", "away"] {
        let mut harness = with_printer(id);
        harness.run_steps(30);
        for part in ["Move", "Maintenance", "Connection"] {
            if has(&harness, part) {
                harness.get_by_label(part).click();
                harness.run_steps(16);
            }
        }
        assert_eq!(unnamed(&harness), Vec::<String>::new(), "{id}");
    }
}

/// A farm: many printers, one line for each, and still no mouse.
#[test]
fn printers_are_looked_after_from_a_list() {
    let connections = vec![
        pretend::config("idle", "Attic"),
        pretend::config("busy-1", "Cellar"),
        pretend::config("busy-paused", "Garage"),
        pretend::config("away", "Shed"),
    ];
    let prefs = Prefs { printer: P1S.into(), connections, ..Prefs::default() };
    let mut harness = window_with(1400.0, 1000.0, prefs);
    press(&mut harness, Modifiers::COMMAND, Key::Num3);
    until(&mut harness, "connections", |app| {
        ["idle", "busy-1", "busy-paused"].iter().all(|id| is_online(app, id))
    });
    tab_to(&mut harness, "List");
    harness.run_steps(8);
    assert!(workspace(&mut harness).prefs.lists_printers);
    assert_eq!(unnamed(&harness), Vec::<String>::new());

    // Whoever waits for somebody is first, whoever is not there last.
    let top = |name: &str| {
        let is_row = |node: &egui_kittest::kittest::AccessKitNode| {
            node.role() == Role::Button
                && node.label().is_some_and(|label| label.starts_with(&format!("{name}, ")))
        };
        harness.query_by(is_row).unwrap_or_else(|| panic!("no row for {name}")).rect().top()
    };
    let rows = ["Garage", "Cellar", "Attic", "Shed"].map(top);
    assert!(rows.is_sorted(), "{rows:?}");
    assert!(says(&harness, "Garage: Resume") && says(&harness, "Shed: Check again"));

    tab_to(&mut harness, "Garage: Resume");
    until(&mut harness, "it goes on", |app| {
        status(app, "busy-paused").unwrap().activity == Activity::Printing
    });

    // Only the free ones, and from there to one of them and back.
    tab_to(&mut harness, "1 ready");
    harness.run_steps(8);
    assert!(says(&harness, "Attic: Print a file…") && !says(&harness, "Cellar: Pause"));
    tab_to(&mut harness, "Attic, Ready");
    harness.run_steps(20);
    assert!(has(&harness, "Load filament"));
    tab_to(&mut harness, "All printers");
    harness.run_steps(8);
    assert!(says(&harness, "Attic: Print a file…"));
}

/// Slices a cube and prints it on the printer with this address.
fn print_cube(harness: &mut Harness<'static, App>, id: &str) {
    harness.state_mut().shell.workspace.run(Command::AddCube);
    harness.state_mut().shell.workspace.run(Command::Slice);
    settle(harness);
    harness.state_mut().shell.workspace.show(Surface::Page(InspectorPage::Send));
    until(harness, "a connection", |app| is_online(app, id));
    wait_for(harness, "Start print");
    harness.run_steps(40);
    harness.get_by_label("Start print").click();
    until(harness, "a layer", |app| {
        let job = status(app, id).and_then(|status| status.job.clone());
        job.is_some_and(|job| job.layer.is_some_and(|layer| layer > 0))
    });
    harness.state_mut().shell.workspace.show(Surface::Place(Place::Printers));
    harness.run_steps(20);
}

#[test]
fn a_print_from_here_is_seen_as_far_as_it_is() {
    const RULE: &str = "How far the print is";
    // The cube has 100 layers, and this printer says so.
    let mut harness = with_printer("layers-100-camera");
    print_cube(&mut harness, "layers-100-camera");
    let value = harness.get_by_label(RULE).value();
    assert_eq!(value.as_deref(), Some("62 of 100 layers"));
    // Both can be seen, one at a time.
    harness.get_by_label("Camera").click();
    harness.run_steps(8);
    assert!(!has(&harness, RULE));
    harness.get_by_label("Print").click();
    harness.run_steps(8);
    assert!(has(&harness, RULE));

    // The plate changes, the print does not.
    workspace(&mut harness).run(Command::SelectAll);
    workspace(&mut harness).run(Command::Delete);
    harness.run_steps(8);
    assert!(has(&harness, RULE));

    // A printer that counts other layers means something else.
    let mut harness = with_printer("layers-90");
    print_cube(&mut harness, "layers-90");
    assert!(!has(&harness, RULE) && says(&harness, "1 h 01 min left"));
}
