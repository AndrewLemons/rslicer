//! The folder with the user's presets and libraries, and what is in it.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Result, anyhow};
use rslicer_presets::Libraries;
use rslicer_presets::sources::Sources;

use crate::{hinted, warn};

// Groups are named after the type, and several are called that.
#[derive(clap::Args)]
#[group(id = "data")]
pub struct Args {
    /// The folder with your presets and libraries, instead of the usual one.
    #[arg(long, global = true, value_name = "DIR")]
    datadir: Option<PathBuf>,
    /// Lets a build for development use your own folder.
    #[arg(long, global = true, hide = true)]
    user_data: bool,
}

impl Args {
    /// The same folder as that of the application. Builds for development and tests must not work on it by accident.
    fn find(&self) -> Result<PathBuf> {
        let own =
            directories::ProjectDirs::from("org", "rslicer", "rslicer").map(|d| d.config_dir().to_owned());
        let is_guarded = (cfg!(debug_assertions) || std::env::var_os("NEXTEST").is_some() || is_trial())
            && !self.user_data;
        let chosen =
            self.datadir.clone().filter(|given| !given.as_os_str().is_empty()).or_else(|| own.clone());
        let chosen = chosen.ok_or_else(|| {
            hinted(anyhow!("there is no folder for presets on this system"), "give one with --datadir DIR")
        })?;
        match own {
            Some(own) if is_guarded && real(&chosen).starts_with(real(&own)) => Err(hinted(
                anyhow!(
                    "this is a build for development, which leaves your own presets in {} alone",
                    own.display()
                ),
                "give another folder with --datadir DIR, or use yours with --user-data",
            )),
            _ => Ok(chosen),
        }
    }

    pub fn sources(&self) -> Result<Sources> {
        Ok(Sources::open(&self.find()?, Some(rslicer_library::official()))?)
    }

    /// All presets that can be used, and warnings about those that cannot.
    pub fn libraries(&self) -> Result<Libraries> {
        // Those of the program can always be looked at.
        if self.datadir.is_none() && self.find().is_err() {
            let mut libraries = Libraries::new();
            libraries.insert(rslicer_library::official());
            return Ok(libraries);
        }
        let opened = self.sources()?.libraries();
        for problem in &opened.problems {
            warn(&problem.to_string());
        }
        for library in opened.libraries.iter() {
            report_problems(library);
        }
        Ok(opened.libraries)
    }
}

/// Tells which files of a library are left out.
fn report_problems(library: &Arc<rslicer_presets::Library>) {
    for problem in library.problems() {
        warn(&problem.to_string());
    }
}

/// Whether this program lies where Cargo puts the builds of other profiles than `release`.
fn is_trial() -> bool {
    let program = std::env::current_exe().ok();
    let folder = program.as_deref().and_then(Path::parent);
    folder.is_some_and(|f| !f.ends_with("release") && f.with_file_name("CACHEDIR.TAG").exists())
}

/// Without links and `..`, also if the last folders do not exist yet.
fn real(path: &Path) -> PathBuf {
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    path.canonicalize().unwrap_or_else(|_| match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => real(parent).join(name),
        _ => path,
    })
}
