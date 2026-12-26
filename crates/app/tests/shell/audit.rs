//! What assistive technology is told about every place, page and sheet, and the way of the Tab key through them.

use std::collections::{BTreeMap, HashSet};

use egui::accesskit::Action;
use egui::{Rect, pos2};
use rslicer_app::state::catalogue::Scope;
use rslicer_app::state::settings_list::Target;
use rslicer_app::state::stage::PrinterPage;

use super::late::{is_online, until, with_printer};
use super::*;

/// Something that can be used.
#[derive(Clone, Debug)]
struct Control {
    role: Role,
    name: String,
    has_value: bool,
    is_focused: bool,
    takes_focus: bool,
    /// What it is in, from the inside: regions, sheets and groups that have a name.
    around: Vec<String>,
    rect: Rect,
}

impl Control {
    /// Everything that tells it from others.
    fn said(&self) -> String {
        format!("{:?} “{}” in {}", self.role, self.name, self.around.join(", "))
    }

    /// The part of the window it is in.
    fn region(&self) -> &str {
        self.around.last().map_or("", String::as_str)
    }
}

fn controls(harness: &Harness<'static, App>) -> Vec<Control> {
    let read = |node: egui_kittest::Node<'_>| {
        let node = node.accesskit_node();
        let data = node.data();
        let mut around = Vec::new();
        let mut up = node.parent();
        while let Some(parent) = up {
            around.extend(parent.label().filter(|name| !name.is_empty()));
            up = parent.parent();
        }
        let takes_focus = data.supports_action(Action::Focus);
        let is_used = takes_focus || data.supports_action(Action::Click);
        is_used.then(|| Control {
            role: node.role(),
            name: node.label().unwrap_or_default(),
            has_value: node.value().is_some()
                || node.numeric_value().is_some()
                || node.toggled().is_some()
                || data.is_selected().is_some(),
            is_focused: node.is_focused(),
            takes_focus: takes_focus && !node.is_disabled(),
            around,
            rect: node.bounding_box().map_or(Rect::NOTHING, |b| {
                Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32))
            }),
        })
    };
    harness.root().children_recursive().filter_map(read).collect()
}

/// What is wrong with the names, roles and values of what is shown.
fn mistold(controls: &[Control]) -> Vec<String> {
    let mut wrong = Vec::new();
    let mut said = BTreeMap::new();
    for control in controls {
        // Those of egui have no name. Nobody needs them without a pointer.
        if control.role == Role::ScrollBar {
            continue;
        }
        let whole = control.said();
        if control.name.trim().is_empty() || control.name.contains('\n') {
            wrong.push(format!("no name in one line: {whole}"));
        }
        if matches!(control.role, Role::Unknown | Role::GenericContainer) {
            wrong.push(format!("no role: {whole}"));
        }
        let shows_value = matches!(
            control.role,
            Role::CheckBox
                | Role::ComboBox
                | Role::RadioButton
                | Role::SearchInput
                | Role::Slider
                | Role::SpinButton
                | Role::Splitter
                | Role::Switch
                | Role::Tab
                | Role::TextInput
                | Role::TreeItem
        );
        if shows_value && !control.has_value {
            wrong.push(format!("no value: {whole}"));
        }
        *said.entry(whole).or_insert(0) += 1;
    }
    // The same offer once above a list and once in place of its rows.
    said.retain(|whole, count| *count > 1 && !whole.starts_with("Button “Add a printer…”"));
    wrong.extend(said.into_keys().map(|whole| format!("more than one: {whole}")));
    wrong
}

/// Presses Tab until it comes back to where it began.
fn tab_through(harness: &mut Harness<'static, App>) -> Vec<Control> {
    harness.ctx.memory_mut(|m| m.focused().inspect(|id| m.surrender_focus(*id)));
    let mut first = None;
    let mut stops = Vec::new();
    for _ in 0..400 {
        press(harness, Modifiers::NONE, Key::Tab);
        let focused = harness.ctx.memory(|m| m.focused());
        if focused.is_some() && focused == first {
            return stops;
        }
        first = first.or(focused);
        let stop = controls(harness).into_iter().find(|control| control.is_focused);
        stops.push(stop.unwrap_or_else(|| {
            panic!("the focus is lost after {:?}", stops.last().map(Control::said));
        }));
    }
    panic!("the Tab key never comes back");
}

/// Where the way through the controls is not the one in which they are read, and what is not on it.
fn misordered(stops: &[Control], all: &[Control]) -> Vec<String> {
    let mut wrong = Vec::new();
    for pair in stops.windows(2) {
        let [a, b] = pair else { continue };
        let common = a.rect.y_range().intersection(b.rect.y_range()).span();
        let is_beside = common > 0.5 * a.rect.height().max(b.rect.height());
        if a.region() == b.region() && is_beside && b.rect.left() < a.rect.left() {
            wrong.push(format!("backwards: {}, then {}", a.said(), b.said()));
        }
    }
    let mut left = HashSet::new();
    for pair in stops.windows(2) {
        if pair[0].region() != pair[1].region() {
            left.insert(pair[0].region());
            // What has no region stands between them, such as the edges of the panels.
            if !pair[1].region().is_empty() && left.contains(pair[1].region()) {
                wrong.push(format!("comes back to {}", pair[1].region()));
            }
        }
    }
    let reached: HashSet<String> = stops.iter().map(Control::said).collect();
    let missed = all.iter().filter(|control| control.takes_focus && !reached.contains(&control.said()));
    wrong.extend(missed.map(|control| format!("not reached: {}", control.said())));
    wrong
}

