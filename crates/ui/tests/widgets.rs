//! What the widgets tell a screen reader, and what they report when used.

use egui::accesskit::Role;
use egui::{Color32, Id, Rect, Ui, pos2, vec2};
use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::{Harness, Node};
use rslicer_ui::theme;
use rslicer_ui::widgets::{
    Button, Choice, CommandPalette, DialRow, DialTracks, EdgeHandle, LegendRow, MenuItem, NumberField,
    PaletteRow, Pick, PickList, PrimaryButton, PrimaryState, SelectItem, SettingRow, Surface, Tile, tiles,
};

fn harness<'a, S: 'a>(state: S, draw: impl FnMut(&mut Ui, &mut S) + 'a) -> Harness<'a, S> {
    let mut harness = Harness::builder()
        .with_size([420.0, 400.0])
        .with_context_setup(theme::install)
        .build_ui_state(draw, state);
    harness.run_steps(3);
    harness
}

fn press<S>(harness: &mut Harness<'_, S>, name: &str) {
    harness.get_by_label(name).click();
    harness.run_steps(3);
}

fn is_chosen(node: &Node<'_>) -> bool {
    node.accesskit_node().toggled() == Some(egui::accesskit::Toggled::True)
        || node.accesskit_node().is_selected() == Some(true)
}

#[test]
fn a_menu_stands_upright_in_a_row() {
    let mut harness = harness(0, |ui, pressed| {
        ui.horizontal(|ui| {
            Surface::popover().show(ui, |ui| {
                ui.set_width(200.0);
                for (i, name) in ["Copy", "Delete"].into_iter().enumerate() {
                    if MenuItem::new(name).show(ui).clicked() {
                        *pressed = i + 1;
                    }
                }
            });
        });
    });
    let (first, second) = (harness.get_by_label("Copy").rect(), harness.get_by_label("Delete").rect());
    assert!(second.top() >= first.bottom() && (second.left() - first.left()).abs() < 1.0);
    press(&mut harness, "Delete");
    assert_eq!(*harness.state(), 2);
}

#[test]
fn the_primary_button_works_only_when_ready_and_can_be_stopped_when_busy() {
    let draw = |state: PrimaryState<'static>| {
        harness((false, false), move |ui, told: &mut (bool, bool)| {
            let button = PrimaryButton::new(Id::unique("slice"), "Slice plate").state(state);
            let response = button.show(ui, None::<fn(&mut Ui)>);
            told.0 |= response.is_clicked;
            told.1 |= response.is_cancelled;
        })
    };
    let mut ready = draw(PrimaryState::Ready);
    press(&mut ready, "Slice plate");
    assert_eq!(*ready.state(), (true, false));

    let mut idle = draw(PrimaryState::Unavailable("Nothing on the plate"));
    press(&mut idle, "Slice plate");
    assert_eq!(*idle.state(), (false, false));

    let mut busy = draw(PrimaryState::Busy(Some(0.4)));
    press(&mut busy, "Cancel");
    assert_eq!(*busy.state(), (false, true));
}

#[test]
fn a_dial_that_fits_no_choice_says_custom() {
    let mut harness = harness(None, |ui, chosen: &mut Option<usize>| {
        let dial = DialRow::new(Id::unique("dial"), "Strength", &["Light", "Normal", "Strong"]);
        if let Some(picked) = dial.show(ui, *chosen, |_| ()).picked {
            *chosen = Some(picked);
        }
    });
    let told = |harness: &Harness<Option<usize>>| {
        harness.get_by_role_and_label(Role::Button, "Strength").accesskit_node().description()
    };
    assert_eq!(told(&harness).as_deref(), Some("Custom"));
    assert!(["Light", "Normal", "Strong"].iter().all(|name| !is_chosen(&harness.get_by_label(name))));
    press(&mut harness, "Strong");
    assert_eq!(*harness.state(), Some(2));
    assert_eq!(told(&harness), None);
}

/// At the usual width of the inspector the choices stand beside the name, and what is inside begins where the name does.
#[test]
fn a_dial_is_one_line_where_there_is_room() {
    for (width, is_below) in [(312.0, false), (200.0, true)] {
        let mut harness = harness((), move |ui, ()| {
            ui.set_width(width);
            let choices: [(&str, [&str; 3]); 2] =
                [("Supports", ["Off", "Auto", "Painted"]), ("Surface", ["Plain", "No seam", "Ironed"])];
            let tracks = DialTracks::of(ui, choices.iter().map(|(name, all)| (*name, &all[..])));
            for (name, all) in &choices {
                let dial = DialRow::new(Id::unique(name), name, all).tracks(tracks).changed(1);
                dial.show(ui, None, |_| ());
            }
        });
        harness.run_steps(2);
        let name = harness.get_by_role_and_label(Role::Button, "Supports").rect();
        let choice = harness.get_by_label("Painted").rect();
        assert_eq!(choice.top() > name.center().y, is_below, "{width}: {name} {choice}");
        let revert = harness.get_by_role_and_label(Role::Button, "Reset Supports").rect();
        let first = harness.get_by_label("Off").rect();
        assert!(!revert.shrink(1.0).intersects(first), "{width}: {revert} {first}");
    }
}

