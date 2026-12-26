//! Printers, filaments and qualities as the user chooses, changes and keeps them.

use rslicer_app::state::catalogue::Scope;
use rslicer_app::state::settings_list::Target;
use rslicer_app::state::workspace::Offered;
use rslicer_config::{Lookup, keys};

use super::late::{click, has};
use super::*;

/// Clicks on what has this name and role.
fn choose(harness: &mut Harness<'static, App>, role: Role, label: &str) {
    harness.get_by_role_and_label(role, label).click();
    harness.run_steps(4);
}

/// Clicks on the button or the item of a menu whose name begins like this.
fn open_like(harness: &mut Harness<'static, App>, start: &str) {
    let is_it = |node: &egui_kittest::kittest::AccessKitNode<'_>| {
        [Role::Button, Role::MenuItem].contains(&node.role())
            && node.label().is_some_and(|label| label.starts_with(start))
    };
    harness.query_all_by(is_it).next().unwrap_or_else(|| panic!("no {start}")).click();
    harness.run_steps(4);
}

/// Opens a list, types into its search, and takes the first match.
fn pick(harness: &mut Harness<'static, App>, list: &str, text: &str) {
    open_like(harness, list);
    harness.event(egui::Event::Text(text.into()));
    harness.run_steps(3);
    press(harness, Modifiers::NONE, Key::Enter);
    settle(harness);
}

/// A window for somebody's P1S.
fn workshop() -> Harness<'static, App> {
    let mut harness = window(1200.0, 900.0);
    let w = workspace(&mut harness);
    w.add_printer(&key(P1S), Some("Workshop"), &Default::default()).unwrap();
    w.notes.clear();
    settle(&mut harness);
    harness
}

fn in_use(harness: &mut Harness<'static, App>, scope: Scope) -> String {
    workspace(harness).key(scope, 0).unwrap().to_string()
}

#[test]
fn what_to_print_with_is_found_by_its_name() {
    let mut harness = workshop();
    pick(&mut harness, "Filament 1: ", "bambu petg hf");
    assert_eq!(in_use(&mut harness, Scope::Filament), "rslicer:bambu/petg-hf");
    pick(&mut harness, "More: Quality", "strength");
    let w = workspace(&mut harness);
    assert_eq!(w.preset_name(Scope::Print, 0), "Strength");
    open_like(&mut harness, "Printer: Workshop, 0.4 mm");
    click(&mut harness, "Add a printer…");
    harness.get_by_label("Find a printer");
}

#[test]
fn another_nozzle_is_no_other_printer() {
    let mut harness = workshop();
    open_like(&mut harness, "Printer: Workshop, 0.4 mm");
    choose(&mut harness, Role::RadioButton, "0.2 mm");
    settle(&mut harness);
    let w = workspace(&mut harness);
    assert_eq!(w.installed()[0].nozzle, Some(0.2));
    assert_eq!(w.config().get_or_default(keys::NOZZLE_DIAMETER).at(0), 0.2);
    assert_eq!(w.preset_name(Scope::Printer, 0), "Workshop");
    assert!(w.number(Scope::Print, 0, keys::LAYER_HEIGHT) < 0.2, "the quality follows");
    w.run(Command::Undo);
    assert_eq!(w.installed()[0].nozzle, Some(0.4));
}

#[test]
fn a_value_says_where_it_is_from() {
    let mut harness = workshop();
    choose(&mut harness, Role::Button, "Strength");
    settle(&mut harness);
    choose(&mut harness, Role::Link, "About Top solid layers");
    let values = |text: &str| harness.query_all_by_label(text).count();
    assert_eq!(values("Without any preset"), 1, "what it all began with");
    assert_eq!(values("5 layers"), 1);
}

#[test]
fn the_file_of_a_value_is_shown_and_ones_own_can_be_opened() {
    let mut harness = workshop();
    let w = workspace(&mut harness);
    w.set_setting(&Target::Print, "wall.loops", Some("4"), None);
    w.save_preset(Scope::Print, 0, Some(("Sturdy", Offered::Anywhere)));
    settle(&mut harness);
    choose(&mut harness, Role::Button, "Strength");
    settle(&mut harness);
    choose(&mut harness, Role::Link, "About Wall loops");
    assert_eq!(
        harness.query_all_by_role_and_label(Role::Button, "Open the file").count(),
        1,
        "only that of the user"
    );
    let is_file = |node: &egui_kittest::kittest::AccessKitNode<'_>| {
        [node.label(), node.value()].into_iter().flatten().any(|text| text.starts_with("Your presets\n"))
    };
    harness.hover_at(egui::Pos2::ZERO);
    harness.run_steps(4);
    let before = harness.query_all_by(is_file).count();
    let own = harness.query_all_by_label("Sturdy").last().expect("what counts").rect();
    harness.hover_at(own.center());
    harness.run_steps(40);
    assert_eq!(harness.query_all_by(is_file).count(), before + 1);
}

