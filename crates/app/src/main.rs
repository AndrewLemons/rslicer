#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rslicer_app::app::{App, Services, window};
use rslicer_app::engine::mock::MockEngine;
use rslicer_app::printers::MockPrinters;
use rslicer_app::state::prefs::Prefs;
use rslicer_presets::{Catalog, Library};
use tracing_subscriber::EnvFilter;

mod measure;

fn main() -> eframe::Result {
    let started = std::time::Instant::now();
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_env("RSLICER_LOG").unwrap_or_else(|_| "warn".into()))
        .with_writer(std::io::stderr)
        .init();
    let mut files: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let measuring = files.first().is_some_and(|f| f.as_os_str() == "--measure");
    if measuring {
        files.remove(0);
    }
    // Measuring must neither depend on nor touch the user's preferences.
    let path = if measuring { None } else { Prefs::path() };
    let prefs = path.as_deref().map(Prefs::load).unwrap_or_default();
    let presets = path.as_deref().and_then(|p| p.parent()).map(|folder| folder.join("presets"));
    let options = eframe::NativeOptions { viewport: window(&prefs), ..Default::default() };
    eframe::run_native(
        "rslicer",
        options,
        Box::new(move |cc| {
            let services = Services {
                engine: Arc::new(MockEngine),
                catalog: catalog(presets.as_deref()),
                printers: Arc::new(MockPrinters::default()),
            };
            let mut app = App::new(cc, services, prefs, path)?;
            app.attach_to_system(&cc.egui_ctx);
            app.shell.open_files(files);
            if measuring {
                return Ok(Box::new(measure::Measure::new(app, started)));
            }
            Ok(Box::new(app))
        }),
    )
}

/// The preset library with the user's own presets. Those that cannot be read must not keep the app from starting.
fn catalog(folder: Option<&Path>) -> Catalog {
    let library = Library::embedded();
    let Some(folder) = folder else { return Catalog::new(library) };
    let (catalog, warnings) = Catalog::open(library, folder);
    for warning in warnings {
        tracing::warn!(file = %warning.file.display(), issue = %warning.issue, "left out a preset");
    }
    catalog
}
