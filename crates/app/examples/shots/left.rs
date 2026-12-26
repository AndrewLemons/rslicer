//! The left panel, the command palette, the preferences and the shortcuts, in every state that matters.

use egui::accesskit::Role;
use egui::{Event, Modifiers, PointerButton, Pos2};
use rslicer_app::state::preferences::PreferencesPage;

use super::*;

/// A tall window, for lists.
const TALL: [f32; 2] = [1200.0, 1000.0];

pub const SCREENS: &[Screen] = &[
    ("left-plates-one", NORMAL, false, |app| app.shell.workspace.run(Command::AddCube)),
    ("left-plates-six", NORMAL, false, |app| plates(app, 6)),
    ("left-plates-six-dark", NORMAL, true, |app| plates(app, 6)),
    ("left-plates-rename", NORMAL, false, model),
    ("left-plates-menu", NORMAL, false, model),
    ("left-plates-slicing", NORMAL, false, |app| {
        model(app);
        app.shell.workspace.run(Command::PreviousPlate);
    }),
    ("left-objects-none", NORMAL, false, |app| app.shell.workspace.run(Command::NewPlate)),
    ("left-objects-rich", TALL, false, rich),
    ("left-objects-rich-dark", TALL, true, rich),
    ("left-objects-hover", TALL, false, rich),
    ("left-objects-menu", TALL, false, rich),
    ("left-objects-swatch-dark", TALL, true, rich),
    ("left-objects-drag", TALL, false, rich),
    ("left-objects-to-plate", TALL, false, rich),
    ("left-objects-rename", TALL, false, rich),
    ("left-objects-61", TALL, false, |app| many(app, 61)),
    ("left-objects-2000-dark", TALL, true, |app| many(app, 2000)),
    ("left-objects-filter", TALL, false, |app| {
        many(app, 61);
        app.shell.workspace.tree.query = "bracket 1".into();
    }),
    ("left-width-200", NORMAL, false, |app| wide(app, 200.0)),
    ("left-width-360", NORMAL, false, |app| wide(app, 360.0)),
    ("left-compact-dark", NORMAL, true, |app| {
        rich(app);
        app.shell.workspace.prefs.density = Density::Compact;
    }),
    ("left-scaled", [1800.0, 1200.0], false, |app| {
        rich(app);
        app.shell.workspace.prefs.scale = 2.0;
    }),
    ("left-small", SMALL, false, rich),
    ("legend-hidden", LARGE, false, toolpaths),
    ("legend-more-dark", LARGE, true, toolpaths),
    ("legend-speed", NORMAL, false, |app| colored_by(app, ColorMode::Speed)),
    ("legend-layer-time-dark", NORMAL, true, |app| colored_by(app, ColorMode::LayerTimeLog)),
    ("legend-filament", NORMAL, false, |app| colored_by(app, ColorMode::Filament)),
    ("legend-stale-dark", LARGE, true, toolpaths),
    ("legend-small", SMALL, false, toolpaths),
    ("palette-new", NORMAL, false, |app| {
        model(app);
        app.shell.open_palette("");
    }),
    ("palette-used-dark", NORMAL, true, |app| {
        model(app);
        app.shell.open_palette("highlight overhangs");
    }),
    ("palette-none", NORMAL, false, |app| {
        model(app);
        app.shell.open_palette("zebra crossing");
    }),
    ("palette-keys", NORMAL, false, |app| {
        model(app);
        app.shell.open_palette("arrange");
    }),
    ("palette-small-dark", SMALL, true, |app| {
        model(app);
        app.shell.open_palette("la");
    }),
    ("menu-view", LARGE, false, model),
    ("menu-object-dark", LARGE, true, |app| {
        model(app);
        app.shell.workspace.run(Command::PreviousPlate);
        app.shell.workspace.run(Command::SelectAll);
    }),
    ("prefs-appearance", NORMAL, false, |app| preferences(app, PreferencesPage::Appearance)),
    ("prefs-appearance-dark", NORMAL, true, |app| preferences(app, PreferencesPage::Appearance)),
    ("prefs-scene", NORMAL, false, |app| preferences(app, PreferencesPage::Scene)),
    ("prefs-mouse", NORMAL, false, |app| preferences(app, PreferencesPage::Mouse)),
    ("prefs-slicing", NORMAL, false, |app| preferences(app, PreferencesPage::Slicing)),
    ("prefs-dock-dark", NORMAL, true, |app| preferences(app, PreferencesPage::Dock)),
    ("prefs-pins", NORMAL, false, |app| {
        for name in ["wall.loops", "sparse_infill.density", "temperature.nozzle"] {
            let setting = app.shell.workspace.catalogue.get(name).expect("a setting");
            app.shell.workspace.prefs.pins.toggle(setting);
        }
        preferences(app, PreferencesPage::Pins);
    }),
    ("prefs-narrow", [600.0, 600.0], false, |app| preferences(app, PreferencesPage::Mouse)),
    ("prefs-found", NORMAL, false, |app| {
        preferences(app, PreferencesPage::Appearance);
        app.shell.workspace.preferences.query = "zoom".into();
        app.shell.workspace.show_found_preference(0);
    }),
    ("prefs-files", NORMAL, false, |app| preferences(app, PreferencesPage::Files)),
    ("prefs-about-dark", NORMAL, true, |app| preferences(app, PreferencesPage::About)),
    ("prefs-small", SMALL, false, |app| preferences(app, PreferencesPage::Mouse)),
    ("keys-all", NORMAL, false, keys),
    ("keys-conflict-dark", NORMAL, true, |app| {
        keys(app);
        let w = &mut app.shell.workspace;
        w.begin_recording(Command::Import);
        w.record("cmd+J");
    }),
    ("keys-small", SMALL, false, keys),
];

