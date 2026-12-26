//! From the sheet to the value in the filament, the way a person goes.

use std::sync::Arc;
use std::time::Duration;

use egui::accesskit::Role;
use egui::{Key, Modifiers, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use rslicer_app::app::{App, Services};
use rslicer_app::printers::pretend::Pretend;
use rslicer_app::state::catalogue::Scope;
use rslicer_app::state::prefs::Prefs;
use rslicer_app::state::settings_list::Target;
use rslicer_app::state::shelf::Shelf;
use rslicer_app::state::stage::{Sheet, Surface};
use rslicer_config::{OptionId, PresetKind};
use rslicer_device::MemorySecretStore;

fn settle(harness: &mut Harness<'static, App>) {
    for _ in 0..2000 {
        harness.step();
        if harness.state().shell.workspace.is_idle() {
            return harness.run_steps(3);
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("the window never came to rest");
}

#[test]
fn a_height_becomes_a_pressure_advance() {
    let prefs = Prefs { printer: "rslicer:bambu/p1s".into(), ..Prefs::default() };
    let mut harness = Harness::builder()
        .with_size(vec2(1200.0, 780.0))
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
    let shell = &mut harness.state_mut().shell;
    shell.workspace.set_setting(&Target::Filament(0), "pressure_advance.adaptive.enabled", Some("1"), None);
    shell.workspace.show(Surface::Sheet(Sheet::Calibrate));
    harness.run_steps(3);
    harness.get_by_role_and_label(Role::RadioButton, "Pressure advance").click();
    harness.run_steps(3);
    harness.get_by_role_and_label(Role::Button, "Add to project").click();
    settle(&mut harness);
    harness.state_mut().shell.workspace.escape();
    harness.run_steps(3);

    // Still there when the message is long gone.
    harness.state_mut().shell.workspace.notes.clear();
    harness.run_steps(3);
    harness.get_by_label("Pressure advance calibration");
    assert!(harness.query_by_label_contains("Use 0").is_none(), "nothing was measured yet");

    harness.get_by_role_and_label(Role::SpinButton, "Height of the best part").focus();
    harness.run_steps(3);
    harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
    harness.run_steps(3);
    harness.event(egui::Event::Text("20.5".into()));
    harness.run_steps(3);
    harness.key_press_modifiers(Modifiers::NONE, Key::Enter);
    harness.run_steps(3);
    // 1 mm for each 0.002.
    harness.get_by_label("Use 0.04").click();
    settle(&mut harness);

    let w = &harness.state().shell.workspace;
    let id = |name: &str| OptionId::from_name_in(PresetKind::Filament, name).unwrap();
    let number = |name: &str| w.number(Scope::Filament, 0, id(name));
    assert_eq!(number("pressure_advance.value"), 0.04);
    assert_eq!(number("pressure_advance.enabled"), 1.0);
    assert_eq!(number("pressure_advance.adaptive.enabled"), 0.0);
}
