#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::ffi::OsString;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;

use rslicer_app::app::{App, Services, window};
use rslicer_app::printers::Lan;
use rslicer_app::state::datadir;
use rslicer_app::state::prefs::{Loaded, Prefs};
use rslicer_app::state::shelf::{Shelf, Web};
use rslicer_device::SystemSecretStore;
use tracing_subscriber::EnvFilter;

mod measure;

fn main() -> eframe::Result {
    let started = std::time::Instant::now();
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_env("RSLICER_LOG").unwrap_or_else(|_| "warn".into()))
        .with_writer(std::io::stderr)
        .init();
    let Arguments { files, measuring, folder, user_data } = match arguments(std::env::args_os().skip(1)) {
        Ok(Asked::Start(arguments)) => arguments,
        Ok(Asked::Print(text)) => {
            // Whoever asked may have closed the pipe already.
            let _ = writeln!(std::io::stdout(), "{text}");
            return Ok(());
        }
        Err(error) => {
            eprintln!("rslicer-app: {error}\nTry rslicer-app --help.");
            std::process::exit(2);
        }
    };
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
    // Read while the system prepares the window.
    let shelf = std::thread::spawn({
        let folder = folder.clone();
        move || {
            let built_in = rslicer_library::official_with_assets();
            match folder {
                Some(folder) => Ok(Shelf::open(&folder, built_in, Arc::new(Web))),
                None => Shelf::temporary(built_in),
            }
        }
    });
    let path = folder.as_ref().map(|folder| folder.join("preferences.json"));
    let Loaded { mut prefs, damage } = path.as_deref().map(Prefs::load).unwrap_or_default();
    if measuring && prefs.printer.is_empty() {
        // Nothing can be sliced without one.
        prefs.printer = "rslicer:bambu/p1s".into();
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
            let shelf = shelf.join().map_err(|_| "the presets cannot be read")??;
            let secrets = Arc::new(SystemSecretStore::default());
            let services = Services { shelf, network: Arc::new(Lan), secrets };
            let mut app = App::new(cc, services, prefs, path)?;
            if let Some(damage) = &damage {
                app.shell.workspace.report_damage(damage);
            }
            app.shell.workspace.report_presets();
            app.shell.workspace.offer_old_presets();
            if !measuring {
                app.shell.workspace.look_for_updates();
                app.shell.workspace.look_for_new_version();
            }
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

const HELP: &str = "\
Usage: rslicer-app [options] [--] [files]

Opens projects and models.

  --datadir DIR   Keep preferences and presets in this folder
  --user-data     Let a development build use your own preferences and presets
  --measure       Print launch time, memory and frame times, then quit
  -h, --help      Print this
  -V, --version   Print the version
  --              What follows are files, also if it starts with \"-\"";

const VERSION: &str = concat!("rslicer ", env!("CARGO_PKG_VERSION"));

enum Asked {
    Start(Arguments),
    Print(&'static str),
}

#[derive(Debug, Default, PartialEq)]
struct Arguments {
    files: Vec<PathBuf>,
    /// `--measure`; see [`measure`].
    measuring: bool,
    /// `--datadir DIR`: keeps preferences and presets there.
    folder: Option<PathBuf>,
    /// `--user-data`: see [`datadir::find`].
    user_data: bool,
}

/// What the command line asks for, or what is wrong with it. An option that is not understood must not start the app: that
/// would be on the user's own data.
fn arguments(mut given: impl Iterator<Item = OsString>) -> Result<Asked, String> {
    let mut arguments = Arguments::default();
    while let Some(argument) = given.next() {
        if !argument.as_encoded_bytes().starts_with(b"-") {
            arguments.files.push(argument.into());
            continue;
        }
        match &*argument.to_string_lossy() {
            "--" => arguments.files.extend(given.by_ref().map(PathBuf::from)),
            "-h" | "--help" => return Ok(Asked::Print(HELP)),
            "-V" | "--version" => return Ok(Asked::Print(VERSION)),
            "--measure" => arguments.measuring = true,
            "--user-data" => arguments.user_data = true,
            // Without a folder after it this is a mistake, which `datadir::find` refuses.
            "--datadir" => arguments.folder = Some(given.next().unwrap_or_default().into()),
            text if text.starts_with("--datadir=") => {
                // Not from `text`, which may have lost bytes that are no UTF-8.
                let folder = argument.to_str().ok_or("--datadir=DIR: write this folder as --datadir DIR")?;
                arguments.folder = Some(folder["--datadir=".len()..].into());
            }
            // The Finder of older systems passes a "process serial number".
            text if text.starts_with("-psn_") => {}
            text => return Err(format!("unknown option {text:?}")),
        }
    }
    Ok(Asked::Start(arguments))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start(given: &[&str]) -> Option<Arguments> {
        match arguments(given.iter().map(OsString::from)) {
            Ok(Asked::Start(arguments)) => Some(arguments),
            _ => None,
        }
    }

    #[test]
    fn options_and_files_are_told_apart() {
        let all = start(&["a.stl", "--datadir", "-d", "--measure", "-psn_0_12345", "--user-data", "b.3mf"]);
        let files = vec!["a.stl".into(), "b.3mf".into()];
        assert_eq!(
            all,
            Some(Arguments { files, measuring: true, folder: Some("-d".into()), user_data: true })
        );
        assert_eq!(start(&["--datadir=x y"]).unwrap().folder, Some("x y".into()));
        assert_eq!(start(&["--datadir"]).unwrap().folder, Some("".into()), "refused by `datadir::find`");
        let files = vec!["--help".into(), "-psn_1".into(), "--".into()];
        assert_eq!(start(&["--", "--help", "-psn_1", "--"]), Some(Arguments { files, ..Default::default() }));
    }

    #[test]
    fn unknown_options_are_no_files() {
        for wrong in
            ["--hepl", "-x", "-", "-psn", "--datadirs=x", "--measure=1", "-NSDocumentRevisionsDebugMode"]
        {
            let error = arguments([OsString::from("a.stl"), wrong.into()].into_iter()).err();
            assert!(error.is_some_and(|error| error.contains(wrong)), "{wrong}");
        }
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;
            assert!(arguments([OsString::from_vec(b"-\xFF".to_vec())].into_iter()).is_err());
            let file = OsString::from_vec(b"\xFF.stl".to_vec());
            assert!(matches!(arguments([file].into_iter()), Ok(Asked::Start(a)) if a.files.len() == 1));
        }
    }

    #[test]
    fn help_and_version_win_over_files() {
        for (given, text) in [("--help", HELP), ("-h", HELP), ("--version", VERSION), ("-V", VERSION)] {
            let asked = arguments(["a.stl", given, "--nonsense"].into_iter().map(OsString::from));
            assert!(matches!(asked, Ok(Asked::Print(printed)) if printed == text), "{given}");
        }
    }
}