#[test]
fn changes_become_a_preset_of_ones_own() {
    let mut harness = workshop();
    workspace(&mut harness).set_setting(&Target::Print, "wall.loops", Some("4"), None);
    harness.run_steps(3);
    harness.get_by_label("Changed 1").click();
    harness.run_steps(4);
    click(&mut harness, "Save as preset…");
    harness.event(egui::Event::Text("Sturdy".into()));
    harness.run_steps(2);
    harness.get_by_label("Any printer").click();
    harness.run_steps(2);
    click(&mut harness, "Save");
    let w = workspace(&mut harness);
    assert_eq!(w.preset_name(Scope::Print, 0), "Sturdy");
    assert_eq!(w.change_count(Scope::Print, 0), 0);
    // It is there for every other printer as well.
    w.choose_printer(&key("rslicer:prusa/mk4s"));
    settle(&mut harness);
    assert!(workspace(&mut harness).offers().processes.iter().any(|one| one.name == "Sturdy"));

    // What changes from now on can go into it.
    workspace(&mut harness).run(Command::Undo);
    workspace(&mut harness).set_setting(&Target::Print, "wall.loops", Some("5"), None);
    harness.run_steps(3);
    click(&mut harness, "Save as preset…");
    open_like(&mut harness, "Save to “Sturdy");
    let w = workspace(&mut harness);
    assert_eq!((w.change_count(Scope::Print, 0), w.number(Scope::Print, 0, keys::WALL_LOOPS)), (0, 5.0));
}

#[test]
fn own_presets_are_copied_renamed_and_deleted() {
    let mut harness = workshop();
    harness.state_mut().shell.workspace.show(Surface::Sheet(Sheet::Library(LibraryTab::Quality)));
    harness.run_steps(4);
    click(&mut harness, "Actions for Strength");
    click(&mut harness, "Make a copy of my own");
    press(&mut harness, Modifiers::COMMAND, Key::A);
    harness.event(egui::Event::Text("For hooks".into()));
    harness.run_steps(2);
    click(&mut harness, "Rename");
    settle(&mut harness);
    assert!(workspace(&mut harness).has_own_preset(Kind::Process, "For hooks"));
    click(&mut harness, "Actions for For hooks");
    assert!(has(&harness, "Stop following its parent") && has(&harness, "Export…"));
    click(&mut harness, "Delete");
    assert!(!workspace(&mut harness).has_own_preset(Kind::Process, "For hooks"));
    workspace(&mut harness).run(Command::Undo);
    assert!(workspace(&mut harness).has_own_preset(Kind::Process, "For hooks"), "it comes back");
}

#[test]
fn a_library_is_looked_through_before_it_is_used() {
    let folder = tempfile::tempdir().unwrap();
    std::fs::create_dir(folder.path().join("filaments")).unwrap();
    let manifest = "schema = 1\nid = \"hot\"\nname = \"Hot stuff\"\nversion = \"1\"\n";
    std::fs::write(folder.path().join("library.toml"), manifest).unwrap();
    let preset = "schema = 1\nkind = \"filament\"\nid = \"x\"\nname = \"Hot PETG\"\n\
                  extends = \"rslicer:bambu/petg-basic\"\n\n[settings]\ntemperature.nozzle = 330\n";
    std::fs::write(folder.path().join("filaments/x.toml"), preset).unwrap();

    let mut harness = workshop();
    harness.state_mut().shell.workspace.show(Surface::Sheet(Sheet::Library(LibraryTab::Libraries)));
    harness.run_steps(4);
    fill(&mut harness, "Its web address", &folder.path().display().to_string());
    click(&mut harness, "Add library");
    settle(&mut harness);
    let is_told = harness.query_all_by_label_contains("330").next().is_some();
    assert!(is_told, "how hot it gets is said before anything else");
    let is_there = |harness: &mut Harness<'static, App>| {
        workspace(harness).presets().libraries.find(Kind::Filament, &key("hot:x")).is_some()
    };
    assert!(!is_there(&mut harness));
    click(&mut harness, "Use this library");
    settle(&mut harness);
    assert!(is_there(&mut harness) && !has(&harness, "Use this library"));
    click(&mut harness, "Actions for Hot stuff");
    click(&mut harness, "Remove");
    settle(&mut harness);
    assert!(!is_there(&mut harness));
    assert!(folder.path().join("library.toml").is_file(), "the folder is the user's");
}

/// The G-code of a printer in the large editor, with a placeholder that is put in by a click.
#[test]
fn gcode_is_edited_with_its_placeholders_at_hand() {
    let mut harness = workshop();
    let id = rslicer_config::OptionId::from_name("gcode.end").unwrap();
    let page = InspectorPage::Text(Target::Printer, id);
    workspace(&mut harness).show(Surface::Page(page));
    harness.run_steps(4);
    choose(&mut harness, Role::Button, "Open larger");
    harness.get_by_role_and_label(Role::Dialog, "Edit G-code");
    harness.get_by_label("Find a placeholder").focus();
    harness.run_steps(2);
    harness.event(egui::Event::Text("max_layer_z".into()));
    harness.run_steps(3);
    choose(&mut harness, Role::Button, "Insert max_layer_z");
    // The page below has one too.
    let all: Vec<_> = harness.query_all_by_role_and_label(Role::Button, "Apply").collect();
    all.last().unwrap().click();
    harness.run_steps(4);
    let w = workspace(&mut harness);
    assert!(w.setting_text(&Target::Printer, id).contains("{max_layer_z}"));
    assert_eq!((w.stage().sheet(), w.stage().page()), (None, &InspectorPage::Settings));
}

/// A filament that nobody has listed is one click away from what is most like it.
#[test]
fn a_filament_that_is_not_there_can_be_made() {
    let mut harness = workshop();
    open_like(&mut harness, "Filament 1: ");
    harness.event(egui::Event::Text("Attic spool".into()));
    harness.run_steps(3);
    assert!(has(&harness, "No filament called “Attic spool”"));
    open_like(&mut harness, "Make one from ");
    settle(&mut harness);
    assert_eq!(workspace(&mut harness).named(Scope::Filament, 0).name, "Attic spool");
}