fn plates(app: &mut App, count: usize) {
    let w = &mut app.shell.workspace;
    for index in 0..count {
        if index > 0 {
            w.run(Command::NewPlate);
        }
        let shapes = [Command::AddCube, Command::AddTorus, Command::AddCone];
        w.run(shapes[index % 3]);
        w.scale(2.0);
    }
    w.run(Command::PreviousPlate);
    w.run(Command::Slice);
}

/// One of everything that the list of objects can show.
fn rich(app: &mut App) {
    let w = &mut app.shell.workspace;
    w.add_filament();
    w.set_color(1, [0xE0, 0x7A, 0x2F], None);
    w.run(Command::AddCube);
    w.scale(1.5);
    let bracket = w.document().objects[0].id;
    w.rename_object(bracket, "Bracket");
    w.add_part(bracket, PartKind::Modifier, Shape::Cylinder);
    let part = w.document().objects[0].parts[1].id;
    w.set_setting(&Target::Part(part), "sparse_infill.density", Some("60"), None);
    w.run(Command::AddTorus);
    w.scale(2.0);
    w.set_filament(1);
    let gear = w.document().objects[1].id;
    w.rename_object(gear, "Spur gear with a long name that does not fit.stl");
    w.run(Command::AddCylinder);
    w.run(Command::Duplicate);
    w.run(Command::Duplicate);
    w.run(Command::AddCone);
    w.run(Command::TogglePrintable);
    w.run(Command::AddSphere);
    let ball = w.document().objects.iter().last().expect("a sphere").id;
    w.set_setting(&Target::Objects(vec![ball]), "wall.loops", Some("5"), None);
    let away = DAffine3::from_translation(DVec3::X * 300.0);
    w.transform_selection("Move", None, false, |place| away * place.transform);
    w.run(Command::NewPlate);
    w.run(Command::AddCube);
    w.run(Command::PreviousPlate);
    w.select_object(bracket, false);
    w.notes.clear();
}

fn many(app: &mut App, count: usize) {
    let w = &mut app.shell.workspace;
    w.run(Command::AddCube);
    w.edit("Many", None, |document| {
        let first = document.objects[0].clone();
        for index in 1..count {
            let mut object = (*first).clone();
            object.name = format!("Bracket {index}");
            document.insert(object);
        }
    });
}

fn wide(app: &mut App, width: f32) {
    rich(app);
    app.shell.workspace.prefs.layout.prepare.left.width = width;
}

fn colored_by(app: &mut App, mode: ColorMode) {
    toolpaths(app);
    settle_result(app);
    app.shell.workspace.color_by(mode);
}

fn preferences(app: &mut App, page: PreferencesPage) {
    model(app);
    app.shell.workspace.show_preferences(page);
}

fn keys(app: &mut App) {
    preferences(app, PreferencesPage::Shortcuts);
}

pub fn has(name: &str) -> bool {
    SCREENS.iter().any(|screen| screen.0 == name)
}

type Window = Harness<'static, App>;