#[track_caller]
fn audit(harness: &mut Harness<'static, App>, what: &str) -> Vec<Control> {
    let all = controls(harness);
    assert!(all.len() > 3, "{what}: only {} controls", all.len());
    assert_eq!(mistold(&all), Vec::<String>::new(), "{what}");
    // A sheet or a question keeps the focus to itself.
    let dialog = all.iter().rev().find_map(|control| {
        control.around.iter().rev().find(|name| harness.query_by_role_and_label(Role::Dialog, name).is_some())
    });
    let open: Vec<Control> = match dialog {
        Some(dialog) => all.iter().filter(|control| control.around.contains(dialog)).cloned().collect(),
        None => all.clone(),
    };
    let mut stops = tab_through(harness);
    // A page with a field to type in begins there.
    let first = open.iter().find_map(|one| stops.iter().position(|stop| stop.said() == one.said()));
    stops.rotate_left(first.unwrap_or(0));
    assert_eq!(misordered(&stops, &open), Vec::<String>::new(), "{what}");
    stops
}

fn show(harness: &mut Harness<'static, App>, surface: Surface) -> String {
    let name = format!("{surface:?}");
    workspace(harness).show(surface);
    harness.run_steps(20);
    name
}

fn with_objects() -> Harness<'static, App> {
    let mut harness = window(1440.0, 900.0);
    workspace(&mut harness).run(Command::AddCube);
    workspace(&mut harness).run(Command::AddCylinder);
    settle(&mut harness);
    harness
}

#[test]
fn prepare() {
    let mut harness = window(1440.0, 900.0);
    audit(&mut harness, "an empty plate");
    let mut harness = with_objects();
    let stops = audit(&mut harness, "objects");
    let mut regions: Vec<&str> = stops.iter().map(Control::region).filter(|name| !name.is_empty()).collect();
    regions.dedup();
    let wanted = [
        "Project",
        "Places",
        "Printer and next step",
        "Plates and objects",
        "View controls",
        "Tools",
        "Inspector",
    ];
    assert_eq!(regions, wanted);
    harness.get_by_role_and_label(Role::RadioButton, "All").click();
    harness.run_steps(20);
    audit(&mut harness, "all settings");
}

#[test]
fn tools() {
    let mut harness = with_objects();
    for tool in [
        Command::Move,
        Command::Rotate,
        Command::Scale,
        Command::Arrange,
        Command::Orient,
        Command::Cut,
        Command::PaintSupports,
        Command::PaintSeam,
        Command::PaintColor,
        Command::PaintFuzzy,
        Command::Measure,
        Command::LayerHeights,
        Command::BrimEars,
        Command::Simplify,
        Command::AddText,
    ] {
        workspace(&mut harness).run(Command::SelectAll);
        workspace(&mut harness).run(tool);
        settle(&mut harness);
        audit(&mut harness, &format!("{tool:?}"));
        if workspace(&mut harness).stage().page() == &InspectorPage::Settings {
            show(&mut harness, Surface::Page(InspectorPage::Tool));
            audit(&mut harness, &format!("{tool:?} with its options"));
        }
        for _ in 0..4 {
            press(&mut harness, Modifiers::NONE, Key::Escape);
        }
    }
}

#[test]
fn pages_of_the_inspector() {
    let mut harness = with_objects();
    let setting = |name: &str| rslicer_config::OptionId::from_name(name).unwrap();
    for page in [
        InspectorPage::Problems,
        InspectorPage::SavePreset(Scope::Print, 0),
        InspectorPage::Provenance(Target::Print, setting("wall.loops")),
        InspectorPage::Text(Target::Print, setting("gcode.start")),
    ] {
        let name = show(&mut harness, Surface::Page(page));
        audit(&mut harness, &name);
        workspace(&mut harness).show(Surface::Page(InspectorPage::Settings));
    }
    show(&mut harness, Surface::Page(InspectorPage::Text(Target::Print, setting("gcode.start"))));
    let name = show(&mut harness, Surface::Sheet(Sheet::Code));
    audit(&mut harness, &name);
}

#[test]
fn preview() {
    let mut harness = with_objects();
    workspace(&mut harness).run(Command::Slice);
    settle(&mut harness);
    show(&mut harness, Surface::Place(Place::Preview));
    settle(&mut harness);
    audit(&mut harness, "toolpaths");
    workspace(&mut harness).run(Command::GcodeText);
    settle(&mut harness);
    audit(&mut harness, "G-code");
    let name = show(&mut harness, Surface::Page(InspectorPage::Send));
    audit(&mut harness, &name);
}

#[test]
fn sheets() {
    let mut harness = with_objects();
    for sheet in [
        Sheet::Calibrate,
        Sheet::Library(LibraryTab::Printers),
        Sheet::Library(LibraryTab::Filaments),
        Sheet::Library(LibraryTab::Quality),
        Sheet::Library(LibraryTab::Libraries),
        Sheet::Preferences,
        Sheet::AddPrinter,
    ] {
        let name = show(&mut harness, Surface::Sheet(sheet));
        audit(&mut harness, &name);
    }
}

#[test]
fn first_run() {
    let mut harness = window_with(1440.0, 900.0, Prefs::default());
    audit(&mut harness, "the first run");
}

#[test]
fn printers() {
    let mut harness = window(1440.0, 900.0);
    show(&mut harness, Surface::Place(Place::Printers));
    audit(&mut harness, "no printers");
    let mut harness = with_printer("busy");
    until(&mut harness, "a connection", |app| is_online(app, "busy"));
    audit(&mut harness, "a printer at work");
    for page in [PrinterPage::Adding, PrinterPage::Connection] {
        let name = show(&mut harness, Surface::Printer(page));
        audit(&mut harness, &name);
    }
}
