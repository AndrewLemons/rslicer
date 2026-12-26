//! What stands over the scene: tools, the bar at the selection, view controls, layers and moves.

use egui::accesskit::Role;
use egui::{Event, Key, Modifiers, PointerButton, Pos2};
use rslicer_app::state::command::Command as C;

use super::*;

pub const SCREENS: &[Screen] = &[
    // The bar at the selection.
    ("stage-bar-one", LARGE, false, model),
    ("stage-bar-one-dark", LARGE, true, model),
    ("stage-bar-several", LARGE, false, several),
    ("stage-bar-several-small-dark", SMALL, true, several),
    ("stage-bar-part", LARGE, false, part),
    ("stage-bar-filament-dark", LARGE, true, model),
    ("stage-bar-align", LARGE, false, several),
    ("stage-bar-more", LARGE, false, model),
    ("stage-menu-object", LARGE, false, model),
    // Tools with a strip.
    ("stage-tool-move", LARGE, false, |app| tool(app, C::Move)),
    ("stage-scaled", [1800.0, 1200.0], false, |app| {
        app.shell.workspace.prefs.scale = 2.0;
        tool(app, C::Move);
    }),
    ("stage-tool-move-small-dark", SMALL, true, |app| tool(app, C::Move)),
    ("stage-tool-rotate-dark", LARGE, true, |app| tool(app, C::Rotate)),
    ("stage-tool-scale", LARGE, false, |app| tool(app, C::Scale)),
    ("stage-tool-scale-small", SMALL, false, |app| tool(app, C::Scale)),
    ("stage-tool-face-dark", LARGE, true, |app| tool(app, C::PlaceOnFace)),
    ("stage-tool-arrange", LARGE, false, |app| tool(app, C::Arrange)),
    ("stage-tool-arrange-small-dark", SMALL, true, |app| tool(app, C::Arrange)),
    ("stage-tool-orient", LARGE, false, |app| tool(app, C::Orient)),
    ("stage-tool-cut", LARGE, false, |app| tool(app, C::Cut)),
    ("stage-tool-cut-small-dark", SMALL, true, |app| tool(app, C::Cut)),
    ("stage-tool-cut-more", SMALL, false, |app| tool(app, C::Cut)),
    ("stage-tool-supports", LARGE, false, |app| painted(app, Medium::Supports)),
    ("stage-tool-supports-small", SMALL, false, |app| painted(app, Medium::Supports)),
    ("stage-tool-supports-more-dark", SMALL, true, |app| painted(app, Medium::Supports)),
    ("stage-tool-seam-dark", LARGE, true, |app| painted(app, Medium::Seam)),
    ("stage-tool-fuzzy", LARGE, false, |app| painted(app, Medium::Fuzzy)),
    ("stage-tool-color", LARGE, false, |app| painted(app, Medium::Color)),
    ("stage-tool-color-small-dark", SMALL, true, |app| painted(app, Medium::Color)),
    ("stage-tool-measure-none", LARGE, false, |app| tool(app, C::Measure)),
    ("stage-tool-heights", LARGE, false, |app| tool(app, C::LayerHeights)),
    ("stage-tool-heights-small-dark", SMALL, true, |app| tool(app, C::LayerHeights)),
    ("stage-tool-ears", LARGE, false, |app| tool(app, C::BrimEars)),
    ("stage-tool-text", LARGE, false, text),
    ("stage-tool-text-small-dark", SMALL, true, text),
    ("stage-tool-text-more", LARGE, false, text),
    ("stage-tool-simplify", LARGE, false, |app| tool(app, C::Simplify)),
    ("stage-tool-simplify-small-dark", SMALL, true, |app| tool(app, C::Simplify)),
    ("stage-tool-combine-dark", LARGE, true, |app| {
        several(app);
        app.shell.workspace.run(C::Combine);
    }),
    ("stage-tool-section", LARGE, false, |app| {
        tool(app, C::Section);
        app.shell.workspace.run(C::Move);
    }),
    ("stage-tool-section-small-dark", SMALL, true, |app| tool(app, C::Section)),
    // Handles.
    ("stage-gizmo-drag", LARGE, false, |app| tool(app, C::Move)),
    ("stage-gizmo-turn-dark", LARGE, true, |app| tool(app, C::Rotate)),
    ("stage-gizmo-size", LARGE, false, |app| tool(app, C::Scale)),
    ("stage-gizmo-typed", LARGE, false, |app| tool(app, C::Move)),
    ("stage-gizmo-typed-dark", LARGE, true, |app| tool(app, C::Rotate)),
    // The view.
    ("stage-views", LARGE, false, model),
    ("stage-overhangs", LARGE, false, model),
    ("stage-overhangs-dark", LARGE, true, model),
    ("stage-problems", LARGE, false, wrong),
    ("stage-problems-dark", LARGE, true, wrong),
    ("stage-plate-empty", LARGE, false, |app| {
        model(app);
        app.shell.workspace.run(C::NewPlate);
    }),
    ("stage-drop", LARGE, false, |_| {}),
    ("stage-drop-dark", LARGE, true, |_| {}),
    ("stage-drop-model", LARGE, false, model),
    ("stage-box", LARGE, false, |app| {
        model(app);
        app.shell.workspace.run(C::Deselect);
    }),
    // Toolpaths.
    ("stage-rule-5", NORMAL, false, |app| high(app, 5.0)),
    ("stage-rule-32", NORMAL, false, |app| high(app, 32.0)),
    ("stage-rule-250-dark", NORMAL, true, |app| high(app, 250.0)),
    ("stage-rule-single", NORMAL, false, |app| high(app, 32.0)),
    ("stage-playing", LARGE, false, toolpaths),
    ("stage-playing-dark", LARGE, true, toolpaths),
    ("stage-line", LARGE, false, toolpaths),
    ("stage-code", LARGE, false, toolpaths),
    ("stage-code-small-dark", SMALL, true, toolpaths),
    ("stage-stale", LARGE, false, toolpaths),
    ("stage-slicing", LARGE, false, model),
    ("stage-slicing-dark", LARGE, true, model),
    // Tastes.
    ("stage-compact-opaque-dark", LARGE, true, |app| {
        tool(app, C::Scale);
        let prefs = &mut app.shell.workspace.prefs;
        (prefs.density, prefs.reduce_transparency) = (Density::Compact, true);
    }),
];

