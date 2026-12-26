//! What the hand does in the scene, and what stands over it.

use egui::{Event, PointerButton, Pos2};
use glam::Vec3;
use rslicer_app::state::navigation::{Mouse, Scheme};

use super::*;

/// An empty place of the plate.
fn aside(harness: &Harness<'static, App>) -> Pos2 {
    harness.get_by_label_contains("Plate with").rect().center() + vec2(-150.0, -200.0)
}

fn drag(harness: &mut Harness<'static, App>, button: PointerButton, modifiers: Modifiers, by: egui::Vec2) {
    let from = aside(harness);
    harness.event(Event::ModifiersChanged(modifiers));
    harness.hover_at(from);
    harness.run_steps(1);
    harness.event(Event::PointerButton { pos: from, button, pressed: true, modifiers });
    for step in 1..=4 {
        harness.hover_at(from + by * step as f32 / 4.0);
        harness.run_steps(1);
    }
    harness.event(Event::PointerButton { pos: from + by, button, pressed: false, modifiers });
    harness.event(Event::ModifiersChanged(Modifiers::NONE));
    harness.run_steps(2);
}

/// What became of the camera: turned, moved, or came closer.
fn moved(harness: &mut Harness<'static, App>, act: impl Fn(&mut Harness<'static, App>)) -> &'static str {
    let old = *harness.state_mut().shell.viewport().camera();
    act(harness);
    let new = *harness.state_mut().shell.viewport().camera();
    // It zooms to the pointer, which moves the target as well.
    let does = match () {
        () if new.yaw != old.yaw => "orbit",
        () if new.distance != old.distance => "zoom",
        () if new.target != old.target => "pan",
        () => "nothing",
    };
    *harness.state_mut().shell.viewport().camera() = old;
    harness.run_steps(1);
    does
}

#[test]
fn every_way_to_use_the_mouse_moves_the_camera_as_it_says() {
    const NONE: Modifiers = Modifiers::NONE;
    const COMMAND: Modifiers = Modifiers { command: true, mac_cmd: true, ..Modifiers::NONE };
    let mut harness = window(1200.0, 780.0);
    workspace(&mut harness).run(Command::AddCube);
    workspace(&mut harness).run(Command::Deselect);
    settle(&mut harness);
    let (left, middle, right) = (PointerButton::Primary, PointerButton::Middle, PointerButton::Secondary);
    // Left, middle and right button, middle with Shift and with Command, two fingers, and those with the same keys.
    let expected = [
        (Scheme::Rslicer, ["orbit", "pan", "orbit", "pan", "pan", "pan", "pan", "pan"]),
        (Scheme::Orca, ["orbit", "pan", "pan", "pan", "pan", "zoom", "zoom", "zoom"]),
        (Scheme::Prusa, ["orbit", "pan", "pan", "pan", "pan", "zoom", "zoom", "zoom"]),
        (Scheme::Blender, ["nothing", "orbit", "nothing", "pan", "zoom", "orbit", "pan", "zoom"]),
        (Scheme::Fusion, ["nothing", "pan", "nothing", "orbit", "pan", "pan", "orbit", "pan"]),
        (Scheme::Solidworks, ["nothing", "orbit", "nothing", "zoom", "pan", "zoom", "zoom", "pan"]),
        (Scheme::Tinkercad, ["nothing", "pan", "orbit", "pan", "pan", "zoom", "zoom", "zoom"]),
    ];
    for (scheme, does) in expected {
        workspace(&mut harness).prefs.mouse = Mouse::like(scheme);
        let drags =
            [(left, NONE), (middle, NONE), (right, NONE), (middle, Modifiers::SHIFT), (middle, COMMAND)];
        let mut found = Vec::new();
        for (button, keys) in drags {
            found.push(moved(&mut harness, |harness| drag(harness, button, keys, vec2(30.0, 24.0))));
        }
        for modifiers in [NONE, Modifiers::SHIFT, COMMAND] {
            found.push(moved(&mut harness, |harness| {
                let at = aside(harness);
                harness.hover_at(at);
                harness.event(Event::ModifiersChanged(modifiers));
                harness.event(Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: vec2(12.0, 20.0),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Trackpad,
                    modifiers,
                });
                harness.run_steps(1);
                harness.event(Event::ModifiersChanged(NONE));
                harness.run_steps(1);
            }));
        }
        assert_eq!(found, does, "{scheme:?}");
    }
}

#[test]
fn a_selection_is_moved_by_typing_how_far() {
    let mut harness = window(1200.0, 780.0);
    workspace(&mut harness).run(Command::AddCube);
    settle(&mut harness);
    let place = |harness: &mut Harness<'static, App>| workspace(harness).selection_bounds().center();
    let start = place(&mut harness);
    press(&mut harness, Modifiers::NONE, Key::M);
    assert!(workspace(&mut harness).is_on(Command::Move));
    let typed = |harness: &mut Harness<'static, App>, text: &str| {
        for letter in text.chars() {
            harness.event(Event::Text(letter.into()));
            harness.run_steps(2);
        }
    };
    typed(&mut harness, "12.5");
    press(&mut harness, Modifiers::NONE, Key::Tab);
    typed(&mut harness, "-89");
    press(&mut harness, Modifiers::NONE, Key::Backspace);
    press(&mut harness, Modifiers::NONE, Key::Enter);
    let by = place(&mut harness) - start;
    assert!((by - Vec3::new(12.5, -8.0, 0.0)).length() < 1e-3, "{by}");
    // Escape forgets the number, and nothing else.
    typed(&mut harness, "7");
    press(&mut harness, Modifiers::NONE, Key::Escape);
    press(&mut harness, Modifiers::NONE, Key::Enter);
    assert!((place(&mut harness) - start - by).length() < 1e-3);
    assert!(workspace(&mut harness).is_on(Command::Move) && !workspace(&mut harness).selection.is_empty());
    workspace(&mut harness).run(Command::Undo);
    harness.run_steps(3);
    assert!((place(&mut harness) - start).length() < 1e-3, "all of it is one step");
}

