//! Drives the whole window without a screen: names for assistive technology, the keyboard, small sizes.

mod arguments;
mod audit;
mod calibration;
mod frame;
mod graphics;
mod inspector;
mod late;
mod left;
mod presets;
mod printers;
mod rest;
mod stage;
mod trust;
mod typography;

use late::has;
use std::sync::Arc;
use std::time::Duration;

use egui::accesskit::Role;
use egui::{Key, Modifiers, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use rslicer_app::app::{App, Services};
use rslicer_app::printers::pretend::{self, Pretend};
use rslicer_app::state::command::Command;
use rslicer_app::state::prefs::{Prefs, parse_key};
use rslicer_app::state::shelf::Shelf;
use rslicer_app::state::stage::{InspectorPage, LibraryTab, Place, Sheet, Surface};
use rslicer_app::state::workspace::Workspace;
use rslicer_device::MemorySecretStore;
use rslicer_presets::{Kind, PresetKey};

const X1C: &str = "rslicer:bambu/x1-carbon";
const P1S: &str = "rslicer:bambu/p1s";

fn key(text: &str) -> PresetKey {
    parse_key(text).unwrap()
}

fn window(width: f32, height: f32) -> Harness<'static, App> {
    let printer = X1C.into();
    window_with(width, height, Prefs { printer, ..Prefs::default() })
}

fn window_with(width: f32, height: f32, prefs: Prefs) -> Harness<'static, App> {
    let mut harness = Harness::builder()
        .with_size(vec2(width, height))
        .with_os(egui::os::OperatingSystem::Mac)
        .with_max_steps(64)
        .wgpu()
        .build_eframe(|cc| {
            let services = Services {
                shelf: Shelf::temporary(rslicer_library::official()).unwrap(),
                network: Arc::new(Pretend),
                secrets: Arc::new(MemorySecretStore::default()),
            };
            App::new(cc, services, prefs, None).expect("the app starts")
        });
    settle(&mut harness);
    harness
}

