//! The inspector in Prepare and Preview: what to print with, the settings, the result, and the pages on top of them.

use std::time::Duration;

use egui::accesskit::Role;
use egui::{Event, Key, Modifiers, Vec2};
use egui_kittest::kittest::NodeT as _;
use rslicer_app::state::guide::dials::Dial;
use rslicer_app::state::settings_view::Tier;
use rslicer_app::state::stage::Side;

use super::*;

/// High enough for all of a popover, and for long lists.
const TALL: [f32; 2] = [1200.0, 1100.0];

pub const SCREENS: &[Screen] = &[
    ("in-setup", TALL, false, set_up),
    ("in-setup-dark", TALL, true, set_up),
    ("in-printer", TALL, false, set_up),
    ("in-printer-dark", TALL, true, set_up),
    ("in-printer-many", TALL, false, |app| {
        set_up(app);
        let w = &mut app.shell.workspace;
        for name in
            ["Upstairs", "The very old printer in the back of the workshop", "Office", "School", "Lab"]
        {
            w.add_printer(&parse_key(P1S).unwrap(), Some(name), &Default::default());
        }
        w.notes.clear();
    }),
    ("in-filament", TALL, false, set_up),
    ("in-filament-dark", TALL, true, set_up),
    ("in-filament-none", TALL, false, set_up),
    ("in-quality", TALL, false, set_up),
    ("in-quality-dark", TALL, true, set_up),
    ("in-filaments-6", NORMAL, false, |app| filaments(app, 6)),
    ("in-filaments-16-dark", NORMAL, true, |app| filaments(app, 16)),
    ("in-filaments-16-scope", NORMAL, false, |app| {
        filaments(app, 16);
        app.shell.workspace.show_scope(Scope::Filament, 3);
    }),
    ("in-loaded", NORMAL, false, |app| {
        filaments(app, 3);
        spools(app);
        app.shell.workspace.set_color(2, [0x8a, 0x3f, 0xb8], None);
    }),
    ("in-names", NORMAL, false, |app| {
        set_up(app);
        let w = &mut app.shell.workspace;
        let name = "The very old printer in the back of the workshop";
        w.add_printer(&parse_key(P1S).unwrap(), Some(name), &Default::default());
        w.set_setting(&Target::Filament(0), "temperature.nozzle", Some("245"), None);
        let name = "Dried engineering filament with a rather long name";
        w.save_preset(Scope::Filament, 0, Some((name, Offered::Model)));
        w.notes.clear();
    }),
    ("in-dials", TALL, false, dials),
    ("in-dials-dark", TALL, true, dials),
    ("in-dials-280", TALL, false, |app| {
        dials(app);
        app.shell.workspace.resize_panel(Side::Inspector, 280.0);
    }),
    ("in-dials-480", TALL, false, |app| {
        dials(app);
        app.shell.workspace.resize_panel(Side::Inspector, 480.0);
    }),
    ("in-dials-compact", TALL, false, |app| {
        dials(app);
        app.shell.workspace.prefs.density = Density::Compact;
    }),
    ("in-pinned", TALL, false, pinned),
    ("in-pinned-menu-dark", TALL, true, pinned),
    ("in-object", TALL, false, object),
    ("in-object-dark", TALL, true, object),
    ("in-object-menu", NORMAL, false, object),
    ("in-all", TALL, false, |app| all(app, Scope::Print)),
    ("in-all-dark", TALL, true, |app| all(app, Scope::Print)),
    ("in-all-280", TALL, false, |app| {
        all(app, Scope::Print);
        app.shell.workspace.resize_panel(Side::Inspector, 280.0);
    }),
    ("in-all-filament", TALL, false, |app| all(app, Scope::Filament)),
    ("in-all-printer", TALL, false, |app| all(app, Scope::Printer)),
    ("in-pictures", TALL, false, |app| reveal(app, "sparse_infill.pattern")),
    ("in-pictures-all", TALL, false, |app| reveal(app, "sparse_infill.pattern")),
    ("in-pictures-all-dark", TALL, true, |app| reveal(app, "sparse_infill.pattern")),
    ("in-pictures-seam", TALL, false, |app| reveal(app, "seam.position")),
    ("in-pictures-support", TALL, false, |app| reveal(app, "support.style")),
    ("in-pictures-support-all", TALL, false, |app| reveal(app, "support.style")),
    ("in-pictures-brim", TALL, false, |app| reveal(app, "brim.type")),
    ("in-pictures-brim-all", TALL, false, |app| {
        reveal(app, "brim.type");
    }),
    ("in-pictures-ironing", TALL, false, |app| reveal(app, "ironing.type")),
    ("in-pictures-top-all", TALL, false, |app| reveal(app, "top_surface.pattern")),
    ("in-search", NORMAL, false, |app| find(app, "stringing")),
    ("in-search-key-dark", NORMAL, true, |app| find(app, "sparse_infill.density")),
    ("in-search-none", NORMAL, false, |app| find(app, "xyzzy")),
    ("in-changed", NORMAL, false, changed),
    ("in-changed-menu-dark", NORMAL, true, changed),
    ("in-save", NORMAL, false, |app| {
        changed(app);
        app.shell.workspace.show(Surface::Page(InspectorPage::SavePreset(Scope::Print, 0)));
    }),
    ("in-from", NORMAL, false, |app| {
        changed(app);
        let id = rslicer_config::keys::WALL_LOOPS.id;
        app.shell.workspace.show(Surface::Page(InspectorPage::Provenance(Target::Print, id)));
    }),
    ("in-explain", NORMAL, false, dials),
    ("in-explain-dark", NORMAL, true, dials),
    ("in-code", NORMAL, false, |app| {
        set_up(app);
        let id = rslicer_config::OptionId::from_name("gcode.start").expect("a setting");
        app.shell.workspace.show(Surface::Page(InspectorPage::Text(Target::Printer, id)));
    }),
    ("in-code-large", NORMAL, false, |app| {
        set_up(app);
        let id = rslicer_config::OptionId::from_name("gcode.start").expect("a setting");
        app.shell.workspace.show(Surface::Page(InspectorPage::Text(Target::Printer, id)));
    }),
    ("in-outline-dark", NORMAL, true, |app| {
        set_up(app);
        let id = rslicer_config::OptionId::from_name("bed.printable_area").expect("a setting");
        app.shell.workspace.show(Surface::Page(InspectorPage::Text(Target::Printer, id)));
    }),
    ("in-problem", NORMAL, false, problems),
    ("in-problems", NORMAL, false, |app| {
        problems(app);
        app.shell.workspace.show(Surface::Page(InspectorPage::Problems));
    }),
    ("in-problems-dark", NORMAL, true, |app| {
        problems(app);
        app.shell.workspace.show(Surface::Page(InspectorPage::Problems));
    }),
    ("in-result", TALL, false, result),
    ("in-result-dark", TALL, true, result),
    ("in-result-280", TALL, false, |app| {
        result(app);
        app.shell.workspace.resize_panel(Side::Inspector, 280.0);
    }),
    ("in-result-stale", TALL, false, stale),
    ("in-result-stale-dark", TALL, true, stale),
    ("in-result-slicing", TALL, false, |app| {
        result(app);
        app.shell.workspace.show(Surface::Place(Place::Preview));
    }),
    ("in-result-file", NORMAL, false, open_gcode),
    ("in-result-none", NORMAL, false, |app| {
        app.shell.workspace.run(Command::NewPlate);
        app.shell.workspace.show(Surface::Place(Place::Preview));
    }),
    ("in-small", SMALL, false, |app| {
        changed(app);
        app.shell.workspace.settings.changed_only = false;
    }),
    ("in-scaled", [1800.0, 1200.0], false, |app| {
        dials(app);
        app.shell.workspace.prefs.scale = 2.0;
    }),
];