#[test]
fn objects_are_selected_with_a_box_and_have_a_menu() {
    let mut harness = window(1200.0, 780.0);
    workspace(&mut harness).run(Command::AddCube);
    workspace(&mut harness).run(Command::Duplicate);
    workspace(&mut harness).run(Command::Arrange);
    workspace(&mut harness).run(Command::Deselect);
    settle(&mut harness);
    drag(&mut harness, PointerButton::Primary, Modifiers::SHIFT, vec2(400.0, 420.0));
    assert_eq!(workspace(&mut harness).selection.copies.len(), 2);
    // A click on one of them with the other button is about both.
    let copy = workspace(&mut harness).document().instances().next().unwrap().1.clone();
    let at = workspace(&mut harness).world_bounds(&copy).center();
    let at = harness.state_mut().shell.viewport().on_screen(at).unwrap();
    harness.hover_at(at);
    harness.run_steps(2);
    for pressed in [true, false] {
        let button = PointerButton::Secondary;
        harness.event(Event::PointerButton { pos: at, button, pressed, modifiers: Modifiers::NONE });
    }
    harness.run_steps(4);
    assert_eq!(workspace(&mut harness).selection.copies.len(), 2);
    assert!(harness.query_all_by_label_contains("Duplicate").count() >= 1);
}

#[test]
fn the_bar_goes_where_the_selection_is() {
    let mut harness = window(1200.0, 780.0);
    workspace(&mut harness).run(Command::AddCube);
    settle(&mut harness);
    let bar = |harness: &Harness<'static, App>| harness.query_by_label("Lay flat").map(|node| node.rect());
    let bounds = workspace(&mut harness).selection_bounds();
    let top = bounds.center().with_z(bounds.max.z);
    let top = harness.state_mut().shell.viewport().on_screen(top).unwrap();
    let there = bar(&harness).expect("a bar");
    assert!(there.bottom() < top.y && (there.center().x - top.x).abs() < 160.0, "{there} above {top}");
    workspace(&mut harness).run(Command::Move);
    harness.run_steps(4);
    assert!(bar(&harness).is_none(), "the tool shows its options instead");
    workspace(&mut harness).run(Command::Deselect);
    harness.run_steps(4);
    assert!(bar(&harness).is_none());
}

#[test]
fn the_dock_is_put_in_order_where_it_is() {
    let mut harness = window(1440.0, 900.0);
    workspace(&mut harness).run(Command::AddCube);
    settle(&mut harness);
    let left = |harness: &Harness<'static, App>, name: &str| {
        harness.get_by_role_and_label(Role::Button, name).rect().left()
    };
    assert!(left(&harness, "Cut") > left(&harness, "Rotate"));
    let from = harness.get_by_role_and_label(Role::Button, "Cut").rect().center();
    let to = harness.get_by_role_and_label(Role::Button, "Move").rect().left_center() + vec2(4.0, 0.0);
    let modifiers = Modifiers::COMMAND;
    let press = |harness: &mut Harness<'static, App>, pos, button, pressed, modifiers| {
        harness.event(Event::PointerButton { pos, button, pressed, modifiers });
        harness.run_steps(2);
    };
    harness.event(Event::ModifiersChanged(modifiers));
    harness.hover_at(from);
    press(&mut harness, from, PointerButton::Primary, true, modifiers);
    for step in 1..=4 {
        harness.hover_at(from.lerp(to, step as f32 / 4.0));
        harness.run_steps(2);
    }
    press(&mut harness, to, PointerButton::Primary, false, modifiers);
    harness.event(Event::ModifiersChanged(Modifiers::NONE));
    harness.run_steps(3);
    assert!(left(&harness, "Cut") < left(&harness, "Move"));
    assert!(!workspace(&mut harness).is_on(Command::Cut), "that was no click");

    let at = harness.get_by_role_and_label(Role::Button, "Cut").rect().center();
    harness.hover_at(at);
    for pressed in [true, false] {
        press(&mut harness, at, PointerButton::Secondary, pressed, Modifiers::NONE);
    }
    harness.get_by_label("Remove from dock").click();
    harness.run_steps(4);
    assert!(harness.query_by_role_and_label(Role::Button, "Cut").is_none(), "it is in More now");
}

/// All of a strip is in the window, whatever the tool.
#[test]
fn strips_fit_the_smallest_window() {
    let mut harness = window(900.0, 600.0);
    workspace(&mut harness).run(Command::AddCube);
    settle(&mut harness);
    use Command::*;
    for tool in
        [Move, Rotate, Scale, Cut, PaintSupports, PaintSeam, LayerHeights, BrimEars, Measure, Simplify]
    {
        workspace(&mut harness).run(Command::SelectAll);
        workspace(&mut harness).run(tool);
        settle(&mut harness);
        harness.run_steps(10);
        let settings = harness.get_by_label("Essentials").rect().left();
        for name in ["All options", "Done", "Reset"] {
            for node in harness.query_all_by_label(name) {
                let rect = node.rect();
                assert!(rect.right() < settings && rect.left() > 0.0, "{tool:?}: {name} at {rect}");
            }
        }
        let has_end =
            ["All options", "Done", "Reset"].iter().any(|name| harness.query_by_label(name).is_some());
        assert!(has_end || tool == Measure, "{tool:?} has no strip");
        workspace(&mut harness).put_tool_away();
    }
}
