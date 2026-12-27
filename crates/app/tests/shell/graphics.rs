//! Models that are too large for a buffer of the graphics card.

use std::sync::Arc;
use std::time::Duration;

use egui::vec2;
use egui_kittest::Harness;
use egui_wgpu::WgpuSetup;
use rslicer_app::app::{App, Services};
use rslicer_app::printers::pretend::Pretend;
use rslicer_app::state::command::Command;
use rslicer_app::state::prefs::Prefs;
use rslicer_app::state::shelf::Shelf;
use rslicer_app::state::workspace::{Medium, NoteKind, Tip};
use rslicer_device::MemorySecretStore;
use rslicer_model::SharedMesh;

/// As if the graphics card took no buffer over 1 MiB.
fn small_card() -> WgpuSetup {
    let mut setup = egui_kittest::wgpu::default_wgpu_setup();
    if let WgpuSetup::CreateNew(setup) = &mut setup {
        let describe = setup.device_descriptor.clone();
        setup.device_descriptor = Arc::new(move |adapter| {
            let mut device = describe(adapter);
            device.required_limits.max_buffer_size = 1 << 20;
            device
        });
    }
    setup
}

fn settle(harness: &mut Harness<'static, App>) {
    for _ in 0..5000 {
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

#[test]
fn large_models_can_be_shown_painted_and_filled() {
    let mut harness = Harness::builder()
        .with_size(vec2(1200.0, 780.0))
        .with_os(egui::os::OperatingSystem::Mac)
        .with_max_steps(64)
        .wgpu_setup(small_card())
        .build_eframe(|cc| {
            let services = Services {
                shelf: Shelf::temporary(rslicer_library::official()).unwrap(),
                network: Arc::new(Pretend),
                secrets: Arc::new(MemorySecretStore::default()),
            };
            let printer = "rslicer:bambu/x1-carbon".into();
            App::new(cc, services, Prefs { printer, ..Prefs::default() }, None).expect("the app starts")
        });
    settle(&mut harness);
    // 125 000 triangles take 1.5 MB of indices, and 4.5 MB when all are painted.
    let ball = rslicer_mesh::shapes::sphere(20.0, 354);
    let count = ball.triangles().len() as u64;
    assert!(count * 12 > 1 << 20);
    let w = &mut harness.state_mut().shell.workspace;
    w.run(Command::AddCube);
    let part = w.document().objects[0].parts[0].id;
    w.edit("Replace", None, |d| d.part_mut(part).unwrap().mesh = SharedMesh::new(ball));
    w.run(Command::Frame);
    let before = harness.state_mut().shell.viewport().gpu_memory();
    settle(&mut harness);
    harness.state_mut().shell.workspace.run(Command::PaintSupports);
    settle(&mut harness);
    harness.run_steps(40);
    let after = harness.state_mut().shell.viewport().gpu_memory();
    assert!(after - before > count * 12, "the model is on the card");

    // The surface has no sharp edge, so the fill covers all of it.
    let brush = &mut harness.state_mut().shell.workspace.easel.brush;
    (brush.tip, brush.angle) = (Tip::Fill, 30.0);
    let w = &harness.state().shell.workspace;
    let middle = w.world_bounds(&w.document().objects[0].instances[0]).center();
    let center = harness.state_mut().shell.viewport().on_screen(middle).expect("in view");
    harness.hover_at(center);
    settle(&mut harness);
    let canvas = harness.state_mut().shell.workspace.easel.canvas(part);
    assert_eq!(canvas.map(|canvas| canvas.revision), Some(0), "pointing shows what a click would fill");
    harness.drag_at(center);
    harness.run_steps(1);
    harness.drop_at(center);
    settle(&mut harness);
    let painted = harness.state_mut().shell.viewport().gpu_memory();
    assert!(painted - after >= count * 36, "all of the paint is on the card");
    let w = &harness.state_mut().shell.workspace;
    let paint = Medium::Supports.of(&w.document().objects[0].parts[0].paint);
    assert_eq!(paint.triangles().len() as u64, count);
    assert!(w.notes.iter().all(|note| note.kind != NoteKind::Error));
}
