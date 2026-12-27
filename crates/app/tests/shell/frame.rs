//! The capsules, panels and the dock around the scene.

use egui::{MouseWheelUnit, TouchPhase, pos2, vec2};
use rslicer_app::state::stage::Side;
use rslicer_app::state::workspace::Tool;

use super::late::{click, has};
use super::*;

fn with_cube(width: f32, height: f32) -> Harness<'static, App> {
    let mut harness = window(width, height);
    workspace(&mut harness).run(Command::AddCube);
    settle(&mut harness);
    harness
}

fn scroll(harness: &mut Harness<'static, App>, at: egui::Pos2) {
    harness.hover_at(at);
    harness.run_steps(2);
    let (unit, delta) = (MouseWheelUnit::Point, vec2(0.0, 40.0));
    let (phase, source) = (TouchPhase::Move, egui::MouseWheelSource::Wheel);
    harness.event(egui::Event::MouseWheel { unit, delta, phase, source, modifiers: Modifiers::NONE });
    harness.run_steps(20);
}

fn camera(harness: &mut Harness<'static, App>) -> (glam::Vec3, f32) {
    let camera = harness.state_mut().shell.viewport().camera();
    (camera.target, camera.distance)
}

#[test]
fn the_wheel_reaches_the_scene_only_where_it_is_free() {
    let mut harness = with_cube(1200.0, 780.0);
    let before = camera(&mut harness);
    // The left panel, the inspector, the capsules and the dock.
    let dock = harness.get_by_role_and_label(Role::Button, "Measure").rect().center();
    for at in [pos2(100.0, 500.0), pos2(1100.0, 700.0), pos2(600.0, 30.0), dock] {
        scroll(&mut harness, at);
        assert_eq!(camera(&mut harness), before, "{at}");
    }
    // Not on the bar of the selection.
    scroll(&mut harness, pos2(560.0, 200.0));
    assert_ne!(camera(&mut harness), before);
}

#[test]
fn pointing_at_controls_does_not_draw_the_scene_again() {
    let mut harness = with_cube(1200.0, 780.0);
    harness.hover_at(pos2(100.0, 500.0));
    harness.run_steps(20);
    let before = harness.state_mut().shell.viewport().redraws();
    for name in ["Undo", "Printers", "Measure", "Slice plate"] {
        let role = if name == "Printers" { Role::RadioButton } else { Role::Button };
        let at = harness.get_by_role_and_label(role, name).rect().center();
        harness.hover_at(at);
        harness.run_steps(10);
    }
    assert_eq!(harness.state_mut().shell.viewport().redraws(), before);
}

#[test]
fn focus_mode_leaves_only_what_comes_next() {
    let mut harness = with_cube(1200.0, 780.0);
    press(&mut harness, Modifiers::COMMAND, Key::Period);
    harness.run_steps(40);
    assert!(has(&harness, "Slice plate"));
    for gone in ["Measure", "Library", "Undo", "Printers", "Find a setting"] {
        assert!(!has(&harness, gone), "{gone}");
    }
    press(&mut harness, Modifiers::NONE, Key::Escape);
    harness.run_steps(40);
    assert!(has(&harness, "Measure") && has(&harness, "Library"));
    assert!(!workspace(&mut harness).selection.is_empty(), "only one thing at a time");
}

#[test]
fn panels_fold_and_leave_their_room_to_the_plate() {
    let mut harness = with_cube(1300.0, 780.0);
    let middle = |harness: &mut Harness<'static, App>| {
        harness.state_mut().shell.viewport().on_screen(glam::Vec3::new(128.0, 128.0, 0.0)).unwrap().x
    };
    let before = middle(&mut harness);
    let keys = Modifiers::COMMAND | Modifiers::ALT;
    press(&mut harness, keys, Key::Num1);
    harness.run_steps(40);
    assert!(!has(&harness, "Library") && has(&harness, "Find a setting"));
    assert!(middle(&mut harness) < before - 50.0, "the plate moves to the middle of what is free");
    press(&mut harness, keys, Key::Num2);
    harness.run_steps(40);
    assert!(!has(&harness, "Find a setting"));
    press(&mut harness, keys, Key::Num1);
    press(&mut harness, keys, Key::Num2);
    harness.run_steps(40);
    assert!(has(&harness, "Library") && has(&harness, "Find a setting"));
    assert!((middle(&mut harness) - before).abs() < 1.0);
}

#[test]
fn f6_goes_from_region_to_region() {
    let mut harness = with_cube(1300.0, 780.0);
    let mut seen = Vec::new();
    for _ in 0..8 {
        press(&mut harness, Modifiers::NONE, Key::F6);
        seen.push(harness.ctx.memory(|m| m.focused()).expect("something has the focus"));
    }
    let round = seen.iter().skip(1).position(|id| *id == seen[0]).expect("it begins again") + 1;
    assert!(round >= 4, "{round} regions");
    press(&mut harness, Modifiers::SHIFT, Key::F6);
    assert_eq!(harness.ctx.memory(|m| m.focused()), Some(seen[(7 + round - 1) % round]));
}

