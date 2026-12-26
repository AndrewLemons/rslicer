//! The inspector as the keyboard and a screen reader find it.

use rslicer_config::{Lookup, keys};

use super::late::{click, says};
use super::*;

/// What has the focus: its role and its name.
fn focused(harness: &Harness<'static, App>) -> Option<(Role, String, egui::Rect)> {
    let node = harness.query_all_by(|node| node.is_focused()).last()?;
    let it = node.accesskit_node();
    Some((it.role(), it.label().or(it.value()).unwrap_or_default(), node.rect()))
}

/// Presses F6 until the inspector has the focus.
fn enter(harness: &mut Harness<'static, App>, first: &str) {
    for _ in 0..8 {
        press(harness, Modifiers::NONE, Key::F6);
        if focused(harness).is_some_and(|(_, name, _)| name.starts_with(first)) {
            return;
        }
    }
    panic!("F6 does not reach the inspector");
}

#[test]
fn tab_goes_through_the_inspector_in_reading_order() {
    let mut harness = window(1200.0, 900.0);
    workspace(&mut harness).run(Command::AddCube);
    workspace(&mut harness).run(Command::Deselect);
    settle(&mut harness);
    enter(&mut harness, "Printer: ");
    let mut stops: Vec<(Role, String, egui::Rect)> = Vec::new();
    for _ in 0..60 {
        let stop = focused(&harness).expect("something has the focus");
        if stop.1 == "Width of the inspector" {
            break;
        }
        stops.push(stop);
        press(&mut harness, Modifiers::NONE, Key::Tab);
    }
    let names: Vec<&str> = stops.iter().map(|(_, name, _)| name.as_str()).collect();
    let mut from = 0;
    let landmarks =
        ["Filament 1", "Add a filament", "Standard", "More: Quality", "Find a setting", "Essentials"];
    for name in landmarks.into_iter().chain(["Strength", "Supports", "Surface", "Speed", "Adhesion"]) {
        let at = names[from..].iter().position(|stop| stop.starts_with(name));
        from += at.unwrap_or_else(|| panic!("no {name} after {:?} in {names:?}", &names[..from]));
    }
    for two in stops.windows(2) {
        let is_below = two[1].2.top() >= two[0].2.top() - 8.0;
        assert!(is_below, "from {} up to {}", two[0].1, two[1].1);
    }
}

#[test]
fn everything_is_set_without_a_mouse() {
    let mut harness = window(1200.0, 900.0);
    settle(&mut harness);
    // The dial of strength, and a row below it.
    enter(&mut harness, "Printer: ");
    for _ in 0..60 {
        if focused(&harness).is_some_and(|(role, name, _)| role == Role::Button && name == "Strength") {
            break;
        }
        press(&mut harness, Modifiers::NONE, Key::Tab);
    }
    press(&mut harness, Modifiers::NONE, Key::ArrowRight);
    settle(&mut harness);
    harness.get_by_role_and_label(Role::SpinButton, "Wall loops").focus();
    harness.run_steps(3);
    press(&mut harness, Modifiers::COMMAND, Key::A);
    harness.event(egui::Event::Text("2+4".into()));
    press(&mut harness, Modifiers::NONE, Key::Enter);
    settle(&mut harness);
    let walls =
        |harness: &mut Harness<'static, App>| workspace(harness).config().get_or_default(keys::WALL_LOOPS);
    assert_eq!(walls(&mut harness), 6);

    // Its menu, from the keyboard.
    harness.get_by_role_and_label(Role::SpinButton, "Wall loops").focus();
    harness.run_steps(3);
    press(&mut harness, Modifiers::SHIFT, Key::F10);
    click(&mut harness, "Pin to Essentials");
    settle(&mut harness);
    assert_eq!(workspace(&mut harness).prefs.pins.settings().count(), 1);
    assert_eq!(harness.query_all_by_role_and_label(Role::SpinButton, "Wall loops").count(), 2);

    // What is known about it.
    harness.query_all_by_role_and_label(Role::SpinButton, "Wall loops").next().unwrap().focus();
    harness.run_steps(3);
    harness.key_down(Key::F1);
    harness.run_steps(3);
    assert!(says(&harness, "Stronger, more filament and time"));
    harness.key_up(Key::F1);
}

#[test]
fn escape_closes_a_picker_and_gives_the_focus_back() {
    let mut harness = window(1200.0, 900.0);
    settle(&mut harness);
    enter(&mut harness, "Printer: ");
    press(&mut harness, Modifiers::NONE, Key::Tab);
    let chip = focused(&harness).expect("a filament").1;
    assert!(chip.starts_with("Filament 1: "), "{chip}");
    press(&mut harness, Modifiers::NONE, Key::Enter);
    harness.run_steps(4);
    assert!(harness.query_by_label("Find a filament").is_some());
    press(&mut harness, Modifiers::NONE, Key::Escape);
    harness.run_steps(4);
    assert!(harness.query_by_label("Find a filament").is_none());
    assert_eq!(focused(&harness).map(|it| it.1), Some(chip));
}