pub fn has(name: &str) -> bool {
    name.starts_with("in-") && SCREENS.iter().any(|screen| screen.0 == name)
}

pub fn connections(screen: &str) -> Option<Vec<PrinterConfig>> {
    let one = |id: &str, name: &str| pretend::config(id, name);
    matches!(screen, "in-loaded" | "in-result" | "in-result-dark").then(|| vec![one("idle", "Workshop P1S")])
}

/// The colors that the pretend printer holds.
fn spools(app: &mut App) {
    let w = &mut app.shell.workspace;
    w.set_color(0, [0x2b, 0x8c, 0x5a], None);
    w.set_color(1, [0xe8, 0x4a, 0x27], None);
    w.run(Command::Deselect);
}

fn filaments(app: &mut App, count: usize) {
    model(app);
    let w = &mut app.shell.workspace;
    while w.document().filament_count() < count {
        w.add_filament();
    }
    w.run(Command::Deselect);
    w.notes.clear();
}

fn set(w: &mut Workspace, target: &Target, values: &[(&str, &str)]) {
    for (name, value) in values {
        w.set_setting(target, name, Some(value), None);
    }
}

fn dials(app: &mut App) {
    model(app);
    let w = &mut app.shell.workspace;
    w.run(Command::Deselect);
    // No recipe has these together.
    set(w, &Target::Print, &[("wall.loops", "5"), ("sparse_infill.density", "23%")]);
    w.toggle_dial(Dial::Strength);
    w.toggle_dial(Dial::Surface);
}

fn pinned(app: &mut App) {
    dials(app);
    let w = &mut app.shell.workspace;
    w.toggle_dial(Dial::Surface);
    for name in ["temperature.nozzle", "wall.loops", "layer.height", "retraction.length"] {
        w.toggle_pinned(rslicer_app::state::catalogue::catalogue().get(name).expect("a setting"));
    }
}

fn object(app: &mut App) {
    model(app);
    let w = &mut app.shell.workspace;
    let target = w.print_target();
    set(w, &target, &[("wall.loops", "4"), ("sparse_infill.pattern", "cubic")]);
    w.toggle_dial(Dial::Strength);
}

fn all(app: &mut App, scope: Scope) {
    dials(app);
    let w = &mut app.shell.workspace;
    set(w, &Target::Filament(0), &[("temperature.nozzle", "231")]);
    w.show_scope(scope, 0);
}