#[test]
fn keys_do_not_change_a_plate_that_a_sheet_covers() {
    let mut harness = with_cube(1200.0, 780.0);
    press(&mut harness, Modifiers::COMMAND, Key::Comma);
    press(&mut harness, Modifiers::NONE, Key::Delete);
    press(&mut harness, Modifiers::NONE, Key::Backspace);
    assert_eq!(workspace(&mut harness).document().objects.len(), 1);
    press(&mut harness, Modifiers::NONE, Key::Escape);
    assert!(workspace(&mut harness).stage().sheet().is_none());
    press(&mut harness, Modifiers::NONE, Key::Backspace);
    assert_eq!(workspace(&mut harness).document().objects.len(), 0);
}

#[test]
fn the_project_is_renamed_where_its_name_is() {
    let mut harness = with_cube(1200.0, 780.0);
    click(&mut harness, "Untitled, not saved yet");
    press(&mut harness, Modifiers::COMMAND, Key::A);
    harness.event(egui::Event::Text("Desk lamp".into()));
    harness.run_steps(2);
    press(&mut harness, Modifiers::NONE, Key::Enter);
    harness.run_steps(3);
    assert!(has(&harness, "Desk lamp, not saved yet"));
}

#[test]
fn tools_are_in_the_dock_at_every_width() {
    for width in [900.0, 1200.0, 2560.0] {
        let mut harness = with_cube(width, 700.0);
        click(&mut harness, "Move");
        assert!(workspace(&mut harness).tool == Tool::Move, "{width}");
        click(&mut harness, "Paint");
        click(&mut harness, "Paint supports");
        assert!(matches!(workspace(&mut harness).tool, Tool::Paint(_)), "{width}");
        press(&mut harness, Modifiers::NONE, Key::Escape);
        assert!(workspace(&mut harness).tool == Tool::Select, "{width}");
    }
}

/// What can be clicked in the top row. The arrow for the menu of the project lies on its name.
fn top_row(harness: &Harness<'static, App>) -> Vec<(String, egui::Rect)> {
    let controls = [Role::Button, Role::RadioButton, Role::ProgressIndicator, Role::MenuItemCheckBox];
    let nodes = harness.root().children_recursive().filter_map(|node| {
        let (role, label) = (node.accesskit_node().role(), node.accesskit_node().label()?);
        let is_there = controls.contains(&role) && node.rect().bottom() < 56.0 && label != "Project menu";
        is_there.then(|| (label, node.rect()))
    });
    nodes.collect()
}

#[test]
fn nothing_in_the_top_row_overlaps_at_any_width() {
    let name = "The printer beside the window";
    let connections = vec![pretend::config("busy", name)];
    let mut harness =
        window_with(1440.0, 900.0, Prefs { printer: P1S.into(), connections, ..Prefs::default() });
    workspace(&mut harness).run(Command::AddCube);
    workspace(&mut harness).run(Command::AddCube);
    workspace(&mut harness).rename_project("Lamp shade with a very long name, version 12");
    settle(&mut harness);
    for place in [Place::Prepare, Place::Printers] {
        workspace(&mut harness).show(Surface::Place(place));
        // Windows have 900 points at least, and fewer only on screens that have no more at a large scale.
        for (width, height) in [
            (1440.0, 900.0),
            (1180.0, 760.0),
            (1000.0, 700.0),
            (900.0, 600.0),
            (680.0, 442.0),
            (576.0, 360.0),
        ] {
            for is_open in [true, false] {
                harness.set_size(vec2(width, height));
                harness.run_steps(4);
                if workspace(&mut harness).panel(Side::Inspector).is_some() != is_open {
                    workspace(&mut harness).run(Command::RightPanel);
                }
                harness.run_steps(8);
                let about = format!("{place:?} {width}, inspector {is_open}");
                let all = top_row(&harness);
                let has = |label: &str| all.iter().any(|(one, _)| one == label);
                for label in ["Prepare", "Preview", "Printers", "Search anything"] {
                    assert!(has(label), "{about}: no {label} in {all:?}");
                }
                // The list of the printers says it better while it is there.
                let has_list =
                    place == Place::Printers && workspace(&mut harness).panel(Side::Left).is_some();
                assert_eq!(has("Other printers"), !has_list, "{about}: {all:?}");
                for (i, (name, one)) in all.iter().enumerate() {
                    assert!(one.left() >= 0.0 && one.right() <= width, "{about}: {name} sticks out");
                    for (other, rect) in &all[i + 1..] {
                        let common = one.intersect(*rect);
                        let is_apart = common.width() <= 0.5 || common.height() <= 0.5;
                        assert!(is_apart, "{about}: {name} {one:?} and {other} {rect:?}");
                    }
                }
                let project = all.iter().find(|(label, _)| label.starts_with("Lamp shade")).expect(&about);
                assert!(project.1.width() >= if width < 680.0 { 28.0 } else { 60.0 }, "{about}: {project:?}");
            }
        }
    }
}
