//! Printers and what is sent to them, in every state that matters.

use egui::accesskit::Role;
use rslicer_app::state::printer::Mood;
use rslicer_app::state::stage::PrinterPage;
use rslicer_app::state::workspace::Parcel;
use rslicer_device::{AfterUpload, HostKind, UploadJob};

use super::*;

pub const SCREENS: &[Screen] = &[
    ("printers-none", LARGE, false, place),
    ("printers-unconnected", LARGE, false, place),
    ("printers-idle", LARGE, false, place),
    ("printers-busy", LARGE, false, place),
    ("printers-busy-dark", NORMAL, true, place),
    ("printers-busy-small", SMALL, false, place),
    ("printers-busy-scaled", LARGE, false, |app| {
        app.shell.workspace.prefs.scale = 2.0;
        place(app);
    }),
    ("printers-busy-compact", NORMAL, false, |app| {
        app.shell.workspace.prefs.density = Density::Compact;
        place(app);
    }),
    ("printers-paused", LARGE, false, place),
    ("printers-paused-dark", NORMAL, true, place),
    ("printers-away", NORMAL, false, place),
    ("printers-locked", NORMAL, false, place),
    ("printers-klipper", LARGE, false, place),
    ("printers-sections", [1440.0, 1500.0], false, place),
    ("printers-sections-dark", [1440.0, 1500.0], true, place),
    ("printers-three", LARGE, false, place),
    ("printers-three-printing", LARGE, false, |app| {
        model(app);
        send(app);
    }),
    ("printers-twelve", LARGE, false, place),
    ("printers-twelve-dark", NORMAL, true, place),
    ("printers-twelve-small", SMALL, false, place),
    ("printers-list", LARGE, false, listed),
    ("printers-list-dark", NORMAL, true, listed),
    ("printers-list-small", SMALL, false, listed),
    ("printers-list-scaled", LARGE, false, |app| {
        app.shell.workspace.prefs.scale = 1.5;
        listed(app);
    }),
    ("printers-own", LARGE, false, sent_there),
    ("printers-own-dark", NORMAL, true, sent_there),
    ("printers-own-small", SMALL, false, sent_there),
    ("printers-own-compact", NORMAL, false, |app| {
        app.shell.workspace.prefs.density = Density::Compact;
        sent_there(app);
    }),
    ("printers-own-scaled", LARGE, false, |app| {
        app.shell.workspace.prefs.scale = 1.25;
        sent_there(app);
    }),
    ("printers-own-camera", LARGE, false, sent_there),
    ("printers-own-stopped", LARGE, false, sent_there),
    ("printers-camera", LARGE, false, place),
    ("printers-camera-small", SMALL, false, place),
    ("chip-menu", NORMAL, false, model),
    ("printers-rename", NORMAL, false, place),
    ("printers-remove", NORMAL, false, place),
    ("printers-emergency-dark", [1200.0, 1100.0], true, place),
    ("printers-failed", NORMAL, false, place),
    ("printers-skip", NORMAL, false, |app| {
        place(app);
        app.shell.workspace.prefs.sent.insert("busy".into(), sent());
    }),
    ("printers-spool-dark", NORMAL, true, place),
    ("adding-1-find", NORMAL, false, adding),
    ("adding-2-code", NORMAL, false, adding),
    ("adding-2-code-small", SMALL, false, adding),
    ("adding-3-wrong", NORMAL, false, adding),
    ("adding-4-trust", NORMAL, false, adding),
    ("adding-4-trust-dark", NORMAL, true, adding),
    ("adding-by-hand", NORMAL, false, adding),
    ("adding-change", NORMAL, false, place),
    ("chip-ready", LARGE, false, model),
    ("chip-busy", SMALL, false, model),
    ("chip-paused", SMALL, false, model),
    ("chip-away", SMALL, false, model),
    ("send-good", NORMAL, false, |app| {
        app.shell.workspace.run(Command::AddCube);
        app.shell.workspace.set_color(0, [0x2b, 0x8c, 0x5a], None);
        send(app);
    }),
    ("send-colors", LARGE, false, |app| {
        model(app);
        send(app);
    }),
    ("send-colors-dark", NORMAL, true, |app| {
        model(app);
        send(app);
    }),
    ("send-colors-small", SMALL, false, |app| {
        model(app);
        send(app);
    }),
    ("send-material", NORMAL, false, |app| {
        app.shell.workspace.run(Command::AddCube);
        app.shell.workspace.choose_filament(0, &parse_key("rslicer:bambu/abs").unwrap());
        send(app);
    }),
    ("send-nozzle", NORMAL, false, |app| {
        app.shell.workspace.run(Command::AddCube);
        send(app);
    }),
    ("send-holder", NORMAL, false, |app| {
        app.shell.workspace.run(Command::AddCube);
        send(app);
    }),
    ("send-uploading", NORMAL, false, |app| {
        app.shell.workspace.run(Command::AddCube);
        send(app);
    }),
    ("send-failed", NORMAL, false, |app| {
        app.shell.workspace.run(Command::AddCube);
        send(app);
    }),
    ("send-low", NORMAL, false, |app| {
        model(app);
        app.shell.workspace.set_color(0, [0x2b, 0x8c, 0x5a], None);
        send(app);
    }),
    ("send-none", NORMAL, false, |app| {
        app.shell.workspace.run(Command::AddCube);
        send(app);
    }),
    ("send-own-settings", NORMAL, false, |app| {
        own_settings(app);
        send(app);
    }),
];