pub fn has(name: &str) -> bool {
    name.starts_with("stage-")
}

fn tool(app: &mut App, command: Command) {
    model(app);
    let w = &mut app.shell.workspace;
    if command == Command::Orient || command == Command::Arrange {
        w.run(Command::SelectAll);
    }
    w.run(command);
    settle_work(app);
    app.shell.workspace.notes.clear();
}

fn several(app: &mut App) {
    model(app);
    app.shell.workspace.run(Command::SelectAll);
}

fn part(app: &mut App) {
    model(app);
    let w = &mut app.shell.workspace;
    let object = w.document().objects[2].clone();
    w.select_part(object.parts[1].id);
}

fn text(app: &mut App) {
    app.shell.workspace.run(Command::AddCube);
    app.shell.workspace.scale(3.0);
    write(app, "rslicer");
    settle_work(app);
}

/// One object hangs over the edge, and one stands in another.
fn wrong(app: &mut App) {
    model(app);
    let w = &mut app.shell.workspace;
    let copies: Vec<_> = w.document().instances().map(|(_, copy)| copy.id).collect();
    for (copy, by) in [(copies[0], DVec3::new(140.0, 0.0, 0.0)), (copies[2], DVec3::new(24.0, 6.0, 0.0))] {
        w.select([copy], false);
        w.transform_selection("Move", None, false, |p| DAffine3::from_translation(by) * p.transform);
    }
    w.run(Command::Deselect);
}

/// A plate of cylinders of this height, sliced.
fn high(app: &mut App, height: f64) {
    let w = &mut app.shell.workspace;
    w.run(Command::AddCylinder);
    let is = f64::from(w.selection_bounds().size().z);
    w.transform_selection("Scale", None, true, |p| {
        p.about_center(DMat3::from_diagonal(DVec3::new(1.5, 1.5, height / is)))
    });
    w.run(Command::Deselect);
    w.run(Command::Slice);
}

type App_ = Harness<'static, App>;

fn secondary(harness: &mut App_, at: Pos2) {
    harness.hover_at(at);
    harness.run_steps(2);
    for pressed in [true, false] {
        let (button, modifiers) = (PointerButton::Secondary, Modifiers::NONE);
        harness.event(Event::PointerButton { pos: at, button, pressed, modifiers });
    }
    harness.run_steps(4);
}

/// Where the middle of the selection is on the screen.
fn middle(harness: &mut App_) -> Pos2 {
    let at = harness.state().shell.workspace.selection_bounds().center();
    harness.state_mut().shell.viewport().on_screen(at).expect("in view")
}

/// Drags a handle from `from` by `by`, and does not let go.
fn drag(harness: &mut App_, from: Pos2, by: egui::Vec2) {
    harness.hover_at(from);
    harness.run_steps(3);
    harness.drag_at(from);
    harness.run_steps(2);
    for step in 1..=6 {
        harness.hover_at(from + by * step as f32 / 6.0);
        harness.run_steps(2);
    }
}

