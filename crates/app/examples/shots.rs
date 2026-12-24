//! Renders the main screens to PNGs without a window: `cargo run -p rslicer-app --example shots -- DIR [filter]`.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use egui::{Theme, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use glam::{DAffine3, DMat3, DVec3};
use rslicer_app::app::{App, Services};
use rslicer_app::engine::{Calibration, Shape};
use rslicer_app::printers::{MockPrinters, PrintJob, PrinterApi};
use rslicer_app::state::catalogue::Scope;
use rslicer_app::state::command::Command;
use rslicer_app::state::prefs::{Prefs, ThemeChoice};
use rslicer_app::state::settings_list::Target;
use rslicer_app::state::workspace::{Sheet, Tool, Workspace};
use rslicer_model::PartKind;
use rslicer_presets::{Catalog, Library};
use rslicer_render::{ColorMode, Kind};

type Screen = (&'static str, [f32; 2], bool, fn(&mut App));

const LARGE: [f32; 2] = [1440.0, 900.0];
const NORMAL: [f32; 2] = [1200.0, 780.0];
const SMALL: [f32; 2] = [880.0, 600.0];

const SCREENS: &[Screen] = &[
    ("welcome", NORMAL, false, |_| {}),
    ("welcome-dark", NORMAL, true, |_| {}),
    ("first-run", NORMAL, false, |_| {}),
    ("first-run-maker", NORMAL, false, |app| app.shell.presets().show_vendor("Bambulab")),
    ("first-run-printer-dark", NORMAL, true, |app| app.shell.presets().show_model("Bambu Lab X1 Carbon")),
    ("model", LARGE, false, arranged),
    ("model-dark", LARGE, true, arranged),
    ("toolpaths", LARGE, false, toolpaths),
    ("toolpaths-dark", LARGE, true, toolpaths),
    ("layers-dark", LARGE, true, toolpaths),
    ("speed-dark", LARGE, true, |app| {
        toolpaths(app);
        settle_result(app);
        app.shell.viewport().color_mode = ColorMode::Speed;
        app.shell.viewport().gcode = true;
    }),
    ("seams", NORMAL, false, toolpaths),
    ("seams-dark", NORMAL, true, toolpaths),
    ("seams-near", NORMAL, false, toolpaths),
    ("seams-near-dark", NORMAL, true, toolpaths),
    ("range", NORMAL, false, toolpaths),
    ("range-dark", NORMAL, true, toolpaths),
    ("range-together", NORMAL, false, toolpaths),
    ("range-ends-dark", NORMAL, true, toolpaths),
    ("range-moves", NORMAL, false, toolpaths),
    ("gcode-file", NORMAL, false, |app| {
        toolpaths(app);
        settle_result(app);
        let path = std::env::temp_dir().join(format!("rslicer-shot-{}.gcode", std::process::id()));
        let w = &mut app.shell.workspace;
        w.export_gcode(&path);
        while !w.is_idle() {
            w.tick();
        }
        w.notes.clear();
        w.open(&path, None);
        while !w.is_viewing() {
            w.tick();
        }
        _ = std::fs::remove_file(path);
    }),
    ("stale", NORMAL, false, |app| {
        toolpaths(app);
        settle_result(app);
        app.shell.workspace.set_setting(&Target::Print, "layer_height", Some("0.24"), None);
        app.shell.workspace.set_setting(&Target::Print, "wall_loops", Some("4"), None);
    }),
    ("object", LARGE, false, |app| {
        model(app);
        let w = &mut app.shell.workspace;
        let id = w.document().objects[1].id;
        w.select_object(id, false);
        w.set_setting(&w.print_target(), "sparse_infill_density", Some("40%"), None);
        w.tool = Tool::Scale;
    }),
    ("problems", NORMAL, true, |app| {
        model(app);
        let w = &mut app.shell.workspace;
        let id = w.document().objects[0].id;
        w.select_object(id, false);
        w.transform_selection("Move", None, false, |p| {
            let to = DVec3::new(6.0, 60.0, 12.0)
                - p.bounds().min.with_x(p.bounds().center().x).with_y(p.bounds().center().y);
            DAffine3::from_translation(to) * p.transform
        });
        w.tool = Tool::Move;
        app.shell.problems_open = true;
    }),
    ("search", NORMAL, false, |app| {
        model(app);
        app.shell.workspace.run(Command::Deselect);
        app.shell.find_setting("stringing");
    }),
    ("palette", NORMAL, false, |app| {
        model(app);
        app.shell.open_palette("infill");
    }),
    ("print", NORMAL, false, |app| {
        toolpaths(app);
        settle_result(app);
        app.shell.open_sheet(Some(Sheet::Print));
    }),
    ("printers-dark", NORMAL, true, |app| {
        model(app);
        app.shell.open_sheet(Some(Sheet::Printers));
    }),
    ("calibration", NORMAL, false, |app| {
        app.shell.workspace.calibrate(Calibration::FlowRate);
        app.shell.open_sheet(Some(Sheet::Calibration));
    }),
    ("presets", NORMAL, false, |app| {
        model(app);
        app.shell.workspace.set_setting(&Target::Filament(0), "nozzle_temperature", Some("215"), None);
        app.shell.workspace.save_preset(Scope::Filament, 0, Some("My PLA"));
        app.shell.workspace.notes.clear();
        app.shell.open_sheet(Some(Sheet::Presets));
        app.shell.presets().scope = Scope::Filament;
    }),
    ("presets-printers", NORMAL, false, |app| {
        app.shell.open_sheet(Some(Sheet::Presets));
    }),
    ("invalid", NORMAL, false, |app| {
        model(app);
        app.shell.workspace.run(Command::Deselect);
        app.shell.workspace.set_setting(&Target::Print, "layer_height", Some("0"), None);
    }),
    ("preferences-dark", NORMAL, true, |app| {
        model(app);
        app.shell.open_sheet(Some(Sheet::Preferences));
    }),
    ("shortcuts", NORMAL, false, |app| {
        model(app);
        app.shell.open_sheet(Some(Sheet::Shortcuts));
    }),
    ("small", SMALL, false, model),
    ("small-toolpaths-dark", SMALL, true, toolpaths),
    ("scaled", NORMAL, false, |app| {
        model(app);
        app.shell.workspace.prefs.scale = 1.5;
    }),
];

/// Two objects in two colours, a modifier, some copies, and a second plate.
fn model(app: &mut App) {
    let w: &mut Workspace = &mut app.shell.workspace;
    w.add_filament();
    w.run(Command::AddTorus);
    w.scale(2.2);
    w.run(Command::AddCylinder);
    w.scale(1.6);
    w.set_filament(1);
    w.run(Command::AddCube);
    w.scale(1.5);
    w.run(Command::Duplicate);
    w.run(Command::Duplicate);
    let cube = w.document().objects[2].id;
    w.add_part(cube, PartKind::Modifier, Shape::Sphere);
    w.run(Command::NewPlate);
    w.run(Command::AddCone);
    w.scale(2.0);
    w.run(Command::PreviousPlate);
    let id = w.document().objects[1].id;
    w.select_object(id, false);
    w.notes.clear();
}

/// The same, spread out as the plate would be before slicing.
fn arranged(app: &mut App) {
    model(app);
    app.shell.workspace.run(Command::Arrange);
    let w = &mut app.shell.workspace;
    while !w.is_idle() {
        w.tick();
        std::thread::sleep(Duration::from_millis(5));
    }
    w.notes.clear();
}

trait Scale {
    fn scale(&mut self, factor: f64);
}

impl Scale for Workspace {
    fn scale(&mut self, factor: f64) {
        self.transform_selection("Scale", None, true, |p| {
            p.about_center(DMat3::from_diagonal(DVec3::splat(factor)))
        });
    }
}

fn toolpaths(app: &mut App) {
    arranged(app);
    app.shell.workspace.run(Command::Deselect);
    app.shell.workspace.run(Command::Slice);
}

/// Looks at the seams on the back of the last cube from `distance` mm.
fn seams(app: &mut App, distance: f32) {
    let w = &app.shell.workspace;
    let path = w.result(w.plate()).expect("sliced").sliced.toolpath.clone();
    let layer = path.layer_moves(path.layers().len() / 2);
    let seam = layer.rev().find(|i| path.get(*i).is_some_and(|m| m.0.kind == Kind::Seam)).expect("a seam");
    let at = path.position(seam).expect("in the path") + w.plate_origin(w.plate());
    let camera = app.shell.viewport().camera();
    (camera.target, camera.distance, camera.yaw, camera.pitch) = (at, distance, 1.0, 0.5);
}

fn settle_result(app: &mut App) {
    let w = &mut app.shell.workspace;
    while !w.is_idle() || !w.is_sliced(w.plate()) {
        w.tick();
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = args.next().expect("usage: shots DIR [filter]");
    let filter = args.next().unwrap_or_default();
    std::fs::create_dir_all(&dir).expect("create the directory");
    for (name, size, dark, prepare) in SCREENS.iter().filter(|s| s.0.contains(&filter)) {
        let presets = Path::new(&dir).join("presets").join(name);
        _ = std::fs::remove_dir_all(&presets);
        let printers = MockPrinters::default();
        if name.starts_with("printers") {
            let job = PrintJob {
                printer: 1,
                file: "Bracket.gcode".into(),
                duration: Duration::from_secs(5400),
                nozzle: 220.0,
                bed: 55.0,
                level_bed: true,
                timelapse: false,
                start: true,
            };
            printers.send(job, &rslicer_app::jobs::JobCtx::detached()).expect("the mock is idle");
        }
        let prefs = Prefs {
            theme: if *dark { ThemeChoice::Dark } else { ThemeChoice::Light },
            printer: if name.starts_with("first") { "" } else { "Bambu Lab X1 Carbon 0.4 nozzle" }.into(),
            ..Prefs::default()
        };
        let mut harness = Harness::builder()
            .with_size(vec2(size[0], size[1]))
            .with_pixels_per_point(2.0)
            .with_os(egui::os::OperatingSystem::Mac)
            .with_theme(if *dark { Theme::Dark } else { Theme::Light })
            .with_max_steps(64)
            .wgpu()
            .build_eframe(|cc| {
                let services = Services {
                    catalog: Catalog::open(Library::embedded(), &presets).0,
                    printers: Arc::new(printers),
                };
                let mut app = App::new(cc, services, prefs, None).expect("the app starts");
                // As the window has on macOS, where the menu bar holds the menus.
                app.shell.menu_button = false;
                prepare(&mut app);
                app
            });
        for _ in 0..600 {
            harness.step();
            let shell = &mut harness.state_mut().shell;
            if shell.workspace.is_idle() && shell.viewport().is_settled() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        if name.starts_with("speed") || name.starts_with("layers") {
            harness.state_mut().shell.viewport().show_layers([0, 60]);
        }
        if name.starts_with("seams") {
            seams(harness.state_mut(), if name.contains("near") { 9.0 } else { 180.0 });
        }
        let pointed = match *name {
            "range" => Some(([29, 119], "Top layer")),
            "range-dark" => Some(([29, 119], "Bottom layer")),
            "range-together" => Some(([79, 79], "Top layer")),
            "range-ends-dark" => Some(([159, 159], "Top layer")),
            "range-moves" => Some(([0, 79], "Move within layer")),
            _ => None,
        };
        if let Some((range, handle)) = pointed {
            harness.state_mut().shell.viewport().show_layers(range);
            harness.run_steps(2);
            let at = harness.get_by_label(handle).rect().center();
            harness.hover_at(at);
        }
        harness.run_steps(12);
        let path = Path::new(&dir).join(format!("{name}.png"));
        harness.render().expect("render").save(&path).expect("write");
        println!("{}", path.display());
    }
}