#[test]
fn a_changed_setting_can_be_put_back() {
    let mut harness = harness((4.0, false), |ui, (value, reverted)| {
        let row = SettingRow::new(Id::unique("walls"), "Wall loops").changed(true).note("was 2");
        let response = row.show(ui, |ui, ink| {
            NumberField::new("Wall loops value", value).quiet().ink(ink).show(ui, Id::unique("value"));
        });
        *reverted |= response.is_reverted;
    });
    let revert = harness.get_by_role_and_label(Role::Button, "Reset Wall loops").rect();
    harness.hover_at(revert.center());
    harness.run_steps(2);
    press(&mut harness, "Reset Wall loops");
    assert!(harness.state().1);
}

#[test]
fn tiles_and_the_legend_report_what_was_picked() {
    let mut harness = harness((None, false), |ui, (picked, hidden)| {
        let items = ["Fine", "Draft"].map(|name| Tile { name, ..Tile::default() });
        if let Some(choice) = tiles(ui, Id::unique("quality"), "Quality", &items, Some(0), true) {
            *picked = Some(choice);
        }
        let row = LegendRow::new(Id::unique("wall"), Some(Color32::RED), "Outer wall").hidden(*hidden);
        *hidden ^= row.show(ui).clicked();
    });
    press(&mut harness, "Draft");
    assert_eq!(harness.state().0, Some(Choice::Item(1)));
    press(&mut harness, "More: Quality");
    assert_eq!(harness.state().0, Some(Choice::More));
    assert!(is_chosen(&harness.get_by_label("Outer wall")));
    press(&mut harness, "Outer wall");
    assert!(!is_chosen(&harness.get_by_label("Outer wall")));
}

#[test]
fn the_edge_of_a_panel_can_be_dragged_and_typed() {
    let mut harness = harness(300.0_f32, |ui, width| {
        let edge = Rect::from_min_size(pos2(*width, 0.0), vec2(8.0, 200.0));
        let handle = EdgeHandle {
            id: Id::unique("edge"),
            name: "Width of the panel",
            is_right_edge: true,
            usual: 248.0,
            range: 200.0..=360.0,
        };
        handle.show(ui, edge, width);
    });
    let at = harness.get_by_label("Width of the panel").rect().center();
    harness.hover_at(at);
    harness.run_steps(1);
    harness.drag_at(at);
    harness.run_steps(1);
    for by in [100.0, 200.0, 40.0] {
        harness.hover_at(at + vec2(by, 0.0));
        harness.run_steps(2);
    }
    assert_eq!(*harness.state(), 340.0, "what went past the limit has to come back first");
    harness.drop_at(at + vec2(40.0, 0.0));
    harness.run_steps(2);
    harness.get_by_label("Width of the panel").focus();
    harness.run_steps(2);
    harness.key_press(egui::Key::ArrowLeft);
    harness.run_steps(2);
    assert_eq!(*harness.state(), 324.0);
}

#[test]
fn a_list_beside_other_controls_leaves_them_their_keys() {
    let mut harness = harness((None, false), |ui, told: &mut (Option<usize>, bool)| {
        let items = ["Grid", "Gyroid", "Cubic"].map(SelectItem::new);
        if let Some(Pick::Item(picked)) =
            PickList::new(Id::unique("patterns"), "Find a pattern").show(ui, &items, Some(0))
        {
            told.0 = Some(picked);
        }
        told.1 |= ui.add(Button::new("Settings")).clicked();
    });
    // It has the focus from the start.
    harness.event(egui::Event::Text("gyr".into()));
    harness.run_steps(2);
    harness.key_press(egui::Key::Enter);
    harness.run_steps(2);
    assert_eq!(*harness.state(), (Some(1), false));
    harness.get_by_label("Settings").focus();
    harness.run_steps(2);
    harness.state_mut().0 = None;
    harness.key_press(egui::Key::Enter);
    harness.run_steps(2);
    assert_eq!(*harness.state(), (None, true));
}

#[test]
fn the_palette_is_walked_with_the_keyboard_and_gives_the_focus_back() {
    #[derive(Default)]
    struct Found {
        palette: CommandPalette,
        picked: Option<usize>,
        is_held: bool,
    }
    let mut harness = harness(Found::default(), |ui, found| {
        if ui.button("Search").clicked() {
            found.palette.open("");
        }
        let row = |title, heading| PaletteRow {
            heading,
            icon: rslicer_ui::Icon::Box,
            title,
            matches: &[],
            detail: String::new(),
            shortcut: "",
        };
        let rows = [row("Slice", Some("Actions")), row("Print", None), row("Infill", Some("Settings"))];
        let room = ui.ctx().content_rect();
        let top = room.center_top();
        let response = found.palette.show(ui.ctx(), top, room, &rows, found.is_held, |_| {});
        found.picked = response.picked.or(found.picked);
    });
    harness.get_by_label("Search").focus();
    harness.run_steps(2);
    harness.key_press(egui::Key::Enter);
    harness.run_steps(3);
    assert!(is_chosen(&harness.get_by_label("Slice")));
    // Up from the first is the last.
    harness.key_press(egui::Key::ArrowUp);
    harness.run_steps(2);
    assert!(is_chosen(&harness.get_by_label("Infill")));
    harness.state_mut().is_held = true;
    harness.key_press(egui::Key::Enter);
    harness.run_steps(2);
    assert_eq!(harness.state().picked, None);
    harness.state_mut().is_held = false;
    harness.run_steps(2);
    harness.key_press(egui::Key::Enter);
    harness.run_steps(3);
    assert_eq!(harness.state().picked, Some(2));
    assert!(!harness.state().palette.is_open());
    assert!(harness.get_by_label("Search").is_focused());
}