pub fn act(name: &str, harness: &mut App_) {
    harness.run_steps(40);
    if name.contains("rule")
        || name.contains("playing")
        || name.contains("stage-code")
        || name == "stage-line"
        || name == "stage-stale"
    {
        settle_result(harness.state_mut());
        harness.run_steps(40);
    }
    let press = |harness: &mut App_, label: &str| {
        harness.get_by_role_and_label(Role::Button, label).click();
        harness.run_steps(6);
    };
    match name.trim_end_matches("-dark") {
        "stage-bar-filament" => press(harness, "Filament of the selection"),
        "stage-bar-align" => press(harness, "Align"),
        "stage-bar-more" => press(harness, "More for the selection"),
        "stage-menu-object" => {
            let at = middle(harness);
            secondary(harness, at);
        }
        "stage-tool-cut-more" | "stage-tool-supports-more" | "stage-tool-text-more" => {
            press(harness, "All options");
        }
        "stage-gizmo-drag" => {
            let at = middle(harness);
            drag(harness, at + vec2(55.0, 12.0), vec2(70.0, 12.0));
        }
        "stage-gizmo-turn" => {
            let at = middle(harness);
            drag(harness, at + vec2(0.0, 40.0), vec2(40.0, 0.0));
        }
        "stage-gizmo-size" => {
            let at = middle(harness);
            drag(harness, at - vec2(0.0, 40.0), vec2(0.0, -40.0));
        }
        "stage-gizmo-typed" => {
            for key in ["4", "2", ".", "5"] {
                harness.event(Event::Text(key.into()));
                harness.run_steps(2);
            }
        }
        "stage-overhangs" => {
            for command in [Command::Overhangs, Command::ViewFront] {
                harness.state_mut().shell.workspace.run(command);
                harness.run_steps(40);
            }
        }
        "stage-views" => press(harness, "Views"),
        "stage-drop" | "stage-drop-model" => {
            let file = egui::HoveredFile { path: Some("bracket.stl".into()), ..Default::default() };
            harness.input_mut().hovered_files.push(file);
        }
        "stage-box" => {
            harness.event(Event::ModifiersChanged(Modifiers::SHIFT));
            drag(harness, Pos2::new(430.0, 330.0), vec2(420.0, 260.0));
        }
        "stage-rule-32" => harness.state_mut().shell.workspace.show_layers([40, 110]),
        "stage-rule-single" => harness.state_mut().shell.workspace.show_layers([80, 80]),
        "stage-rule-250" => {
            harness.state_mut().shell.workspace.show_layers([0, 700]);
            harness.run_steps(2);
            let at = harness.get_by_role_and_label(Role::Slider, "Top layer").rect().center();
            harness.hover_at(at);
        }
        "stage-playing" => {
            let w = &mut harness.state_mut().shell.workspace;
            w.show_layers([0, 30]);
            w.show_moves(300);
            w.play_at(0.5);
            w.toggle_playing();
            harness.run_steps(2);
        }
        "stage-line" => {
            let w = &mut harness.state_mut().shell.workspace;
            w.show_layers([0, 30]);
            let shown = w.layers_on_show().expect("sliced");
            let place = shown.sliced.toolpath.position(shown.moves.start + 100).expect("a move");
            let place = place + w.plate_origin(w.plate());
            let at = harness.state_mut().shell.viewport().on_screen(place).expect("in view");
            harness.hover_at(at);
            harness.run_steps(60);
        }
        "stage-code" | "stage-code-small" => {
            let w = &mut harness.state_mut().shell.workspace;
            w.show_layers([0, 30]);
            w.show_moves(80);
            w.run(Command::GcodeText);
        }
        "stage-stale" => {
            let w = &mut harness.state_mut().shell.workspace;
            w.prefs.auto_slice = false;
            w.set_setting(&Target::Print, "wall.loops", Some("5"), None);
        }
        "stage-slicing" => {
            harness.state_mut().shell.workspace.run(Command::Slice);
            for _ in 0..40 {
                harness.step();
                let w = &harness.state().shell.workspace;
                if w.slicing_progress(w.plate()).is_some_and(|p| p.fraction.is_some_and(|f| f > 0.2)) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(3));
            }
        }
        _ => {}
    }
    if name.contains("typed") {
        harness.key_press(Key::Tab);
        harness.event(Event::Text("-7".into()));
        harness.run_steps(3);
    }
}
