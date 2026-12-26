//! Renders the main screens to PNGs without a window: `cargo run -p rslicer-app --example shots -- DIR [filter]`.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use egui::{Theme, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use glam::{DAffine3, DMat3, DVec3, Vec3};
use rslicer_app::app::{App, Services};
use rslicer_app::engine::{Calibration, Shape};
use rslicer_app::printers::pretend::{self, Pretend};
use rslicer_app::state::catalogue::Scope;
use rslicer_app::state::command::Command;
use rslicer_app::state::customizing::{Accent, Density};
use rslicer_app::state::picking;
use rslicer_app::state::prefs::{Prefs, ThemeChoice, parse_key};
use rslicer_app::state::settings_list::Target;
use rslicer_app::state::shelf::{Shelf, Task};
use rslicer_app::state::stage::{InspectorPage, LibraryTab, Place, Sheet, Surface};
use rslicer_app::state::workspace::{
    Details, Joint, Medium, Motif, NoteAction, NoteKind, Offered, Pending, Request, Sent, SentObject, Sight,
    Size, Tip, Tool, Touch, Workspace,
};
use rslicer_device::{MemorySecretStore, PrinterConfig};
use rslicer_model::PartKind;
use rslicer_presets::sources::Offline;
use rslicer_render::{ColorMode, Kind, Ray};

const P1S: &str = "rslicer:bambu/p1s";