fn place(app: &mut App) {
    app.shell.workspace.show(Surface::Place(Place::Printers));
}

fn listed(app: &mut App) {
    app.shell.workspace.prefs.lists_printers = true;
    place(app);
}

/// A plate of the project is on its way to a printer that will be over half through it.
fn sent_there(app: &mut App) {
    model(app);
    send(app);
}

fn adding(app: &mut App) {
    place(app);
    app.shell.add_connection();
}

fn send(app: &mut App) {
    app.shell.workspace.run(Command::Deselect);
    app.shell.workspace.run(Command::Slice);
    settle_result(app);
    app.shell.workspace.show(Surface::Page(InspectorPage::Send));
}

pub fn connections(screen: &str) -> Vec<PrinterConfig> {
    let one = |id: &str, name: &str| pretend::config(id, name);
    let of = |model: &str, config: PrinterConfig| PrinterConfig { model: model.into(), ..config };
    let three = || {
        vec![
            one("idle", "Workshop"),
            of("Bambu Lab X1 Carbon", one("busy", "Upstairs")),
            of("Bambu Lab A1 mini", one("away", "Old mini")),
        ]
    };
    let name = screen.trim_end_matches("-dark").trim_end_matches("-small");
    match name {
        "printers-none" | "printers-unconnected" | "send-none" => Vec::new(),
        "adding-change" => vec![one("idle", "Workshop")],
        _ if name.starts_with("adding") => Vec::new(),
        _ if name.starts_with("printers-busy") => vec![one("busy", "Workshop")],
        "printers-skip" | "chip-busy" | "printers-sections" => vec![one("busy", "Workshop")],
        "printers-camera" => vec![one("busy-camera", "Workshop")],
        _ if name.starts_with("printers-own") => vec![one("layers-160-camera", "Workshop")],
        "printers-paused" | "chip-paused" => vec![one("busy-paused-fault", "Workshop")],
        "printers-away" | "chip-away" => vec![one("away", "Workshop")],
        "printers-locked" => vec![one("busy-locked", "Workshop")],
        "printers-klipper" | "printers-emergency" => {
            let config = one("voron", "Voron");
            vec![PrinterConfig { kind: HostKind::Moonraker, serial: String::new(), ..of("", config) }]
        }
        "send-nozzle" => vec![one("other-nozzle", "Workshop")],
        "send-holder" => vec![one("idle-holder", "Workshop")],
        "send-colors" | "printers-three" | "printers-three-printing" | "chip-menu" => three(),
        "send-low" => vec![one("idle-low", "Workshop")],
        "printers-twelve" | "printers-list" | "printers-list-scaled" => {
            let models = ["C12", "Bambu Lab X1 Carbon", "Bambu Lab A1 mini", "Bambu Lab A1"];
            let states = ["idle", "busy", "busy-paused-fault", "away"];
            let at = |n: usize| {
                let config = one(&format!("{}-{n}", states[n % 4]), &format!("Farm {}", n + 1));
                of(models[(n + n / 4) % 4], config)
            };
            (0..12).map(at).collect()
        }
        _ if name.starts_with("printers") || name.starts_with("chip") || name.starts_with("send") => {
            vec![one("idle", "Workshop")]
        }
        _ => Vec::new(),
    }
}

/// Whether a scene is one of these.
pub fn has(name: &str) -> bool {
    SCREENS.iter().any(|(known, ..)| *known == name)
}

fn wait(harness: &mut Harness<'static, App>, frames: usize) {
    for _ in 0..frames {
        std::thread::sleep(Duration::from_millis(20));
        harness.step();
    }
}

fn click(harness: &mut Harness<'static, App>, label: &str) {
    harness.query_all_by_label(label).last().unwrap_or_else(|| panic!("no “{label}”")).click();
    harness.run_steps(4);
}

