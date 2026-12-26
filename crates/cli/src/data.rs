//! The folder with the user's presets and libraries, and what is in it.

use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::Result;
use rslicer_presets::sources::{DataFolderError, Sources, data_folder};
use rslicer_presets::{Approvals, Libraries, LibraryId};

use crate::{hinted, warn};

// Groups are named after the type, and several are called that.
#[derive(clap::Args)]
#[group(id = "data")]
pub struct Args {
    /// The folder with your presets and libraries, instead of the usual one.
    #[arg(long, global = true, value_name = "DIR")]
    pub datadir: Option<PathBuf>,
    /// Lets a build for development use your own folder.
    #[arg(long, global = true, hide = true)]
    user_data: bool,
}

/// All presets that can be used, and what the user has decided about them.
pub struct Data {
    pub libraries: Libraries,
    /// Where libraries can be had, for projects that name them.
    pub addresses: BTreeMap<LibraryId, String>,
    /// The scripts that the user allowed in the application.
    pub approvals: Option<Approvals>,
}

impl Args {
    /// The same folder as that of the application.
    pub fn find(&self) -> Result<PathBuf> {
        data_folder(self.datadir.clone(), self.user_data).map_err(|error| {
            let hint = match error {
                DataFolderError::Protected(_) => {
                    "give another folder with --datadir DIR, or use yours with --user-data"
                }
                DataFolderError::Empty | DataFolderError::Unknown => "give one with --datadir DIR",
            };
            hinted(error, hint)
        })
    }

    pub fn sources(&self) -> Result<Sources> {
        Ok(Sources::open(&self.find()?, Some(rslicer_library::official()))?)
    }

    /// Reads everything, with warnings about what cannot be used.
    pub fn open(&self) -> Result<Data> {
        // The presets of the program are always there.
        if self.datadir.is_none() && self.find().is_err() {
            let mut libraries = Libraries::new();
            libraries.insert(rslicer_library::official());
            return Ok(Data { libraries, addresses: BTreeMap::new(), approvals: None });
        }
        let sources = self.sources()?;
        let opened = sources.libraries();
        opened.problems.iter().for_each(|problem| warn(&problem.to_string()));
        // Files that are left out.
        let files = opened.libraries.iter().flat_map(|library| library.problems());
        files.for_each(|problem| warn(&problem.to_string()));
        let approvals = Approvals::open(&self.find()?);
        let approvals = approvals.inspect_err(|error| warn(&error.to_string())).ok();
        Ok(Data { libraries: opened.libraries, addresses: sources.addresses(), approvals })
    }

    pub fn libraries(&self) -> Result<Libraries> {
        Ok(self.open()?.libraries)
    }
}