fn settle(harness: &mut Harness<'static, App>) {
    for _ in 0..2000 {
        harness.step();
        let shell = &mut harness.state_mut().shell;
        if shell.workspace.is_idle() && shell.viewport().is_settled() {
            harness.run_steps(3);
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("the window never came to rest");
}

fn workspace<'a>(harness: &'a mut Harness<'static, App>) -> &'a mut Workspace {
    &mut harness.state_mut().shell.workspace
}

/// Presses keys the way a person does, one frame each.
fn press(harness: &mut Harness<'static, App>, modifiers: Modifiers, key: Key) {
    harness.key_press_modifiers(modifiers, key);
    harness.run_steps(3);
}

fn unnamed(harness: &Harness<'static, App>) -> Vec<String> {
    let controls = [
        Role::Button,
        Role::CheckBox,
        Role::ComboBox,
        Role::MenuItem,
        Role::RadioButton,
        Role::Slider,
        Role::SpinButton,
        Role::Switch,
        Role::Tab,
        Role::TextInput,
        Role::TreeItem,
    ];
    let nodes: Vec<_> = harness
        .root()
        .children_recursive()
        .filter(|n| controls.contains(&n.accesskit_node().role()))
        .collect();
    assert!(nodes.len() > 15, "only {} controls are exposed", nodes.len());
    nodes
        .into_iter()
        .filter(|n| n.accesskit_node().label().is_none_or(|l| l.trim().is_empty()))
        .map(|n| format!("{n:?}"))
        .collect()
}

#[test]
fn every_control_has_a_name() {
    let mut harness = window(1200.0, 780.0);
    assert_eq!(unnamed(&harness), Vec::<String>::new(), "welcome");
    workspace(&mut harness).run(Command::AddCube);
    workspace(&mut harness).run(Command::Move);
    settle(&mut harness);
    assert_eq!(unnamed(&harness), Vec::<String>::new(), "model");
    for surface in [
        Surface::Place(Place::Printers),
        Surface::Sheet(Sheet::Calibrate),
        Surface::Sheet(Sheet::Library(LibraryTab::Printers)),
        Surface::Sheet(Sheet::Library(LibraryTab::Libraries)),
        Surface::Sheet(Sheet::Preferences),
    ] {
        let name = format!("{surface:?}");
        harness.state_mut().shell.workspace.show(surface);
        harness.run_steps(3);
        assert_eq!(unnamed(&harness), Vec::<String>::new(), "{name}");
    }
    workspace(&mut harness).show(Surface::Place(Place::Prepare));
    workspace(&mut harness).run(Command::Slice);
    settle(&mut harness);
    assert!(workspace(&mut harness).shows_toolpaths());
    assert_eq!(unnamed(&harness), Vec::<String>::new(), "toolpaths");
}

#[test]
fn the_first_run_asks_for_the_printer() {
    let mut harness = window_with(1200.0, 780.0, Prefs::default());
    harness.get_by_role_and_label(Role::Dialog, "Choose your printer");
    harness.get_by_label("Find a printer").focus();
    harness.run_steps(2);
    harness.event(egui::Event::Text("x1 carbon".into()));
    harness.run_steps(6);
    assert_eq!(unnamed(&harness), Vec::<String>::new());
    harness.get_by_role_and_label(Role::Button, "Bambu Lab X1 Carbon").click();
    harness.run_steps(3);
    harness.get_by_label("Use this printer").click();
    settle(&mut harness);
    let w = workspace(&mut harness);
    assert_eq!(w.prefs.printer, "my:x1-carbon", "it is one of the user's own from now on");
    assert_eq!((w.printer_name().as_str(), w.printer_model().as_str()), ("X1 Carbon", "Bambu Lab X1 Carbon"));
    assert!(harness.query_by_label("Use this printer").is_none());
}

#[test]
fn the_first_run_needs_no_mouse() {
    let mut harness = window_with(900.0, 600.0, Prefs::default());
    harness.run_steps(4);
    // The search has the focus from the start.
    harness.event(egui::Event::Text("prusa mk4s".into()));
    harness.run_steps(4);
    press(&mut harness, Modifiers::NONE, Key::Enter);
    harness.run_steps(4);
    harness.get_by_role_and_label(Role::Button, "Use this printer");
    // One step back, and on again.
    harness.get_by_role_and_label(Role::Button, "Back").focus();
    harness.run_steps(2);
    press(&mut harness, Modifiers::NONE, Key::Enter);
    harness.run_steps(4);
    assert!(harness.query_by_label("Use this printer").is_none());
    press(&mut harness, Modifiers::NONE, Key::Enter);
    harness.run_steps(4);
    press(&mut harness, Modifiers::NONE, Key::Enter);
    settle(&mut harness);
    assert_eq!(workspace(&mut harness).printer_model(), "Prusa MK4S");
    assert!(harness.query_by_role(Role::Dialog).is_none(), "the empty stage waits for a model");
}

#[test]
fn a_question_is_answered_with_the_keyboard() {
    let mut harness = window(1200.0, 780.0);
    workspace(&mut harness).run(Command::AddCube);
    settle(&mut harness);
    workspace(&mut harness).run(Command::New);
    harness.run_steps(4);
    // What is dropped meanwhile does not get in between.
    workspace(&mut harness).take_dropped(&["other.stl".into()], None);
    press(&mut harness, Modifiers::NONE, Key::Escape);
    assert!(!workspace(&mut harness).is_asking());
    assert_eq!(workspace(&mut harness).document().objects.len(), 1);
    workspace(&mut harness).run(Command::New);
    harness.run_steps(4);
    let focus = |harness: &Harness<'static, App>| {
        let is_it = |node: &egui_kittest::kittest::AccessKitNode<'_>| node.is_focused();
        harness.query_by(is_it).and_then(|node| node.accesskit_node().label()).unwrap_or_default()
    };
    assert_eq!(focus(&harness), "Save and start new", "the safe way");
    // Backward past "Cancel" to the one that loses something.
    for _ in 0..6 {
        if focus(&harness) != "Start without saving" {
            press(&mut harness, Modifiers::NONE, Key::Tab);
        }
    }
    press(&mut harness, Modifiers::NONE, Key::Enter);
    settle(&mut harness);
    assert!(workspace(&mut harness).document().objects.is_empty());
}

#[test]
fn the_keyboard_is_enough() {
    let mut harness = window(1200.0, 780.0);
    workspace(&mut harness).run(Command::AddCube);
    settle(&mut harness);
    press(&mut harness, Modifiers::COMMAND, Key::D);
    settle(&mut harness);
    assert_eq!(workspace(&mut harness).document().instances().count(), 2);
    press(&mut harness, Modifiers::COMMAND, Key::Z);
    assert_eq!(workspace(&mut harness).document().instances().count(), 1);

    press(&mut harness, Modifiers::COMMAND, Key::Num2);
    settle(&mut harness);
    let w = workspace(&mut harness);
    assert!(w.shows_toolpaths() && w.is_sliced(w.plate()), "Preview slices");
    press(&mut harness, Modifiers::COMMAND, Key::Num3);
    assert!(has(&harness, "Add a printer"));
    press(&mut harness, Modifiers::COMMAND, Key::Num1);
    assert!(!workspace(&mut harness).shows_toolpaths());

    // The palette runs what it finds.
    press(&mut harness, Modifiers::COMMAND, Key::K);
    harness.event(egui::Event::Text("add sphere".into()));
    harness.run_steps(3);
    press(&mut harness, Modifiers::NONE, Key::Enter);
    settle(&mut harness);
    assert_eq!(workspace(&mut harness).document().objects.len(), 2);
}

#[test]
fn typing_in_a_field_does_not_run_commands() {
    let mut harness = window(1200.0, 780.0);
    workspace(&mut harness).run(Command::AddCube);
    settle(&mut harness);
    press(&mut harness, Modifiers::COMMAND, Key::F);
    for (key, text) in [(Key::M, "m"), (Key::V, "v")] {
        harness.event(egui::Event::Text(text.into()));
        press(&mut harness, Modifiers::NONE, key);
    }
    press(&mut harness, Modifiers::NONE, Key::Backspace);
    let w = workspace(&mut harness);
    assert!(!w.shows_toolpaths() && w.document().objects.len() == 1);
}

#[test]
fn a_click_reaches_the_tools() {
    let mut harness = window(1200.0, 780.0);
    harness.get_by_label("Cube").click();
    harness.run_steps(2);
    settle(&mut harness);
    assert_eq!(workspace(&mut harness).document().objects.len(), 1);
    harness.get_by_label("Preview").click();
    harness.run_steps(2);
    settle(&mut harness);
    let w = workspace(&mut harness);
    assert!(w.is_sliced(w.plate()));
}

/// Nothing may be drawn over the panels or panic, however small the window or large the text.
#[test]
fn small_windows_and_large_text_work() {
    for (width, height, scale) in [(640.0, 420.0, 1.0), (880.0, 600.0, 2.0), (2560.0, 1300.0, 0.8)] {
        let mut harness = window(width, height);
        workspace(&mut harness).prefs.scale = scale;
        workspace(&mut harness).run(Command::AddCube);
        workspace(&mut harness).run(Command::Slice);
        settle(&mut harness);
        assert!(harness.query_by_label("Export G-code…").is_some(), "{width} × {height} at {scale}");
    }
}

#[test]
fn touching_layer_handles_go_the_way_they_are_pulled() {
    let mut harness = window(1200.0, 780.0);
    workspace(&mut harness).run(Command::AddCube);
    workspace(&mut harness).run(Command::Slice);
    settle(&mut harness);
    for (up, grown) in [(true, 1), (false, 0)] {
        harness.state_mut().shell.workspace.show_layers([40, 40]);
        harness.run_steps(2);
        let at = harness.get_by_label("Top layer").rect().center();
        harness.hover_at(at);
        harness.run_steps(1);
        harness.drag_at(at);
        harness.run_steps(1);
        for step in 1..=6 {
            harness.hover_at(at + vec2(0.0, if up { -10.0 } else { 10.0 } * step as f32));
            harness.run_steps(1);
        }
        let range = harness.state_mut().shell.workspace.layer_range();
        harness.drop_at(at);
        harness.run_steps(2);
        assert_eq!(range[1 - grown], 40, "the other handle stays: {range:?}");
        assert!(range[1] - range[0] > 5, "{range:?}");
    }
}

#[test]
fn layer_handles_follow_the_keyboard_and_say_their_height() {
    let mut harness = window(1200.0, 780.0);
    workspace(&mut harness).run(Command::AddCube);
    workspace(&mut harness).run(Command::Slice);
    settle(&mut harness);
    harness.state_mut().shell.workspace.show_layers([10, 40]);
    harness.run_steps(2);
    harness.get_by_label("Bottom layer").focus();
    harness.run_steps(2);
    press(&mut harness, Modifiers::NONE, Key::ArrowUp);
    assert_eq!(harness.state_mut().shell.workspace.layer_range(), [11, 40]);
    let node = harness.get_by_label("Bottom layer");
    assert_eq!(node.accesskit_node().value().as_deref(), Some("Layer 12 · 2.20 mm"));
}

#[test]
fn preferences_are_written_only_after_a_change() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("preferences.json");
    let start = |prefs: Prefs| {
        let path = path.clone();
        let mut harness = Harness::builder().with_size(vec2(1000.0, 700.0)).wgpu().build_eframe(|cc| {
            let services = Services {
                shelf: Shelf::temporary(rslicer_library::official()).unwrap(),
                network: Arc::new(Pretend),
                secrets: Arc::new(MemorySecretStore::default()),
            };
            App::new(cc, services, prefs, Some(path)).expect("the app starts")
        });
        settle(&mut harness);
        harness
    };
    let printer: String = X1C.into();
    let mut wide = Prefs { printer, ..Prefs::default() };
    wide.layout.prepare.left.width = 900.0;
    for prefs in [Prefs::default(), wide] {
        let mut harness = start(prefs);
        eframe::App::on_exit(harness.state_mut());
        assert!(!path.exists(), "starting is no reason to write");
    }
    let mut harness = start(Prefs::default());
    workspace(&mut harness).run(Command::AutoSlice);
    harness.run_steps(2);
    eframe::App::on_exit(harness.state_mut());
    assert!(Prefs::load(&path).prefs.auto_slice);
    #[cfg(unix)]
    {
        let mode = std::os::unix::fs::PermissionsExt::mode(&path.metadata().unwrap().permissions());
        assert_eq!(mode & 0o777, 0o600, "nobody else may read them");
    }
}