fn reveal(app: &mut App, name: &str) {
    model(app);
    let w = &mut app.shell.workspace;
    w.run(Command::Deselect);
    w.show_tier(Tier::All);
    w.show_setting(rslicer_config::OptionId::from_name(name).expect("a setting"));
}

fn find(app: &mut App, query: &str) {
    model(app);
    app.shell.workspace.run(Command::Deselect);
    app.shell.find_setting(query);
}

fn changed(app: &mut App) {
    set_up(app);
    let w = &mut app.shell.workspace;
    set(w, &Target::Print, &[("wall.loops", "5"), ("layer.height", "0.24"), ("seam.position", "back")]);
    set(w, &Target::Filament(1), &[("temperature.nozzle", "231")]);
    w.settings.changed_only = true;
}

fn problems(app: &mut App) {
    app.shell.workspace.run(Command::AddCube);
    let w = &mut app.shell.workspace;
    w.transform_selection("Move", None, false, |placed| {
        glam::DAffine3::from_translation(glam::DVec3::Z * 20.0) * placed.transform
    });
    w.run(Command::AddSphere);
    w.run(Command::Deselect);
    set(w, &Target::Print, &[("layer.height", "0.5")]);
}

fn result(app: &mut App) {
    model(app);
    spools(app);
    let w = &mut app.shell.workspace;
    w.run(Command::Deselect);
    set(w, &Target::Print, &[("sparse_infill.density", "60%"), ("wall.loops", "3")]);
    w.run(Command::Slice);
    settle_result(app);
}

fn stale(app: &mut App) {
    result(app);
    let w = &mut app.shell.workspace;
    set(w, &Target::Print, &[("layer.height", "0.24"), ("wall.loops", "2")]);
}

/// The last control in reading order that is called so: those of the inspector come after those of the stage.
fn press(harness: &mut Harness<'_, App>, label: &str) {
    let found =
        harness.query_all_by(|node| node.label().is_some_and(|it| it == label || it.starts_with(label)));
    found.last().unwrap_or_else(|| panic!("no {label}")).click();
    harness.run_steps(4);
}

pub fn act(name: &str, harness: &mut Harness<'_, App>) {
    harness.run_steps(6);
    if connections(name).is_some() {
        // Nothing connects before somebody looks.
        let place = harness.state().shell.workspace.stage().place();
        harness.state_mut().shell.workspace.show(Surface::Place(Place::Printers));
        for _ in 0..60 {
            std::thread::sleep(Duration::from_millis(20));
            harness.step();
        }
        harness.state_mut().shell.workspace.show(Surface::Place(place));
        harness.run_steps(20);
    }
    if name == "in-result-slicing" {
        let w = &mut harness.state_mut().shell.workspace;
        set(w, &Target::Print, &[("layer.height", "0.08"), ("sparse_infill.pattern", "gyroid")]);
        w.run(Command::Slice);
        for _ in 0..8 {
            std::thread::sleep(Duration::from_millis(25));
            harness.step();
        }
    }
    let opens = match name.trim_end_matches("-dark") {
        "in-printer" | "in-printer-many" => "Printer: ",
        "in-filament" | "in-filament-none" => "Filament 2: ",
        "in-quality" => "More: Quality",
        "in-object-menu" => "More about settings",
        "in-changed-menu" => "Save",
        "in-code-large" => "Open larger",
        _ => "",
    };
    if !opens.is_empty() {
        press(harness, opens);
    }
    if name == "in-filament-none" {
        harness.event(Event::Text("unobtainium".into()));
        harness.run_steps(3);
    }
    if name.contains("-all") && name.contains("pictures") {
        let title = match name.trim_end_matches("-dark") {
            "in-pictures-support-all" => "Support style",
            "in-pictures-brim-all" => "Brim",
            "in-pictures-top-all" => "Top pattern",
            _ => "Infill pattern",
        };
        harness.run_steps(60);
        let wanted = format!("{title}: All ");
        let is_it = |node: &egui_kittest::Node<'_>| {
            node.accesskit_node().label().is_some_and(|label| label.starts_with(&wanted))
        };
        let found = harness.get_all_by_role(Role::Button).find(is_it);
        found.unwrap_or_else(|| panic!("no {title}")).click();
        harness.run_steps(4);
    }
    if name.contains("explain") {
        let at = harness.get_by_label("About Wall loops").rect().center();
        harness.hover_at(at);
        harness.run_steps(40);
    }
    if name.contains("pinned-menu") {
        let field =
            harness.get_all_by_role_and_label(Role::SpinButton, "Wall loops").next().expect("a field");
        field.focus();
        harness.run_steps(2);
        harness.key_press_modifiers(Modifiers::SHIFT, Key::F10);
        harness.run_steps(4);
    }
    if name == "in-all-printer" {
        let at = harness.get_by_label("Find a setting").rect().center() + Vec2::new(0.0, 300.0);
        harness.hover_at(at);
        harness.event(Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: Vec2::new(0.0, -500.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: Modifiers::NONE,
        });
        harness.run_steps(20);
    }
}
