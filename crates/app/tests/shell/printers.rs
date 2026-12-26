//! Printers as a place of their own: found, connected and looked after, with and without a mouse.

use rslicer_app::state::printer;
use rslicer_device::{Command as Order, HostKind, PrinterConfig};

use super::late::{click, has, is_online, says, until, with_printer};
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
    assert!(says(&harness, "takes no orders") && says(&harness, "Developer Mode"));
    let nozzle = harness.get_by_role_and_label(Role::SpinButton, "Nozzle temperature");
    assert!(nozzle.accesskit_node().is_disabled());
    // Stopping is worth a try whatever the printer said.
    assert!(!harness.get_by_label("Stop…").accesskit_node().is_disabled());
}

#[test]
fn an_emergency_stop_is_asked_about_and_names_the_printer() {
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
    if !has(&harness, "Maintenance") {
        harness.query_all_by_label("Voron").next().unwrap().click();
        harness.run_steps(6);
    }
    click(&mut harness, "Maintenance");
    harness.run_steps(20);
    click(&mut harness, "Emergency stop");
    assert!(has(&harness, "Emergency stop of Voron?"));
    let is_ordered = |harness: &Harness<'static, App>| {
        printer::is_wished(&harness.state().shell.printers, "voron", &Order::EmergencyStop)
    };
    assert!(!is_ordered(&harness), "not before the answer");
    press(&mut harness, Modifiers::NONE, Key::Escape);
    assert!(!is_ordered(&harness) && !has(&harness, "Emergency stop of Voron?"));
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
