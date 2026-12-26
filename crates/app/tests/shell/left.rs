//! The left panel, the command palette, the preferences and the shortcuts, with the keyboard and by dragging.

use egui::PointerButton;
use egui_kittest::kittest::NodeT;
use rslicer_app::state::preferences::{PREFERENCES, PreferencesPage};
use rslicer_app::state::tree::Node;

use super::*;

type Window = Harness<'static, App>;

fn focus(harness: &mut Window, role: Role, label: &str) {
    harness.get_by_role_and_label(role, label).focus();
    harness.run_steps(3);
}

fn write(harness: &mut Window, text: &str) {
    harness.event(egui::Event::Text(text.into()));
    harness.run_steps(3);
}

fn with_shapes(shapes: &[Command]) -> Window {
    let mut harness = window(1200.0, 780.0);
    shapes.iter().for_each(|shape| workspace(&mut harness).run(*shape));
    settle(&mut harness);
    harness
}

fn names(harness: &mut Window) -> Vec<String> {
    workspace(harness).document().objects.iter().map(|object| object.name.clone()).collect()
}

fn selected(harness: &mut Window) -> Vec<String> {
    let w = workspace(harness);
    let ids = w.selected_objects();
    ids.into_iter().map(|id| w.document().object(id).unwrap().name.clone()).collect()
}

#[test]
fn the_tree_is_walked_with_the_arrows() {
    let mut harness = with_shapes(&[Command::AddCube, Command::AddSphere, Command::AddCone]);
    // The selected one is where Tab stops.
    focus(&mut harness, Role::TreeItem, "Cone");
    press(&mut harness, Modifiers::NONE, Key::ArrowUp);
    assert_eq!(selected(&mut harness), ["Sphere"]);
    assert!(harness.get_by_role_and_label(Role::TreeItem, "Sphere").is_focused());
    press(&mut harness, Modifiers::SHIFT, Key::ArrowUp);
    assert_eq!(selected(&mut harness), ["Cube", "Sphere"]);
    press(&mut harness, Modifiers::NONE, Key::End);
    assert_eq!(selected(&mut harness), ["Cone"]);

    press(&mut harness, Modifiers::NONE, Key::F2);
    write(&mut harness, "Nozzle");
    press(&mut harness, Modifiers::NONE, Key::Enter);
    assert_eq!(names(&mut harness), ["Cube", "Sphere", "Nozzle"], "the old name was selected");
    // A letter is still a tool while a row has the focus, and Delete is about the row.
    focus(&mut harness, Role::TreeItem, "Nozzle");
    press(&mut harness, Modifiers::NONE, Key::Backspace);
    assert_eq!(names(&mut harness), ["Cube", "Sphere"]);
}

#[test]
fn plates_are_reached_with_the_arrows_and_keys_are_about_them() {
    let mut harness = with_shapes(&[Command::AddCube, Command::NewPlate, Command::AddSphere]);
    focus(&mut harness, Role::Tab, "Plate 2");
    press(&mut harness, Modifiers::NONE, Key::ArrowLeft);
    let first = workspace(&mut harness).document().plates[0].id;
    assert_eq!(workspace(&mut harness).plate(), first);
    assert!(harness.get_by_role_and_label(Role::Tab, "Plate 1").is_focused());
    press(&mut harness, Modifiers::NONE, Key::F2);
    write(&mut harness, "Lids");
    press(&mut harness, Modifiers::NONE, Key::Enter);
    assert_eq!(workspace(&mut harness).document().plate_name(first), "Lids");

    focus(&mut harness, Role::Tab, "Lids");
    press(&mut harness, Modifiers::NONE, Key::Backspace);
    assert_eq!(workspace(&mut harness).document().plates.len(), 1);
    press(&mut harness, Modifiers::COMMAND, Key::Z);
    assert_eq!(workspace(&mut harness).document().plates.len(), 2, "and Undo brings it back");
}

fn drag(harness: &mut Window, from: egui::Pos2, to: egui::Pos2) {
    harness.hover_at(from);
    harness.run_steps(2);
    harness.drag_at(from);
    harness.run_steps(1);
    for step in 1..=6 {
        harness.hover_at(from.lerp(to, step as f32 / 6.0));
        harness.run_steps(1);
    }
    harness.drop_at(to);
    harness.run_steps(4);
}