#[test]
fn logins_leave_the_preferences_for_the_store_of_the_system() {
    use rslicer_app::printers::{AttemptState, Printers};
    use rslicer_device::{Credentials, HostKind, PrinterConfig, SecretKind, SecretStore};
    let secrets = Arc::new(MemorySecretStore::default());
    let config = PrinterConfig {
        id: "one".into(),
        kind: HostKind::OctoPrint,
        address: "http://me:hunter2@printer.invalid".into(),
        ..PrinterConfig::default()
    };
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("preferences.json");
    let prefs = Prefs { connections: vec![config.clone()], ..Prefs::default() };
    let mut harness = Harness::builder().with_size(vec2(1000.0, 700.0)).wgpu().build_eframe(|cc| {
        let services = Services {
            shelf: Shelf::temporary(rslicer_library::official()).unwrap(),
            network: Arc::new(Pretend),
            secrets: secrets.clone(),
        };
        App::new(cc, services, prefs, Some(path.clone())).expect("the app starts")
    });
    for _ in 0..200 {
        harness.run_steps(1);
        if workspace(&mut harness).prefs.connections[0].user == "me" {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    harness.run_steps(2);
    eframe::App::on_exit(harness.state_mut());
    let known = &workspace(&mut harness).prefs.connections[0];
    assert_eq!((known.address.as_str(), known.user.as_str()), ("http://printer.invalid", "me"));
    assert!(!std::fs::read_to_string(&path).unwrap().contains("hunter2"));
    let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
    let kept = runtime.block_on(secrets.get("one", SecretKind::Password)).unwrap();
    assert_eq!(kept.unwrap().expose(), "hunter2");

    let mut printers = Printers::new(Arc::new(Pretend), secrets, || {});
    printers.attempt(config, Credentials { password: "other".into(), ..Credentials::default() });
    assert!(matches!(printers.attempt.state, AttemptState::Refused(_)), "two different logins");
}

#[test]
fn a_stroke_of_the_brush_is_one_step_to_undo() {
    use rslicer_app::state::workspace::{Medium, Tip};
    let mut harness = window(1200.0, 780.0);
    workspace(&mut harness).run(Command::AddCube);
    workspace(&mut harness).run(Command::Frame);
    workspace(&mut harness).run(Command::PaintSupports);
    workspace(&mut harness).easel.brush.radius = 1.5;
    settle(&mut harness);
    harness.run_steps(40);
    let states = |harness: &mut Harness<'static, App>| {
        let w = workspace(harness);
        let part = w.document().objects[0].parts.first().unwrap().clone();
        let paint = Medium::Supports.of(&part.paint);
        let area = |state| {
            let patches = paint.patches(part.mesh.mesh());
            let patch = patches.into_iter().find(|patch| patch.state == state);
            patch.map_or(0.0, |patch| patch.mesh.stats().area)
        };
        [area(1), area(2)]
    };
    let camera = harness.state_mut().shell.viewport().camera().yaw;
    let center = workspace(&mut harness).selection_bounds().center();
    let center = harness.state_mut().shell.viewport().on_screen(center).expect("in view");
    let stroke = |harness: &mut Harness<'static, App>, from: egui::Vec2, to: egui::Vec2| {
        harness.hover_at(center + from);
        harness.run_steps(2);
        harness.drag_at(center + from);
        harness.run_steps(1);
        for step in 1..=5 {
            harness.hover_at(center + from + (to - from) * (step as f32 / 5.0));
            harness.run_steps(1);
        }
        harness.drop_at(center + to);
        harness.run_steps(3);
    };
    stroke(&mut harness, vec2(10.0, 20.0), vec2(50.0, 20.0));
    let [first, _] = states(&mut harness);
    assert!(first > 5.0, "{first}");
    assert_eq!(workspace(&mut harness).undo_label(), Some("Paint supports"));
    // The other kind of paint, by its number.
    press(&mut harness, Modifiers::NONE, Key::Num2);
    stroke(&mut harness, vec2(10.0, 40.0), vec2(50.0, 40.0));
    let [_, second] = states(&mut harness);
    assert!(second > 5.0, "{second}");
    workspace(&mut harness).run(Command::Undo);
    harness.run_steps(3);
    assert_eq!(states(&mut harness), [first, 0.0]);
    // Painting goes on from what undo left.
    workspace(&mut harness).easel.brush.tip = Tip::Fill;
    stroke(&mut harness, vec2(30.0, 20.0), vec2(30.0, 20.0));
    let after = states(&mut harness);
    assert!(after[1] > first, "{after:?}");
    workspace(&mut harness).remove_paint(Medium::Supports);
    assert_eq!(states(&mut harness), [0.0, 0.0]);
    assert_eq!(harness.state_mut().shell.viewport().camera().yaw, camera, "painting does not turn the view");
    assert_eq!(unnamed(&harness), Vec::<String>::new());
}