type Screen = (&'static str, [f32; 2], bool, fn(&mut App));

const LARGE: [f32; 2] = [1440.0, 900.0];
/// A window beside others.
const NORMAL: [f32; 2] = [1200.0, 780.0];
/// The smallest window.
const SMALL: [f32; 2] = [900.0, 600.0];

const SCREENS: &[Screen] = &[
    ("empty", LARGE, false, |_| {}),
    ("empty-dark", LARGE, true, |_| {}),
    ("empty-small", SMALL, false, |_| {}),
    ("focus", LARGE, false, |app| {
        model(app);
        app.shell.workspace.run(Command::Focus);
    }),
    ("narrow", [1040.0, 720.0], false, model),
    ("narrow-both", [1040.0, 720.0], false, model),
    ("wide", [2560.0, 1440.0], false, model),
    ("taste-dark", LARGE, true, |app| {
        model(app);
        let prefs = &mut app.shell.workspace.prefs;
        (prefs.accent, prefs.density, prefs.reduce_transparency) = (Accent::Teal, Density::Compact, true);
    }),
    ("busy", LARGE, false, model),
    ("menu-add", LARGE, false, model),
    ("menu-more-dark", SMALL, true, model),
    ("menu-project", LARGE, false, model),
    ("menu-printer", LARGE, false, model),
    ("menu-next-dark", LARGE, true, model),
    ("printers-place", LARGE, false, |app| {
        model(app);
        app.shell.workspace.show(Surface::Place(Place::Printers));
    }),
    ("first-run", NORMAL, false, |_| {}),
    ("first-run-maker", NORMAL, false, |app| app.shell.presets().show_maker("Bambu Lab")),
    ("first-run-printer-dark", NORMAL, true, |app| {
        let model = app.shell.workspace.shelf.models().get(&parse_key(P1S).unwrap()).unwrap().clone();
        app.shell.presets().show_model(&model);
    }),
    ("model", LARGE, false, model),
    ("model-dark", LARGE, true, model),
    ("full-plate", NORMAL, false, |app| {
        app.shell.workspace.run(Command::AddCone);
        app.shell.workspace.scale(1.5);
        app.shell.workspace.run(Command::FillPlate);
    }),
    ("plate-of-others-dark", NORMAL, true, |app| app.shell.workspace.run(Command::AddCube)),
    ("toolpaths", LARGE, false, toolpaths),
    ("toolpaths-dark", LARGE, true, toolpaths),
    ("layers-dark", LARGE, true, toolpaths),
    ("in-turn", NORMAL, false, |app| {
        app.shell.workspace.set_setting(&Target::Print, "sequence.mode", Some("by_object"), None);
        app.shell.workspace.run(Command::AddCube);
        app.shell.workspace.run(Command::Duplicate);
        app.shell.workspace.run(Command::Duplicate);
        app.shell.workspace.run(Command::Deselect);
        app.shell.workspace.run(Command::Arrange);
        while !app.shell.workspace.is_idle() {
            app.shell.workspace.tick();
            std::thread::sleep(Duration::from_millis(5));
        }
        app.shell.workspace.run(Command::Slice);
    }),
    ("layer-menu", NORMAL, false, toolpaths),
    ("layer-gcode-dark", NORMAL, true, toolpaths),
    ("speed-dark", LARGE, true, |app| {
        toolpaths(app);
        settle_result(app);
        app.shell.workspace.color_by(ColorMode::Speed);
        app.shell.workspace.run(Command::GcodeText);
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
        let finished = w.finished().expect("a sliced plate");
        w.export_gcode(finished, &path);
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
    ("paint-supports", LARGE, false, |app| {
        painted(app, Medium::Supports);
        app.shell.workspace.easel.brush.only_overhangs = true;
    }),
    ("paint-color-dark", LARGE, true, |app| painted(app, Medium::Color)),
    ("paint-fill", NORMAL, false, |app| {
        painted(app, Medium::Seam);
        app.shell.workspace.easel.brush.tip = Tip::Fill;
    }),
    ("paint-band", NORMAL, false, |app| {
        painted(app, Medium::Fuzzy);
        app.shell.workspace.easel.brush.tip = Tip::Band;
        app.shell.workspace.easel.brush.height = 6.0;
    }),
    ("painted-model", NORMAL, false, |app| {
        painted(app, Medium::Color);
        app.shell.workspace.run(Command::PaintColor);
    }),
    ("cut-pins", NORMAL, false, |app| {
        app.shell.workspace.run(Command::AddCylinder);
        let w = &mut app.shell.workspace;
        w.scale(2.5);
        w.run(Command::Cut);
        w.knife.as_mut().expect("a plane").joint = Joint::Pins;
        w.place_pins();
        let bounds = w.selection_bounds();
        w.requests.push(Request::Frame(bounds));
    }),
    ("cut-dovetail-dark", NORMAL, true, |app| {
        app.shell.workspace.run(Command::AddCube);
        let w = &mut app.shell.workspace;
        w.scale(2.5);
        w.run(Command::Cut);
        let knife = w.knife.as_mut().expect("a plane");
        knife.joint = Joint::Dovetail;
        (knife.angles.x, knife.turning) = (20.0, true);
        let bounds = w.selection_bounds();
        w.requests.push(Request::Frame(bounds));
    }),
    ("measure", NORMAL, false, |app| {
        model(app);
        closer(app);
        app.shell.workspace.run(Command::Measure);
    }),
    ("lay-flat-dark", NORMAL, true, |app| {
        app.shell.workspace.run(Command::AddCube);
        app.shell.workspace.run(Command::AddCone);
        closer(app);
        app.shell.workspace.run(Command::PlaceOnFace);
    }),
    ("layers", NORMAL, false, |app| {
        app.shell.workspace.run(Command::AddSphere);
        app.shell.workspace.scale(3.0);
        closer(app);
        app.shell.workspace.run(Command::LayerHeights);
        app.shell.workspace.tick();
        app.shell.workspace.adapt_curve(0.4, None);
    }),
    ("brim-ears", NORMAL, false, |app| {
        app.shell.workspace.run(Command::AddCube);
        closer(app);
        app.shell.workspace.run(Command::BrimEars);
        app.shell.workspace.tick();
        app.shell.workspace.add_ears_at_corners(125.0, 1.0, 8.0);
        app.shell.workspace.remove_ear(0);
    }),
    ("text", NORMAL, false, |app| {
        app.shell.workspace.run(Command::AddCylinder);
        app.shell.workspace.scale(2.5);
        closer(app);
        write(app, "Hello\nrslicer");
        app.shell.workspace.change_lettering(|recipe| {
            recipe.how = rslicer_emboss::Emboss { on_surface: true, ..recipe.how };
        });
    }),
    ("text-cut-dark", SMALL, true, |app| {
        app.shell.workspace.run(Command::AddCube);
        app.shell.workspace.scale(2.0);
        closer(app);
        write(app, "No. 7");
        app.shell.workspace.change_lettering(|recipe| {
            recipe.kind = rslicer_model::PartKind::Negative;
            recipe.how.depth = 2.0;
        });
    }),
    ("drawing", NORMAL, false, |app| {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("badge.svg");
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="40mm" height="40mm" viewBox="0 0 40 40">
            <path fill-rule="evenodd" d="M20 1 25 14 39 15 28 24 32 38 20 30 8 38 12 24 1 15 15 14ZM20 14a6 6 0 1 0 .01 0Z"/>
            <text>x</text></svg>"#;
        std::fs::write(&path, svg).unwrap();
        app.shell.draw(&path);
    }),
    ("scripts-dark", NORMAL, true, |app| {
        model(app);
        let commands = "python3 ~/scripts/arcs.py --radius 2;/usr/local/bin/upload --quiet";
        app.shell.workspace.set_setting(
            &Target::Print,
            "output.post_processing_scripts",
            Some(commands),
            None,
        );
        app.shell.workspace.run(Command::Slice);
    }),
    ("scripts-long", NORMAL, false, |app| {
        model(app);
        let words: Vec<String> =
            (1..=70).map(|i| format!("--part-{i} /Volumes/Shared/jobs/{i:03}")).collect();
        let commands = format!("/usr/bin/python3 -c 'import sys';/opt/tools/collect {}", words.join(" "));
        app.shell.workspace.set_setting(
            &Target::Print,
            "output.post_processing_scripts",
            Some(&commands),
            None,
        );
        app.shell.workspace.run(Command::Slice);
    }),
    ("risks", NORMAL, false, |app| {
        model(app);
        let w = &mut app.shell.workspace;
        w.set_setting(&Target::Filament(0), "temperature.nozzle", Some("320"), None);
        w.set_setting(
            &Target::Filament(1),
            "gcode.filament_start",
            Some("M117 Thank you\nM104 S400\nG1 Z-5"),
            None,
        );
        w.set_setting(&Target::Printer, "bed.z_offset", Some("-2"), None);
        w.set_setting(&Target::Printer, "limits.max_acceleration.x", Some("90000"), None);
        for axis in ["y", "z", "e"] {
            w.set_setting(&Target::Printer, &format!("limits.max_acceleration.{axis}"), Some("90000"), None);
            w.set_setting(&Target::Printer, &format!("limits.max_speed.{axis}"), Some("9000"), None);
        }
        let path = std::env::temp_dir().join(format!("rslicer-shot-{}.3mf", std::process::id()));
        w.save(&path);
        settle_work(app);
        // Somebody else opens it.
        app.shell.workspace.proceed(&Pending::New);
        app.shell.workspace.prefs.known_files.clear();
        app.shell.workspace.open(&path, None);
        settle_work(app);
        _ = std::fs::remove_file(path);
    }),
    ("own-settings-dark", NORMAL, true, |app| {
        own_settings(app);
    }),
    ("own-settings-print", NORMAL, false, |app| {
        own_settings(app);
        app.shell.workspace.run(Command::Slice);
        settle_result(app);
        app.shell.workspace.show(Surface::Page(InspectorPage::Send));
    }),
    ("messages", NORMAL, false, |app| {
        model(app);
        let w = &mut app.shell.workspace;
        for name in ["Lid", "Hinge", "Bracket"] {
            w.fail(format!("{name}.step could not be read: the file ends too early."));
        }
        w.note(NoteKind::Success, "Exported Lamp shade - Plate 2.gcode.3mf", None);
        w.note(NoteKind::Info, "Deleted 3 objects", Some(NoteAction::Undo));
    }),
    ("layer-ranges-dark", NORMAL, true, |app| {
        app.shell.workspace.run(Command::AddCylinder);
        closer(app);
        app.shell.workspace.run(Command::LayerHeights);
        let object = app.shell.workspace.document().objects[0].id;
        app.shell.workspace.add_range(object);
        let target = app.shell.workspace.print_target();
        app.shell.workspace.set_setting(&target, "wall.loops", Some("5"), None);
    }),
    ("simplify", NORMAL, false, |app| {
        app.shell.workspace.run(Command::AddTorus);
        app.shell.workspace.scale(2.5);
        app.shell.workspace.run(Command::Simplify);
    }),
    ("combine", SMALL, false, |app| {
        model(app);
        app.shell.workspace.run(Command::SelectAll);
        app.shell.workspace.run(Command::Combine);
    }),
    ("colors", NORMAL, false, |app| colored(app, false)),
    ("colors-added-dark", NORMAL, true, |app| colored(app, true)),
    ("recovery", NORMAL, false, |app| {
        let data = tempfile::tempdir().expect("a folder");
        for name in ["Desk lamp.3mf", "Untitled"] {
            let folder = data.path().join("unsaved").join(name);
            std::fs::create_dir_all(&folder).expect("a folder");
            std::fs::write(folder.join("project.3mf"), "").expect("write");
            std::fs::write(folder.join("about.json"), format!("{{\"name\": \"{name}\"}}")).expect("write");
        }
        app.shell.workspace.keep_copies(data.path());
    }),
    ("details-dark", NORMAL, true, |app| {
        model(app);
        app.shell.workspace.explain(Details {
            title: "Settings of this project".into(),
            sections: vec![
                (
                    "Not known to this version, left out".into(),
                    vec!["new_wall_thing".into(), "zz_top".into()],
                ),
                ("Replaced by something close".into(), vec!["Sparse infill pattern: “hyperwave”".into()]),
            ],
        });
    }),
    ("large", NORMAL, false, |app| {
        let size = Size { copies: 4200, triangles: 118_000_000 };
        app.shell.workspace.ask(Pending::Large { name: "City.3mf".into(), size });
    }),
    ("unsaved-dark", NORMAL, true, |app| {
        model(app);
        app.shell.wants_quit = true;
    }),
    ("stale", NORMAL, false, |app| {
        toolpaths(app);
        settle_result(app);
        app.shell.workspace.set_setting(&Target::Print, "layer.height", Some("0.24"), None);
        app.shell.workspace.set_setting(&Target::Print, "wall.loops", Some("4"), None);
    }),
    ("object", LARGE, false, |app| {
        model(app);
        let w = &mut app.shell.workspace;
        let id = w.document().objects[1].id;
        w.select_object(id, false);
        w.set_setting(&w.print_target(), "sparse_infill.density", Some("40%"), None);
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
        w.show(Surface::Page(InspectorPage::Problems));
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
        app.shell.workspace.show(Surface::Page(InspectorPage::Send));
    }),
    ("print-nozzle", NORMAL, false, |app| {
        toolpaths(app);
        settle_result(app);
        app.shell.workspace.show(Surface::Page(InspectorPage::Send));
    }),
    ("print-dark", NORMAL, true, |app| {
        toolpaths(app);
        settle_result(app);
        app.shell.workspace.prefs.send_to = "idle".into();
        app.shell.workspace.show(Surface::Page(InspectorPage::Send));
    }),
    ("printers", NORMAL, false, |app| {
        model(app);
        app.shell.workspace.show(Surface::Place(Place::Printers));
    }),
    ("printers-busy-dark", NORMAL, true, |app| {
        model(app);
        app.shell.workspace.show(Surface::Place(Place::Printers));
    }),
    ("printers-skip", NORMAL, false, |app| {
        model(app);
        app.shell.workspace.show(Surface::Place(Place::Printers));
        app.shell.workspace.prefs.sent.insert("busy".into(), sent());
    }),
    ("printers-spool-dark", NORMAL, true, |app| {
        model(app);
        app.shell.workspace.show(Surface::Place(Place::Printers));
    }),
    ("printers-problems", NORMAL, false, |app| {
        model(app);
        app.shell.workspace.show(Surface::Place(Place::Printers));
    }),
    ("printers-many", NORMAL, false, |app| {
        model(app);
        app.shell.workspace.show(Surface::Place(Place::Printers));
    }),
    ("printers-none", NORMAL, false, |app| {
        model(app);
        app.shell.workspace.show(Surface::Place(Place::Printers));
    }),
    ("printers-find", NORMAL, false, |app| {
        model(app);
        app.shell.workspace.show(Surface::Place(Place::Printers));
        app.shell.add_connection();
    }),
    ("printers-form", NORMAL, false, |app| {
        model(app);
        app.shell.workspace.show(Surface::Place(Place::Printers));
        app.shell.add_connection();
    }),
    ("printers-trust-dark", NORMAL, true, |app| {
        model(app);
        app.shell.workspace.show(Surface::Place(Place::Printers));
        app.shell.add_connection();
    }),
    ("setup", NORMAL, false, set_up),
    ("setup-dark", NORMAL, true, set_up),
    ("setup-nozzle", NORMAL, false, set_up),
    ("setup-filaments", NORMAL, false, set_up),
    ("setup-filaments-dark", NORMAL, true, set_up),
    ("setup-quality", NORMAL, false, set_up),
    ("provenance", NORMAL, false, |app| {
        set_up(app);
        app.shell.workspace.set_setting(&Target::Print, "top_shell.layers", Some("7"), None);
        app.shell.workspace.save_preset(Scope::Print, 0, Some(("Dense top", Offered::Model)));
        app.shell.find_setting("top solid layers");
        app.shell.workspace.notes.clear();
    }),
    ("save-as", NORMAL, false, |app| {
        set_up(app);
        app.shell.workspace.set_setting(&Target::Print, "wall.loops", Some("4"), None);
    }),
    ("libraries", NORMAL, false, libraries),
    ("libraries-dark", NORMAL, true, libraries),
    ("calibration", NORMAL, false, |app| {
        let wish = app.shell.workspace.wish(0);
        app.shell.workspace.calibrate(Calibration::FlowRate, wish);
        app.shell.workspace.show(Surface::Sheet(Sheet::Calibrate));
    }),
    ("calibrated-dark", NORMAL, true, |app| {
        let wish = app.shell.workspace.wish(0);
        app.shell.workspace.calibrate(Calibration::Temperature, wish);
    }),
    ("presets", NORMAL, false, |app| {
        model(app);
        app.shell.workspace.set_setting(&Target::Filament(0), "temperature.nozzle", Some("215"), None);
        app.shell.workspace.save_preset(Scope::Filament, 0, Some(("My PLA", Offered::Model)));
        app.shell.workspace.notes.clear();
        app.shell.workspace.show(Surface::Sheet(Sheet::Library(LibraryTab::Filaments)));
    }),
    ("presets-printers", NORMAL, false, |app| {
        set_up(app);
        app.shell.workspace.add_printer(&parse_key("rslicer:prusa/mk4s").unwrap(), None, &Default::default());
        app.shell.workspace.show(Surface::Sheet(Sheet::Library(LibraryTab::Printers)));
    }),
    ("invalid", NORMAL, false, |app| {
        model(app);
        app.shell.workspace.run(Command::Deselect);
        app.shell.workspace.set_setting(&Target::Print, "layer.height", Some("0"), None);
    }),
    ("preferences-dark", NORMAL, true, |app| {
        model(app);
        app.shell.workspace.show(Surface::Sheet(Sheet::Preferences));
    }),
    ("shortcuts", NORMAL, false, |app| {
        model(app);
        app.shell.workspace.show(Surface::Sheet(Sheet::Shortcuts));
    }),
    ("small", SMALL, false, model),
    ("small-toolpaths-dark", SMALL, true, toolpaths),
    ("scaled", LARGE, false, |app| {
        model(app);
        app.shell.workspace.prefs.scale = 1.5;
    }),
    ("scaled-most", [1800.0, 1200.0], false, |app| {
        model(app);
        app.shell.workspace.prefs.scale = 2.0;
    }),
    ("scaled-least", LARGE, false, |app| {
        model(app);
        app.shell.workspace.prefs.scale = 0.8;
    }),
];

/// Somebody's P1S with two filaments, of which one is their own.
fn set_up(app: &mut App) {
    app.shell.workspace.run(Command::AddCone);
    let w = &mut app.shell.workspace;
    w.add_printer(&parse_key(P1S).unwrap(), Some("Workshop"), &Default::default());
    w.add_filament();
    w.choose_filament(1, &parse_key("rslicer:bambu/petg-basic").unwrap());
    w.set_setting(&Target::Filament(1), "temperature.nozzle", Some("245"), None);
    w.save_preset(Scope::Filament, 1, Some(("Dried PETG", Offered::Model)));
    w.mark_favorite(rslicer_presets::Kind::Filament, &parse_key("rslicer:bambu/petg-hf").unwrap(), true);
    w.notes.clear();
    w.run(Command::Deselect);
}

/// One library is in use, and another waits for a look.
fn libraries(app: &mut App) {
    set_up(app);
    let library = |id: &str, name: &str, about: &str, filaments: &[(&str, &str, &str)]| {
        let folder = std::env::temp_dir().join("rslicer-shots").join(id);
        _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(folder.join("filaments")).unwrap();
        let text = format!(
            "schema = 1\nid = \"{id}\"\nname = \"{name}\"\nversion = \"1.2\"\ndescription = \"{about}\"\nauthors = [\"Kim\"]\n"
        );
        std::fs::write(folder.join("library.toml"), text).unwrap();
        for (id, name, settings) in filaments {
            let text = format!(
                "schema = 1\nkind = \"filament\"\nid = \"{id}\"\nname = \"{name}\"\n\
                 extends = \"rslicer:bambu/petg-basic\"\n\n[settings]\n{settings}\n"
            );
            std::fs::write(folder.join(format!("filaments/{id}.toml")), text).unwrap();
        }
        folder.display().to_string()
    };
    let print_farm = library(
        "print-farm",
        "Print farm",
        "What our printers run every day.",
        &[("a", "Farm PETG", "flow.ratio = 0.94"), ("b", "Farm PETG matte", "flow.ratio = 0.96")],
    );
    let fast = library(
        "fast",
        "Fast filaments",
        "High temperatures for high speeds.",
        &[
            ("petg", "Fast PETG", "temperature.nozzle = 330"),
            ("glass", "Glass PETG", "gcode.filament_start = \"M104 S340\\nM302 P1\""),
        ],
    );
    let w = &mut app.shell.workspace;
    w.arrange_libraries(Task::Add(print_farm));
    settle_work(app);
    let w = &mut app.shell.workspace;
    let pending = &w.shelf.reviews.first().expect("something to look at").pending;
    let task = Task::Agree(pending.id.clone(), pending.content.hash);
    w.arrange_libraries(task);
    w.arrange_libraries(Task::Add(fast));
    settle_work(app);
    app.shell.workspace.notes.clear();
    app.shell.workspace.show(Surface::Sheet(Sheet::Library(LibraryTab::Libraries)));
}

/// Two objects in two colours, a modifier, some copies, and a second plate.
/// A plate and an object with settings that the rest of the print does not have.
fn own_settings(app: &mut App) {
    model(app);
    let w = &mut app.shell.workspace;
    let (plate, object) = (w.plate(), w.document().objects[0].id);
    w.edit("Change", None, |document| {
        let values = [
            ("temperature.nozzle", "240"),
            ("fan.max_speed", "0"),
            ("spiral_vase.enabled", "0"),
            ("skirt.loops", "2"),
        ];
        for (name, value) in values {
            let id = rslicer_config::OptionId::from_name(name).expect("a setting");
            let plate = document.plates.get_mut(plate).expect("a plate");
            plate.settings.set_text(id, value).expect("a value");
        }
        let object = document.object_mut(object).expect("an object");
        object.settings.set(rslicer_config::keys::WALL_LOOPS, 6);
    });
    w.run(Command::Deselect);
}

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
    w.run(Command::Arrange);
    while !w.is_idle() {
        w.tick();
        std::thread::sleep(Duration::from_millis(5));
    }
    w.notes.clear();
}

/// A ring with stripes in five colours, as it comes from a file with coloured corners.
fn colored(app: &mut App, add: bool) {
    let mesh = rslicer_mesh::shapes::torus(30.0, 12.0, 180, 90);
    let count = mesh.triangles().len();
    let mut text = format!("ply\nformat ascii 1.0\nelement vertex {}\n", count * 3);
    for axis in ["x", "y", "z"] {
        text += &format!("property float {axis}\n");
    }
    for channel in ["red", "green", "blue"] {
        text += &format!("property uchar {channel}\n");
    }
    text += &format!("element face {count}\nproperty list uchar int vertex_indices\nend_header\n");
    let colors = [[222, 74, 52], [245, 182, 66], [64, 145, 108], [48, 99, 176], [240, 236, 224]];
    for i in 0..count {
        let corners = mesh.corners(i);
        let middle = corners.iter().sum::<Vec3>() / 3.0;
        let around = (middle.y.atan2(middle.x) / std::f32::consts::TAU + 0.5) * 15.0;
        let [r, g, b] = colors[(around as usize) % 5];
        for c in corners {
            text += &format!("{} {} {} {r} {g} {b}\n", c.x, c.y, c.z);
        }
    }
    for i in 0..count {
        text += &format!("3 {} {} {}\n", i * 3, i * 3 + 1, i * 3 + 2);
    }
    let folder = tempfile::tempdir().expect("a folder");
    let path = folder.path().join("Ring.ply");
    std::fs::write(&path, text).expect("write");
    let w = &mut app.shell.workspace;
    w.open(&path, None);
    while w.matching.is_none() {
        w.tick();
        std::thread::sleep(Duration::from_millis(5));
    }
    if add {
        w.match_count(5);
        while !w.is_idle() {
            w.tick();
        }
        w.match_new();
    }
    w.run(Command::Deselect);
}

/// A sphere and a cube with some strokes on them.
fn painted(app: &mut App, medium: Medium) {
    let w = &mut app.shell.workspace;
    w.add_filament();
    w.set_color(1, [0xE0, 0x7A, 0x2F], None);
    w.run(Command::AddSphere);
    w.scale(2.0);
    w.run(Command::AddCube);
    w.scale(1.6);
    w.run(Command::Deselect);
    w.run(medium.command());
    w.easel.brush.radius = 4.0;
    let sight = Sight { eye: DVec3::new(100.0, -400.0, 300.0), section: None };
    for (object, state, height) in [(0, 1, 0.6), (0, 2, 0.35), (1, 2, 0.5), (1, 1, 0.8)] {
        w.easel.brush.load(medium, if medium == Medium::Fuzzy { 1 } else { state });
        let (part, copy, bounds) = {
            let object = &w.document().objects[object];
            (object.parts.first().unwrap().clone(), object.instances.first().unwrap().clone(), {
                w.world_bounds(object.instances.first().unwrap())
            })
        };
        let place = w.placement(&copy) * part.transform;
        let mut last = None;
        for step in 0..24 {
            let x = bounds.min.x + bounds.size().x * (0.15 + 0.7 * step as f32 / 23.0);
            let z = bounds.min.z + bounds.size().z * height + (step as f32 * 0.5).sin();
            let origin = Vec3::new(x, bounds.min.y - 50.0, z);
            let home = place.inverse();
            let ray = Ray {
                origin: home.transform_point3(origin.as_dvec3()).as_vec3(),
                direction: home.transform_vector3(DVec3::Y).as_vec3(),
            };
            let Some(hit) = picking::cast(&part.mesh, &ray) else { continue };
            let at = place.transform_point3(ray.at(hit.t).as_dvec3());
            let touch = Touch { part: part.id, copy: copy.id, triangle: hit.triangle, at };
            w.stroke(last.as_ref(), &touch, &sight, false);
            last = Some(touch);
        }
        w.end_stroke();
    }
    w.notes.clear();
    let bounds = w.world_bounds(&w.document().objects[0].instances.first().unwrap().clone());
    w.requests.push(Request::Frame(bounds));
}

/// The same, spread out as the plate would be before slicing.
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
    model(app);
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

fn settle_work(app: &mut App) {
    while !app.shell.workspace.is_idle() {
        app.shell.workspace.tick();
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn settle_result(app: &mut App) {
    let w = &mut app.shell.workspace;
    while !w.is_idle() || !w.is_sliced(w.plate()) {
        w.tick();
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Looks at what is on the plate, not at all of it.
/// Writes on the front of what is selected.
fn write(app: &mut App, text: &str) {
    let workspace = &mut app.shell.workspace;
    workspace.run(Command::SelectAll);
    let middle = workspace.selection_bounds().center().as_dvec3();
    workspace.begin_text(Some((middle - glam::DVec3::Y * 500.0, glam::DVec3::Y)));
    workspace.change_lettering(|recipe| {
        if let Motif::Text(source) = &mut recipe.motif {
            source.text = text.into();
        }
    });
}

fn closer(app: &mut App) {
    let w = &mut app.shell.workspace;
    w.run(Command::SelectAll);
    let bounds = w.selection_bounds();
    w.run(Command::Deselect);
    w.requests.push(Request::Frame(bounds));
}

/// The printers that a picture shows.
fn connections(screen: &str) -> Vec<PrinterConfig> {
    let one = |id: &str, name: &str| pretend::config(id, name);
    match screen {
        "printers" => vec![one("idle", "Workshop P1S")],
        "printers-spool-dark" => vec![one("idle", "Workshop P1S")],
        "printers-busy-dark" | "printers-skip" => vec![one("busy", "Workshop P1S")],
        "print-nozzle" => vec![one("other-nozzle", "Workshop P1S")],
        "printers-problems" => vec![one("fault-locked", "Workshop P1S")],
        "printers-many" | "printers-place" | "menu-printer" | "model" | "model-dark" | "print"
        | "print-dark" => vec![
            one("idle", "Workshop P1S"),
            PrinterConfig { model: "Bambu Lab X1 Carbon".into(), ..one("busy", "Upstairs") },
            PrinterConfig { model: "Bambu Lab A1 mini".into(), ..one("away", "Old mini") },
        ],
        _ => Vec::new(),
    }
}

/// A plate that a printer is printing.
fn sent() -> Sent {
    let places = [[40.0, 60.0], [128.0, 60.0], [216.0, 60.0], [84.0, 160.0], [172.0, 160.0]];
    let object = |(i, [x, y]): (usize, [f32; 2])| SentObject {
        number: i as u32 + 1,
        name: format!("Lamp shade {}", i + 1),
        outline: (0..24)
            .map(|step| {
                let angle = step as f32 / 24.0 * std::f32::consts::TAU;
                [x + 32.0 * angle.cos(), y + 32.0 * angle.sin()]
            })
            .collect(),
    };
    Sent {
        // See `pretend`.
        print: "1".into(),
        name: "Lamp shade - Plate 2.gcode.3mf".into(),
        bed: [0.0, 0.0, 256.0, 256.0],
        objects: places.into_iter().enumerate().map(object).collect(),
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
        let prefs = Prefs {
            theme: if *dark { ThemeChoice::Dark } else { ThemeChoice::Light },
            printer: match *name {
                name if name.starts_with("first") => "",
                "plate-of-others-dark" => "rslicer:creality/k1-max",
                _ => P1S,
            }
            .into(),
            connections: connections(name),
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
                    shelf: Shelf::open(&presets, rslicer_library::official_with_assets(), Arc::new(Offline)),
                    network: Arc::new(Pretend),
                    secrets: Arc::new(MemorySecretStore::default()),
                };
                let mut app = App::new(cc, services, prefs, None).expect("the app starts");
                // As the window has on macOS, where the menu bar holds the menus.
                app.shell.menu_button = false;
                app.shell.title_inset = 74.0;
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
        if *name == "narrow-both" {
            harness.state_mut().shell.workspace.run(Command::LeftPanel);
            harness.run_steps(30);
        }
        if name.starts_with("print") {
            // Printers answer on their own time.
            for _ in 0..60 {
                std::thread::sleep(Duration::from_millis(20));
                harness.step();
            }
        }
        if name.starts_with("printers-form") || name.starts_with("printers-trust") {
            harness.get_by_label("Workshop P1S").click();
            harness.run_steps(3);
        }
        if *name == "printers-skip" {
            harness.get_by_label("Skip objects…").click();
            harness.run_steps(10);
            harness.get_by_label("Lamp shade 2").click();
            harness.run_steps(3);
        }
        if *name == "printers-spool-dark" {
            harness.get_by_label("A4: Empty").click();
            harness.run_steps(3);
            harness.get_by_label("Say what it is…").click();
            harness.run_steps(3);
        }
        if name.starts_with("printers-trust") {
            harness.get_by_role_and_label(egui::accesskit::Role::TextInput, "Access code").focus();
            harness.run_steps(2);
            harness
                .get_by_role_and_label(egui::accesskit::Role::TextInput, "Access code")
                .type_text(pretend::ACCESS_CODE);
            harness.run_steps(2);
            harness.get_by_label("Connect").click();
            for _ in 0..20 {
                std::thread::sleep(Duration::from_millis(20));
                harness.step();
            }
        }
        if name.starts_with("scripts") {
            let folder = tempfile::tempdir().unwrap();
            let w = &mut harness.state_mut().shell.workspace;
            let finished = w.finished().expect("a sliced plate");
            w.export_gcode(finished, &folder.path().join("a.gcode"));
            harness.run_steps(5);
        }
        if name.starts_with("speed") || name.starts_with("layers") {
            harness.state_mut().shell.workspace.show_layers([0, 60]);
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
            harness.state_mut().shell.workspace.show_layers(range);
            harness.run_steps(2);
            let at = harness.get_by_label(handle).rect().center();
            harness.hover_at(at);
        }
        if name.starts_with("paint-") {
            // Onto the front of the sphere.
            harness.run_steps(30);
            let w = &harness.state().shell.workspace;
            let bounds = w.world_bounds(&w.document().objects[0].instances[0]);
            let front = bounds.center().with_y(bounds.min.y);
            let at = harness.state_mut().shell.viewport().on_screen(front).expect("in view");
            harness.hover_at(at + vec2(0.0, 40.0));
        }
        if *name == "measure" {
            harness.run_steps(30);
            let w = &harness.state().shell.workspace;
            let places: Vec<glam::Vec3> = w
                .document()
                .objects
                .iter()
                .filter(|object| ["Cylinder", "Cube"].contains(&object.name.as_str()))
                .map(|object| {
                    let bounds = w.world_bounds(&object.instances[0]);
                    let top = bounds.center().with_z(bounds.max.z);
                    if object.name == "Cylinder" { top.with_y(bounds.min.y) } else { top }
                })
                .collect();
            for place in places {
                let at = harness.state_mut().shell.viewport().on_screen(place).expect("in view");
                harness.hover_at(at);
                harness.run_steps(2);
                std::thread::sleep(Duration::from_millis(100));
                harness.drag_at(at);
                harness.drop_at(at);
                harness.run_steps(2);
            }
        }
        if name.starts_with("layer-") && !name.contains("range") {
            harness.run_steps(30);
            let ends = ["Bottom layer", "Top layer"].map(|name| harness.get_by_label(name).rect().center());
            let at = ends[0].lerp(ends[1], 0.4);
            harness.hover_at(at);
            harness.run_steps(2);
            for pressed in [true, false] {
                let (button, modifiers) = (egui::PointerButton::Secondary, egui::Modifiers::NONE);
                harness.event(egui::Event::PointerButton { pos: at, button, pressed, modifiers });
            }
            harness.run_steps(3);
            if name.contains("gcode") {
                harness.get_by_label("Insert G-code…").click();
                harness.run_steps(3);
                harness.event(egui::Event::Text("M117 Insert the nut now\nM300 S440 P200".into()));
            }
        }
        if name.starts_with("lay-flat") {
            harness.run_steps(30);
            let w = &harness.state().shell.workspace;
            let (_, copy) = w.document().instances().next().expect("a cube");
            let bounds = w.world_bounds(copy);
            let top = bounds.center().with_z(bounds.max.z);
            let at = harness.state_mut().shell.viewport().on_screen(top).expect("in view");
            harness.hover_at(at);
        }
        let opened = match *name {
            "setup-nozzle" => Some("Nozzle:"),
            "setup-filaments" => Some("Filament"),
            "setup-filaments-dark" => Some("Filament 2"),
            "setup-quality" => Some("Quality"),
            "save-as" => Some("Save as your own preset"),
            "menu-add" => Some("Add"),
            "menu-more-dark" => Some("More"),
            "menu-project" => Some("Project menu"),
            "menu-printer" => Some("Other printers"),
            "menu-next-dark" => Some("More ways to go on"),
            _ => None,
        };
        if let Some(label) = opened {
            harness.run_steps(10);
            harness
                .query_all_by(|node| {
                    node.label().is_some_and(|it| it == label || label == "Nozzle:" && it.starts_with(label))
                })
                .next()
                .expect(label)
                .click();
            harness.run_steps(3);
        }
        if *name == "provenance" {
            // Onto its name, beside the field.
            harness.run_steps(10);
            let field =
                harness.get_by_role_and_label(egui::accesskit::Role::SpinButton, "Top solid layers").rect();
            let at = field.left_center() - vec2(150.0, 0.0);
            harness.hover_at(at);
            harness.run_steps(2);
            harness.drag_at(at);
            harness.drop_at(at);
            harness.run_steps(4);
            // What counts says which file it is in.
            let own = harness.query_all_by_label("Dense top").last().expect("a row").rect();
            harness.hover_at(own.center());
            harness.run_steps(40);
        }
        if *name == "busy" {
            harness.state_mut().shell.workspace.run(Command::Slice);
            harness.run_steps(2);
        } else {
            harness.run_steps(12);
        }
        let path = Path::new(&dir).join(format!("{name}.png"));
        harness.render().expect("render").save(&path).expect("write");
        println!("{}", path.display());
    }
}