#[test]
fn rows_are_dragged_into_order_and_onto_plates() {
    let mut harness =
        with_shapes(&[Command::AddCube, Command::AddSphere, Command::NewPlate, Command::PreviousPlate]);
    let row = |harness: &Window, name: &str| harness.get_by_role_and_label(Role::TreeItem, name).rect();
    let (cube, sphere) = (row(&harness, "Cube"), row(&harness, "Sphere"));
    drag(&mut harness, sphere.center(), cube.center() - vec2(0.0, 8.0));
    assert_eq!(names(&mut harness), ["Sphere", "Cube"]);

    let plate = harness.get_by_role_and_label(Role::Tab, "Plate 2").rect().center();
    let cube = row(&harness, "Cube").center();
    drag(&mut harness, cube, plate);
    let document = workspace(&mut harness).document().clone();
    let second = document.plates[1].id;
    let there: Vec<_> = document.on_plate(second).map(|(object, _)| object.name.clone()).collect();
    assert_eq!(there, ["Cube"]);
}

#[test]
fn a_right_click_is_about_the_row_under_it() {
    let mut harness = with_shapes(&[Command::AddCube, Command::AddSphere]);
    let at = harness.get_by_role_and_label(Role::TreeItem, "Cube").rect().center();
    harness.hover_at(at);
    for pressed in [true, false] {
        let modifiers = Modifiers::NONE;
        harness.event(egui::Event::PointerButton {
            pos: at,
            button: PointerButton::Secondary,
            pressed,
            modifiers,
        });
        harness.run_steps(2);
    }
    assert_eq!(selected(&mut harness), ["Cube"]);
    harness.get_by_role_and_label(Role::MenuItem, "Duplicate").click();
    harness.run_steps(4);
    assert_eq!(workspace(&mut harness).document().objects[0].instances.len(), 2);
}

#[test]
fn a_shortcut_is_given_in_the_palette_and_in_the_list() {
    let mut harness = with_shapes(&[Command::AddCube]);
    press(&mut harness, Modifiers::COMMAND, Key::K);
    write(&mut harness, "simplify");
    press(&mut harness, Modifiers::ALT, Key::Enter);
    assert!(workspace(&mut harness).recording().is_some());
    press(&mut harness, Modifiers::COMMAND, Key::J);
    assert_eq!(workspace(&mut harness).shortcuts.keys(Command::Simplify), "cmd+J");
    press(&mut harness, Modifiers::NONE, Key::Escape);
    assert!(harness.query_by_role_and_label(Role::Dialog, "Search anything").is_none());

    workspace(&mut harness).run(Command::Shortcuts);
    harness.run_steps(4);
    focus(&mut harness, Role::SearchInput, "Search shortcuts");
    write(&mut harness, "save project as");
    focus(&mut harness, Role::Button, "Shortcut for Save project as…: ⇧⌘S");
    press(&mut harness, Modifiers::NONE, Key::Enter);
    press(&mut harness, Modifiers::COMMAND, Key::J);
    assert_eq!(workspace(&mut harness).shortcuts.keys(Command::SaveAs), "cmd+shift+S", "not without asking");
    // Esc ends this and not the sheet.
    press(&mut harness, Modifiers::NONE, Key::Escape);
    assert!(workspace(&mut harness).recording().is_none());
    harness.get_by_role_and_label(Role::Dialog, "Preferences");
    press(&mut harness, Modifiers::NONE, Key::Enter);
    press(&mut harness, Modifiers::COMMAND, Key::J);
    harness.get_by_role_and_label(Role::Button, "Reassign").click();
    harness.run_steps(3);
    let shortcuts = &workspace(&mut harness).shortcuts;
    assert_eq!((shortcuts.keys(Command::SaveAs), shortcuts.keys(Command::Simplify)), ("cmd+J", ""));
}

#[test]
fn the_pages_of_the_preferences_are_reached_with_the_keyboard() {
    let mut harness = window(900.0, 600.0);
    workspace(&mut harness).run(Command::Preferences);
    harness.run_steps(4);
    focus(&mut harness, Role::TreeItem, "Appearance");
    for page in &PreferencesPage::ALL[1..] {
        press(&mut harness, Modifiers::NONE, Key::ArrowDown);
        assert_eq!(workspace(&mut harness).preferences.page, *page);
        assert_eq!(unnamed(&harness), Vec::<String>::new(), "{}", page.label());
    }
    harness.get_by_role_and_label(Role::TreeItem, "Slicing and cost").click();
    harness.run_steps(3);
    focus(&mut harness, Role::Switch, "Slice automatically");
    press(&mut harness, Modifiers::NONE, Key::Space);
    assert!(workspace(&mut harness).prefs.auto_slice, "at once");
    harness.get_by_label("Reset to defaults").click();
    harness.run_steps(3);
    assert!(!workspace(&mut harness).prefs.auto_slice);
}

