//! Reads model files.

use std::path::Path;

use anyhow::{Context, Result};
use rslicer_formats::threemf::Project;
use rslicer_formats::{Contents, Format, FormatError, Options};
use rslicer_model::Object;

use crate::hinted;

/// What a file holds.
pub enum Model {
    /// A project with plates, on which its objects have their places.
    Project(Box<Project>),
    Objects(Vec<Object>),
}

pub fn read(path: &Path) -> Result<Model> {
    let contents = match rslicer_formats::read(path, Options::default()) {
        Err(error @ FormatError::Unsupported(_)) if Format::of(path).is_none() => {
            let known: Vec<_> =
                Format::EXTENSIONS.iter().map(|(extension, _)| format!(".{extension}")).collect();
            let hint = format!("these can be read: {}", known.join(", "));
            return Err(hinted(anyhow::Error::from(error).context(path.display().to_string()), hint));
        }
        contents => contents.with_context(|| path.display().to_string())?,
    };
    Ok(match contents {
        Contents::Project(project) if project.program.has_plates() => Model::Project(project),
        Contents::Project(project) => {
            Model::Objects(project.document.objects.iter().map(|o| (**o).clone()).collect())
        }
        Contents::Scene(scene) => Model::Objects(scene.objects),
    })
}