fn choose_voron(harness: &mut Harness<'static, App>) {
    let shell = &harness.state().shell;
    let entries = shell.workspace.printer_entries(&shell.printers);
    if let Some(voron) = entries.iter().find(|entry| entry.name == "Voron") {
        let page = Surface::Printer(PrinterPage::One(voron.id.clone()));
        harness.state_mut().shell.workspace.show(page);
        harness.run_steps(4);
    }
}

fn enter_code(harness: &mut Harness<'static, App>, code: &str) {
    harness.get_by_role_and_label(Role::TextInput, "Access code").focus();
    harness.run_steps(2);
    harness.event(egui::Event::Text(code.into()));
    harness.run_steps(2);
    click(harness, "Connect");
    wait(harness, 20);
}

/// What somebody does before the picture is taken.
pub fn act(name: &str, harness: &mut Harness<'static, App>) {
    if name.starts_with("chip") {
        // Nothing connects before somebody looks.
        place(harness.state_mut());
        wait(harness, 40);
        harness.state_mut().shell.workspace.show(Surface::Place(Place::Prepare));
        harness.run_steps(20);
    }
    wait(harness, 60);
    let shell = &harness.state().shell;
    let entries = shell.workspace.printer_entries(&shell.printers);
    assert!(entries.iter().all(|entry| entry.mood != Mood::Connecting), "{name}: still connecting");
    match name.trim_end_matches("-dark").trim_end_matches("-small") {
        "printers-klipper" | "printers-sections" => {
            choose_voron(harness);
            for part in ["Move", "Maintenance", "Connection", "Profile"] {
                if harness.query_by_label(part).is_some() {
                    click(harness, part);
                    harness.run_steps(16);
                }
            }
        }
        "chip-menu" => click(harness, "Other printers"),
        "printers-three-printing" => {
            click(harness, "Start print");
            wait(harness, 100);
            harness.state_mut().shell.workspace.show(Surface::Printer(PrinterPage::Overview));
            wait(harness, 20);
        }
        _ if name.starts_with("printers-own") => {
            click(harness, "Start print");
            wait(harness, 60);
            place(harness.state_mut());
            wait(harness, 40);
            if name == "printers-own-camera" {
                click(harness, "Camera");
                wait(harness, 60);
            } else if name == "printers-own-stopped" {
                click(harness, "Stop…");
                wait(harness, 20);
                click(harness, "Stop the print");
                wait(harness, 40);
            }
        }
        "printers-rename" => {
            click(harness, "Change or remove this printer");
            click(harness, "Rename…");
        }
        "printers-remove" => {
            click(harness, "Change or remove this printer");
            click(harness, "Disconnect…");
        }
        "printers-emergency" => {
            choose_voron(harness);
            harness.get_by_label("Emergency stop").hover();
            wait(harness, 40);
        }
        "printers-skip" => {
            click(harness, "Skip objects…");
            click(harness, "2  Lamp shade 2");
        }
        "printers-spool" => {
            click(harness, "A4: Empty");
            click(harness, "Choose filament…");
        }
        "printers-failed" => {
            transfer(harness, Path::new("/nowhere/Cube.gcode.3mf"));
            wait(harness, 20);
        }
        "send-failed" => {
            transfer(harness, Path::new("/nowhere/Cube.gcode.3mf"));
            wait(harness, 20);
        }
        "send-uploading" => {
            let path = std::env::temp_dir().join("Cube.gcode.3mf");
            std::fs::write(&path, vec![b'x'; 4000]).unwrap();
            transfer(harness, &path);
            wait(harness, 12);
        }
        "adding-2-code" => click(harness, "Workshop P1S"),
        "adding-3-wrong" => {
            click(harness, "Workshop P1S");
            enter_code(harness, "11111111");
            click(harness, "Yes, connect");
            wait(harness, 20);
        }
        "adding-4-trust" => {
            click(harness, "Workshop P1S");
            enter_code(harness, pretend::ACCESS_CODE);
        }
        "adding-by-hand" => click(harness, "Enter an address"),
        "adding-change" => {
            click(harness, "Change or remove this printer");
            click(harness, "Change the connection…");
        }
        _ => {}
    }
}

fn transfer(harness: &mut Harness<'static, App>, file: &Path) {
    let remote_name = file.file_name().unwrap().to_string_lossy().into_owned();
    let job = UploadJob { file: file.into(), remote_name, after: AfterUpload::Print, ..UploadJob::default() };
    let parcel = Parcel {
        printer: "idle".into(),
        job,
        folder: None,
        sent: None,
        spools: Vec::new(),
        picture: None,
        lines: None,
    };
    assert!(harness.state_mut().shell.printers.send(parcel));
}