#[test]
fn what_the_search_of_the_preferences_finds_is_on_its_page() {
    let mut harness = window(1200.0, 800.0);
    for one in PREFERENCES {
        workspace(&mut harness).show_preferences(one.page);
        harness.run_steps(3);
        assert!(late::says(&harness, one.name), "{} on {}", one.name, one.page.label());
    }
    focus(&mut harness, Role::SearchInput, "Search preferences");
    write(&mut harness, "invert");
    assert_eq!(workspace(&mut harness).preferences.page, PreferencesPage::Mouse);
    harness.get_by_role_and_label(Role::TreeItem, "Reverse zoom");
}

#[test]
fn tools_change_places_with_the_keyboard() {
    let mut harness = window(1200.0, 800.0);
    workspace(&mut harness).show_preferences(PreferencesPage::Dock);
    harness.run_steps(3);
    let first = |harness: &mut Harness<'static, App>| {
        let items = workspace(harness).prefs.dock.items();
        items.map(|item| item.label()).take(3).collect::<Vec<_>>()
    };
    let before = first(&mut harness);
    focus(&mut harness, Role::TreeItem, before[0]);
    press(&mut harness, Modifiers::ALT, Key::ArrowDown);
    press(&mut harness, Modifiers::ALT, Key::ArrowDown);
    assert_eq!(first(&mut harness), [before[1], before[2], before[0]], "the row keeps the focus");
    harness.get_by_role_and_label(Role::Switch, &format!("{} is in the dock", before[0])).click();
    harness.run_steps(3);
    assert!(!first(&mut harness).contains(&before[0]));
}

#[test]
fn far_rows_come_into_view() {
    let mut harness = with_shapes(&[Command::AddCube]);
    workspace(&mut harness).edit("Many", None, |document| {
        let first = document.objects[0].clone();
        for _ in 0..299 {
            document.insert((*first).clone());
        }
    });
    settle(&mut harness);
    harness.get_by_label("Find an object");
    focus(&mut harness, Role::TreeItem, "Cube");
    press(&mut harness, Modifiers::NONE, Key::End);
    let last = workspace(&mut harness).tree_lines().last().unwrap().node;
    let Node::Object(last) = last else { panic!("an object") };
    let name = workspace(&mut harness).document().object(last).unwrap().name.clone();
    let row = harness.get_by_role_and_label(Role::TreeItem, &name);
    assert!(row.is_focused() && row.rect().bottom() < 740.0, "{:?}", row.rect());
}

#[test]
fn tab_goes_all_the_way_round_the_window() {
    let mut harness = window(1400.0, 1000.0);
    workspace(&mut harness).run(Command::AddCube);
    press(&mut harness, Modifiers::COMMAND, Key::Num2);
    settle(&mut harness);
    let mut seen = Vec::new();
    for _ in 0..80 {
        press(&mut harness, Modifiers::NONE, Key::Tab);
        let focused = harness.query_all_by(|node| node.is_focused()).next();
        seen.push(focused.and_then(|node| node.accesskit_node().label()).unwrap_or_default());
    }
    for label in ["Cube", "Do not print it", "Color toolpaths by", "Preferences (⌘,)", "Export G-code…"] {
        assert!(seen.iter().any(|one| one == label), "{label} is not in {seen:?}");
    }
}

#[test]
fn find_means_the_objects_while_the_keyboard_is_among_them() {
    let mut harness = with_shapes(&[Command::AddCube; 13]);
    let search = Modifiers::COMMAND;
    let is_in_objects =
        |harness: &Window| harness.get_by_role_and_label(Role::SearchInput, "Find an object").is_focused();
    press(&mut harness, search, Key::F);
    assert!(!is_in_objects(&harness), "the settings are meant");
    harness.get_all_by_role(Role::TreeItem).last().unwrap().click();
    harness.run_steps(3);
    press(&mut harness, search, Key::F);
    assert!(is_in_objects(&harness));
}
