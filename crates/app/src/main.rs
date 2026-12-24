#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;

use rslicer_app::app::{App, Services, window};
use rslicer_app::printers::Lan;
use rslicer_app::state::datadir;
use rslicer_app::state::prefs::{Loaded, Prefs};
use rslicer_device::SystemSecretStore;
use rslicer_presets::{Catalog, Library};
use tracing_subscriber::EnvFilter;

mod measure;

fn main() -> eframe::Result {
    let started = std::time::Instant::now();
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_env("RSLICER_LOG").unwrap_or_else(|_| "warn".into()))
        .with_writer(std::io::stderr)
        .init();
    let Arguments { files, measuring, folder, user_data } = arguments(std::env::args_os().skip(1));
    // Measuring must neither depend on nor touch the user's preferences.
    let folder = if measuring && folder.is_none() {
        None
    } else {
        match datadir::find(folder, user_data) {
            Ok(folder) => Some(folder),
            Err(error) => {
                eprintln!("rslicer-app: {error}");
                std::process::exit(2);
            }
        }
    };
    let path = folder.as_ref().map(|folder| folder.join("preferences.json"));
    let Loaded { mut prefs, damage } = path.as_deref().map(Prefs::load).unwrap_or_default();
    if measuring && prefs.printer.is_empty() {
        // Nothing can be sliced without one.
        prefs.printer = "Bambu Lab P1S 0.4 nozzle".into();
    }
    // Without a copy of a file that could not be read, nothing may take its place.
    let path = path.filter(|_| damage.as_ref().is_none_or(|damage| damage.backup.is_ok()));
    #[cfg(target_os = "macos")]
    rslicer_app::mac::accept_files();
    let options = eframe::NativeOptions { viewport: window(&prefs), ..Default::default() };
    eframe::run_native(
        "rslicer",
        options,
        Box::new(move |cc| {
            let (catalog, warnings) = match &folder {
                Some(folder) => Catalog::open(Library::embedded(), folder.join("presets")),
                None => (Catalog::new(Library::embedded()), Vec::new()),
            };
            let secrets = Arc::new(SystemSecretStore::default());
            let services = Services { catalog, network: Arc::new(Lan), secrets };
            let mut app = App::new(cc, services, prefs, path)?;
            if let Some(damage) = &damage {
                app.shell.workspace.report_damage(damage);
            }
            app.shell.workspace.report_presets(&warnings);
            if let Some(folder) = &folder {
                app.shell.workspace.keep_copies(folder);
            }
            app.attach_to_system(&cc.egui_ctx);
            app.shell.open_files(files);
            if measuring {
                return Ok(Box::new(measure::Measure::new(app, started)));
            }
            Ok(Box::new(app))
        }),
    )
}

#[derive(Default)]
struct Arguments {
    files: Vec<PathBuf>,
    /// `--measure`; see [`measure`].
    measuring: bool,
    /// `--datadir DIR`: keeps preferences and presets there.
    folder: Option<PathBuf>,
    /// `--user-data`: see [`datadir::find`].
    user_data: bool,
}

fn arguments(mut given: impl Iterator<Item = OsString>) -> Arguments {
    let mut arguments = Arguments::default();
    while let Some(argument) = given.next() {
        match argument.to_str() {
            Some("--measure") => arguments.measuring = true,
            Some("--user-data") => arguments.user_data = true,
            // Without a folder after it this is a mistake, which must not lead to the user's own data.
            Some("--datadir") => arguments.folder = Some(given.next().unwrap_or_default().into()),
            Some(text) if text.starts_with("--datadir=") => {
                arguments.folder = Some(text["--datadir=".len()..].into());
            }
            _ => arguments.files.push(argument.into()),
        }
    }
    arguments
}