/// Lets the printers' own threads answer until something is on the screen.
fn wait_for(harness: &mut Harness<'static, App>, label: &str) {
    for _ in 0..400 {
        harness.step();
        if harness.query_all_by_label(label).next().is_some() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("“{label}” never appeared");
}

/// Follows the last message to the printer. There can be two: that the file is on its way stays for a time of its own, and a
/// slow computer gets to show that the print began before it is over.
fn watch(harness: &mut Harness<'static, App>) {
    wait_for(harness, "Watch");
    harness.query_all_by_label("Watch").last().expect("a message about the print").click();
}

fn fill(harness: &mut Harness<'static, App>, label: &str, text: &str) {
    harness.get_by_role_and_label(Role::TextInput, label).focus();
    harness.run_steps(2);
    harness.get_by_role_and_label(Role::TextInput, label).type_text(text);
    harness.run_steps(2);
}

#[test]
fn a_printer_is_found_verified_and_added() {
    let mut harness = window(1400.0, 1000.0);
    harness.state_mut().shell.workspace.show(Surface::Place(Place::Printers));
    harness.run_steps(3);
    harness.get_by_label("Add a printer").click();
    wait_for(&mut harness, "Workshop P1S");
    harness.get_by_label("Workshop P1S").click();
    harness.run_steps(3);
    fill(&mut harness, "Access code", "wrong");
    harness.get_by_label("Connect").click();
    wait_for(&mut harness, "Yes, connect");
    assert!(workspace(&mut harness).prefs.connections.is_empty(), "not before the user agrees");
    harness.get_by_label("Yes, connect").click();
    wait_for(&mut harness, "Connect");
    assert!(workspace(&mut harness).prefs.connections.is_empty(), "the code is wrong");
    harness.get_by_role_and_label(Role::TextInput, "Access code").focus();
    harness.run_steps(2);
    press(&mut harness, Modifiers::COMMAND, Key::A);
    fill(&mut harness, "Access code", pretend::ACCESS_CODE);
    harness.get_by_label("Connect").click();
    wait_for(&mut harness, "Spools");
    let connections = &workspace(&mut harness).prefs.connections;
    assert_eq!((connections.len(), connections[0].serial.as_str()), (1, pretend::SERIAL));
    assert_eq!(connections[0].trust.pins.len(), 1);
    let stored = serde_json::to_string(connections).unwrap();
    assert!(!stored.contains(pretend::ACCESS_CODE), "codes belong in the system's store");
}

#[test]
fn a_plate_goes_to_the_printer() {
    let printer = P1S.into();
    let connections = vec![pretend::config("p1s", "Workshop")];
    let mut harness = window_with(1400.0, 1000.0, Prefs { printer, connections, ..Prefs::default() });
    workspace(&mut harness).run(Command::AddCube);
    workspace(&mut harness).run(Command::AddCylinder);
    workspace(&mut harness).run(Command::Slice);
    settle(&mut harness);
    harness.state_mut().shell.workspace.show(Surface::Page(InspectorPage::Send));
    wait_for(&mut harness, "Start print");
    // It does not take a click meant for the button that was there before.
    harness.run_steps(40);
    harness.get_by_label("Start print").click();
    let is_printing = |harness: &Harness<'static, App>| {
        let status = harness.state().shell.printers.status("p1s");
        status.is_some_and(|status| status.activity.is_busy())
    };
    for _ in 0..1000 {
        if is_printing(&harness) {
            break;
        }
        harness.step();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(is_printing(&harness));
    watch(&mut harness);
    wait_for(&mut harness, "Stop…");
    // The light answers at once, the printer a little later.
    harness.get_by_role_and_label(Role::Switch, "Light").click();
    harness.run_steps(3);
    // One of the objects comes loose.
    harness.get_by_label("Skip objects…").click();
    wait_for(&mut harness, "Skip objects");
    let choose = |harness: &mut Harness<'static, App>, name: &str| {
        harness.query_all_by_label(name).last().unwrap().click();
        harness.run_steps(3);
    };
    choose(&mut harness, "1  Cube");
    choose(&mut harness, "2  Cylinder");
    assert!(
        harness.get_by_label("Skip 2 objects").accesskit_node().is_disabled(),
        "that is what stopping is for"
    );
    choose(&mut harness, "2  Cylinder");
    harness.get_by_label("Skip 1 object").click();
    let number = workspace(&mut harness).prefs.sent["p1s"].objects[0].number;
    let is_skipped = |harness: &Harness<'static, App>| {
        let status = harness.state().shell.printers.status("p1s");
        status.and_then(|status| Some(status.job.as_ref()?.skipped == [number])).unwrap_or(false)
    };
    for _ in 0..500 {
        harness.step();
        if is_skipped(&harness) {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(is_skipped(&harness));
    harness.run_steps(3);
    assert!(harness.query_by_label("Skip objects…").is_none(), "only one is left");
    // Stopping is asked for first.
    harness.get_by_label("Stop…").click();
    wait_for(&mut harness, "Stop the print");
    assert!(is_printing(&harness));
    harness.get_by_label("Stop the print").click();
    for _ in 0..500 {
        harness.step();
        std::thread::sleep(Duration::from_millis(10));
        if !is_printing(&harness) {
            return;
        }
    }
    panic!("the print was not stopped");
}

#[test]
fn nothing_connects_before_printers_are_looked_at() {
    let connections = vec![pretend::config("p1s", "Workshop")];
    let printer = P1S.into();
    let mut harness = window_with(1200.0, 800.0, Prefs { printer, connections, ..Prefs::default() });
    harness.run_steps(20);
    assert!(harness.state().shell.printers.status("p1s").is_none());
}

#[test]
fn features_are_measured_by_clicking() {
    let mut harness = window(1400.0, 900.0);
    workspace(&mut harness).run(Command::AddCube);
    settle(&mut harness);
    workspace(&mut harness).run(Command::Measure);
    harness.run_steps(30);
    let copy = workspace(&mut harness).document().instances().next().unwrap().1.clone();
    let bounds = workspace(&mut harness).world_bounds(&copy);
    let top = bounds.center().with_z(bounds.max.z);
    let corners =
        [top.with_x(bounds.min.x).with_y(bounds.min.y), top.with_x(bounds.max.x).with_y(bounds.min.y)];
    for corner in corners {
        // A little inside, where the corner attracts the pointer.
        let at = harness.state_mut().shell.viewport().on_screen(corner.lerp(top, 0.03)).unwrap();
        harness.hover_at(at);
        harness.run_steps(2);
        // The features of the mesh come from another thread.
        std::thread::sleep(Duration::from_millis(50));
        harness.drag_at(at);
        harness.drop_at(at);
        harness.run_steps(3);
    }
    let picked = workspace(&mut harness).readings().picked;
    assert!(picked.len() == 2 && picked.iter().all(|text| text.starts_with("Corner")), "{picked:?}");
    harness.get_by_label("Distance");
    // As the distance and as its part along X.
    let width = format!("{:.2} mm", bounds.size().x);
    assert_eq!(harness.query_all_by_label(&width).count(), 2);
}

#[test]
fn layers_get_pauses_and_gcode() {
    use rslicer_config::CustomGcodeKind::{Custom, Pause};

    let mut harness = window(1200.0, 780.0);
    workspace(&mut harness).run(Command::AddCube);
    settle(&mut harness);
    press(&mut harness, Modifiers::COMMAND, Key::Num2);
    settle(&mut harness);
    fn events(harness: &mut Harness<'static, App>) -> Vec<rslicer_config::CustomGcodeItem> {
        let w = workspace(harness);
        w.document().plate(w.plate()).unwrap().custom_gcode.items.clone()
    }
    fn menu(harness: &mut Harness<'static, App>, item: &str) {
        let ends = ["Bottom layer", "Top layer"]
            .map(|name| harness.get_by_role_and_label(Role::Slider, name).rect().center());
        let at = ends[0].lerp(ends[1], 0.5);
        harness.hover_at(at);
        harness.run_steps(2);
        for pressed in [true, false] {
            let button = egui::PointerButton::Secondary;
            harness.event(egui::Event::PointerButton {
                pos: at,
                button,
                pressed,
                modifiers: Modifiers::NONE,
            });
        }
        harness.run_steps(3);
        harness.get_by_label(item).click();
        harness.run_steps(3);
    }
    menu(&mut harness, "Pause here");
    assert_eq!(events(&mut harness)[0].kind, Pause);
    menu(&mut harness, "Insert G-code…");
    harness.event(egui::Event::Text("M300 S440".into()));
    harness.run_steps(3);
    harness.get_by_role_and_label(Role::Button, "Insert").click();
    harness.run_steps(3);
    let all = events(&mut harness);
    assert_eq!((all.len(), all[0].kind, all[0].extra.as_str()), (1, Custom, "M300 S440"));
    menu(&mut harness, "Remove “Custom G-code”");
    assert!(events(&mut harness).is_empty());
}

/// How many rows of the object list are open.
fn open_rows(harness: &Harness<'static, App>) -> usize {
    let is_open = |node: &egui_kittest::kittest::AccessKitNode<'_>| {
        node.role() == Role::TreeItem && node.data().is_expanded() == Some(true)
    };
    harness.query_all_by(is_open).count()
}