fn center(harness: &Window, role: Role, label: &str) -> Pos2 {
    let found = harness.query_all_by_role(role).find(|node| {
        use egui_kittest::kittest::NodeT;
        node.accesskit_node().label().is_some_and(|it| it.starts_with(label))
    });
    found.unwrap_or_else(|| panic!("no {label}")).rect().center()
}

fn press(harness: &mut Window, at: Pos2, button: PointerButton) {
    harness.hover_at(at);
    harness.run_steps(2);
    for pressed in [true, false] {
        harness.event(Event::PointerButton { pos: at, button, pressed, modifiers: Modifiers::NONE });
        harness.run_steps(2);
    }
    harness.run_steps(6);
}

/// What takes a hand.
pub fn act(name: &str, harness: &mut Window) {
    harness.run_steps(10);
    let (left, right) = (PointerButton::Primary, PointerButton::Secondary);
    match name {
        "left-plates-rename" => {
            let plate = harness.state().shell.workspace.plate();
            let w = &mut harness.state_mut().shell.workspace;
            w.begin_renaming(rslicer_app::state::tree::Renamed::Plate(plate));
        }
        "left-plates-menu" => {
            let at = center(harness, Role::Tab, "Plate 2");
            press(harness, at, right);
        }
        "left-plates-slicing" => {
            harness.state_mut().shell.workspace.run(Command::Slice);
            harness.run_steps(1);
            return;
        }
        // Such a small window folds it.
        "left-scaled" => harness.state_mut().shell.workspace.run(Command::LeftPanel),
        "left-objects-hover" => {
            let at = center(harness, Role::TreeItem, "Spur");
            harness.hover_at(at);
        }
        "left-objects-menu" => {
            let at = center(harness, Role::TreeItem, "Bracket");
            press(harness, at, right);
        }
        "left-objects-swatch-dark" => {
            let at = center(harness, Role::Button, "Filament 2");
            press(harness, at, left);
        }
        "left-objects-drag" | "left-objects-to-plate" => {
            let from = center(harness, Role::TreeItem, "Spur");
            let to = if name.ends_with("drag") {
                center(harness, Role::TreeItem, "Bracket") - vec2(0.0, 8.0)
            } else {
                center(harness, Role::Tab, "Plate 2")
            };
            harness.hover_at(from);
            harness.run_steps(2);
            harness.drag_at(from);
            harness.run_steps(1);
            for step in 1..=8 {
                harness.hover_at(from.lerp(to, step as f32 / 8.0));
                harness.run_steps(1);
            }
        }
        "left-objects-rename" => harness.state_mut().shell.workspace.run(Command::Rename),
        "legend-hidden" => {
            let at = center(harness, Role::CheckBox, "Sparse infill");
            press(harness, at, left);
        }
        "legend-more-dark" => {
            let at = harness.query_all_by_role(Role::Button).find(|node| {
                use egui_kittest::kittest::NodeT;
                node.accesskit_node().label().is_some_and(|it| it.ends_with(" more"))
            });
            if let Some(at) = at.map(|node| node.rect().center()) {
                press(harness, at, left);
            }
        }
        "legend-stale-dark" => {
            harness.state_mut().shell.workspace.set_setting(&Target::Print, "wall.loops", Some("4"), None);
        }
        "palette-used-dark" => {
            harness.key_press(egui::Key::Enter);
            harness.run_steps(10);
            harness.state_mut().shell.open_palette("");
        }
        "palette-keys" => {
            harness.key_press_modifiers(Modifiers::ALT, egui::Key::Enter);
            harness.run_steps(3);
            harness.key_press_modifiers(Modifiers::COMMAND, egui::Key::S);
        }
        "keys-conflict-dark" => {
            let at = harness.get_all_by_label_contains("Open project or model").last().expect("a row");
            let at = at.rect().center();
            press(harness, at, left);
            harness.run_steps(3);
            harness.key_press_modifiers(Modifiers::COMMAND, egui::Key::S);
        }
        "menu-view" | "menu-object-dark" => {
            harness.state_mut().shell.menu_button = true;
            harness.run_steps(3);
            let at = center(harness, Role::Button, "Menu");
            press(harness, at, left);
            let menu = if name == "menu-view" { "View" } else { "Object" };
            let at = harness.get_all_by_label(menu).last().expect("a menu").rect().center();
            press(harness, at, left);
        }
        _ => {}
    }
    harness.run_steps(4);
}
