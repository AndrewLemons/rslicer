//! What the widgets tell a screen reader, and what they report when used.

use egui::accesskit::Role;
use egui::{Color32, Id, Ui};
use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::{Harness, Node};
use rslicer_ui::theme;
use rslicer_ui::widgets::{
    Choice, DialRow, LegendRow, MenuItem, NumberField, PrimaryButton, PrimaryState, SettingRow, Surface,
    Tile, tiles,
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
    assert!(is_chosen(&harness.get_by_label("Custom")));
    press(&mut harness, "Strong");
    assert_eq!(*harness.state(), Some(2));
    assert!(harness.query_by_label("Custom").is_none());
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
        let items = ["Fine", "Draft"].map(|name| Tile { name, caption: "", dot: false });
        if let Some(choice) = tiles(ui, Id::unique("quality"), "Quality", &items, Some(0), true) {
            *picked = Some(choice);
        }
        let row = LegendRow::new(Id::unique("wall"), Color32::RED, "Outer wall").hidden(*hidden);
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