#[test]
fn objects_of_many_parts_start_closed() {
    use rslicer_app::engine::Calibration;

    for kind in Calibration::ALL {
        let mut harness = window(1400.0, 900.0);
        let wish = workspace(&mut harness).wish(0);
        workspace(&mut harness).calibrate(kind, wish);
        harness.run_steps(4);
        assert_eq!(open_rows(&harness), 0, "{kind:?}");
    }
    let mut harness = window(1400.0, 900.0);
    workspace(&mut harness).run(Command::AddCube);
    workspace(&mut harness).run(Command::Duplicate);
    harness.run_steps(4);
    assert_eq!(open_rows(&harness), 1, "a few rows are no trouble");
    for _ in 0..20 {
        workspace(&mut harness).run(Command::Duplicate);
    }
    harness.run_steps(4);
    assert_eq!(open_rows(&harness), 1, "what was open stays open");
}

/// Everything between the first start and the first print, as somebody with a P1S would do it. Saves a picture of each step
/// if `RSLICER_WALK` names a folder.
#[test]
fn the_first_print_of_a_new_user() {
    let theme = rslicer_app::state::prefs::ThemeChoice::Light;
    let mut harness = window_with(1280.0, 800.0, Prefs { theme, ..Prefs::default() });
    let mut step = 0;
    let mut picture = |harness: &mut Harness<'static, App>, name: &str| {
        step += 1;
        if let Some(folder) = std::env::var_os("RSLICER_WALK") {
            harness.run_steps(12);
            let path = std::path::Path::new(&folder).join(format!("{step:02}-{name}.png"));
            harness.render().unwrap().save(path).unwrap();
        }
    };
    picture(&mut harness, "start");
    harness.get_by_label("Find a printer").focus();
    harness.run_steps(2);
    harness.event(egui::Event::Text("p1s".into()));
    harness.run_steps(6);
    picture(&mut harness, "search");
    harness.get_by_role_and_label(Role::Button, "Bambu Lab P1S").click();
    harness.run_steps(3);
    picture(&mut harness, "printer");
    harness.get_by_label("Use this printer").click();
    settle(&mut harness);
    picture(&mut harness, "welcome");

    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("Wall hook.stl");
    let part = |size: [f64; 3], at: [f64; 3]| {
        let at = glam::DAffine3::from_translation(at.into());
        rslicer_mesh::shapes::cuboid(size[0], size[1], size[2]).transformed(&at).unwrap()
    };
    let hook = [part([8.0, 40.0, 70.0], [0.0; 3]), part([40.0, 40.0, 8.0], [7.0, 0.0, 20.0])];
    let hook = rslicer_mesh::Mesh::merged(&hook).unwrap();
    rslicer_formats::write_stl(&hook, std::fs::File::create(&path).unwrap()).unwrap();
    workspace(&mut harness).open(&path, None);
    settle(&mut harness);
    picture(&mut harness, "model");
    harness.get_by_label("Slice plate").click();
    settle(&mut harness);
    picture(&mut harness, "toolpaths");
    harness.state_mut().shell.workspace.show_layers([0, 110]);
    picture(&mut harness, "layers");

    workspace(&mut harness).run(Command::Print);
    harness.run_steps(5);
    picture(&mut harness, "print");
    harness.get_by_label("Add a printer").click();
    wait_for(&mut harness, "Workshop P1S");
    picture(&mut harness, "found");
    harness.get_by_label("Workshop P1S").click();
    harness.run_steps(3);
    picture(&mut harness, "code");
    // The field for the code is waiting for it.
    harness.event(egui::Event::Text(pretend::ACCESS_CODE.into()));
    harness.run_steps(2);
    harness.get_by_label("Connect").click();
    wait_for(&mut harness, "Yes, connect");
    picture(&mut harness, "trust");
    harness.get_by_label("Yes, connect").click();
    // Straight back to what the printer was added for.
    wait_for(&mut harness, "Start print");
    harness.run_steps(3);
    picture(&mut harness, "map");
    harness.get_by_label("Start print").click();
    wait_for(&mut harness, "Watch");
    harness.run_steps(12);
    picture(&mut harness, "sending");
    watch(&mut harness);
    harness.run_steps(3);
    picture(&mut harness, "watching");
    wait_for(&mut harness, "Stop…");
    picture(&mut harness, "started");
    let id = workspace(&mut harness).prefs.connections[0].id.clone();
    let job = harness.state().shell.printers.status(&id).unwrap().job.clone();
    assert_eq!(job.unwrap().name, "Wall hook (1).gcode.3mf", "told apart from the next print of it");
}

/// A list whose scroll bar comes and goes would keep the processor busy for as long as the window is open.
#[test]
fn a_window_that_nobody_touches_comes_to_rest_at_any_height() {
    let mut harness = window(1280.0, 800.0);
    for with_model in [false, true] {
        if with_model {
            workspace(&mut harness).run(Command::AddCube);
        }
        for height in (480..1100).step_by(60) {
            harness.set_size(vec2(1280.0, height as f32));
            settle(&mut harness);
            let rest = harness.try_run();
            assert!(
                rest.is_ok(),
                "{height} points high, with a model: {with_model}: {:?}",
                harness.ctx.repaint_causes()
            );
        }
    }
}

/// Most of a print in two colors can go into changing them.
#[test]
fn the_legend_and_the_facts_say_where_time_and_money_go() {
    let mut harness = window(1280.0, 1000.0);
    let w = workspace(&mut harness);
    w.add_filament();
    w.run(Command::AddCube);
    w.run(Command::AddCylinder);
    w.set_filament(1);
    w.run(Command::Arrange);
    settle(&mut harness);
    workspace(&mut harness).run(Command::Slice);
    settle(&mut harness);
    let w = workspace(&mut harness);
    let changes = w.result(w.plate()).expect("it can be sliced").sliced.changes;
    assert!(changes > 10, "{changes}");
    let summary = w.summary(w.plate()).unwrap();
    let top = |label: &str| harness.get_by_label(label).rect().top();
    // Changes first, then what is printed, then what happens in between.
    assert!(top(&format!("{changes} changes")) < top("Sparse infill"));
    assert!(top("Sparse infill") < top("Travel"));
    assert!(summary.cost.is_some_and(|cost| cost > 0.0));
}
