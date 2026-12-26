//! Making libraries for others.

use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use toml_edit::DocumentMut;
use zip::write::SimpleFileOptions;

use super::review::{self, ReviewError};
use super::{SourceError, archive, content, list, releases};
use crate::check::Finding;
use crate::names::LibraryId;
use crate::{Libraries, MANIFEST};
use releases::Release;

#[derive(Debug, thiserror::Error)]
pub enum AuthorError {
    #[error("{} is not empty", .0.display())]
    NotEmpty(PathBuf),
    #[error("`{0}` cannot be the id of a library for others; choose one of your own, such as your name")]
    Reserved(LibraryId),
    #[error("{MANIFEST} has no `version`, by which others see that there is something new")]
    NoVersion,
    #[error("the version `{0}` cannot be part of a file name; use digits, letters, `.`, `-` and `_`")]
    BadVersion(String),
    #[error("the library has {} mistakes; the first: {}", .0.len(), .0[0])]
    Mistakes(Vec<Finding>),
    #[error("others could not add this library: {0}")]
    Refused(String),
    #[error(transparent)]
    Source(Box<SourceError>),
}

impl From<SourceError> for AuthorError {
    fn from(error: SourceError) -> Self {
        Self::Source(error.into())
    }
}

impl From<ReviewError> for AuthorError {
    fn from(error: ReviewError) -> Self {
        match error {
            ReviewError::Broken(findings) => Self::Mistakes(findings),
            other => SourceError::from(other).into(),
        }
    }
}

/// What the manifest of a new library says.
#[derive(Clone, Debug)]
pub struct NewLibrary {
    pub id: LibraryId,
    pub name: String,
    pub authors: Vec<String>,
}

/// An archive that others can add.
#[derive(Clone, Debug, PartialEq)]
pub struct Published {
    pub archive: PathBuf,
    /// The list of releases, with this one in it.
    pub index: PathBuf,
    pub release: Release,
    /// How many files are in the archive.
    pub files: usize,
    /// Hints and warnings.
    pub findings: Vec<Finding>,
}

/// Makes a folder for a new library, ready to be shared as a repository. The folder must be empty or not exist; one that
/// only has the files of a new Git repository will do.
pub fn create(folder: &Path, new: &NewLibrary) -> Result<(), AuthorError> {
    if new.id.is_reserved() {
        return Err(AuthorError::Reserved(new.id.clone()));
    }
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => {
            entries.collect::<Result<Vec<_>, _>>().map_err(|error| SourceError::file(folder, error))?
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(SourceError::file(folder, error).into()),
    };
    if entries.iter().any(|entry| entry.file_name() != ".git") {
        return Err(AuthorError::NotEmpty(folder.to_owned()));
    }
    for kind in ["printers", "filaments", "processes", "assets"] {
        let path = folder.join(kind);
        std::fs::create_dir_all(&path).map_err(|error| SourceError::file(&path, error))?;
    }
    let mut manifest = DocumentMut::new();
    manifest["schema"] = toml_edit::value(i64::from(rslicer_config::SCHEMA));
    manifest["id"] = toml_edit::value(new.id.as_str());
    manifest["name"] = toml_edit::value(&new.name);
    manifest["version"] = toml_edit::value("1.0.0");
    manifest["description"] = toml_edit::value("");
    manifest["license"] = toml_edit::value("");
    manifest["authors"] = toml_edit::value(new.authors.iter().collect::<toml_edit::Array>());
    let manifest = format!(
        "# {ABOUT}\n{manifest}\n# Other libraries whose presets are named here. The official one, `rslicer`, needs no entry.\n\
         # [dependencies]\n# other = {{ source = \"https://example.org/other-presets\" }}\n"
    );
    let readme = README.replace("{name}", &new.name).replace("{id}", new.id.as_str());
    for (name, text) in [(MANIFEST, manifest.as_str()), ("README.md", &readme), (".gitignore", IGNORED)] {
        list::write_file(&folder.join(name), text.as_bytes())?;
    }
    Ok(())
}

const ABOUT: &str = "Raise `version` with every change that others should get. See README.md.";

const IGNORED: &str = "\
# Archives made by `rslicer library pack`. Attach them to a release instead.
/dist/
.DS_Store
Thumbs.db
*~
";

const README: &str = "\
# {name}

Presets for the slicer rslicer.

## Use them

Add the address of this repository in rslicer, or on the command line:

```
rslicer library add <address of this repository>
```

## Work on them

- `library.toml` says what this library is. Its presets are called `{id}:<id of the preset>` elsewhere.
- Each printer, filament and process is one file: `printers/<maker>/<model>.toml`, `filaments/<maker>/<product>.toml`,
  `processes/<maker>/<quality>.toml`. The id in the file is its path without the first folder and `.toml`.
- Pictures and bed models go into `assets/`.

A filament that builds on an official one only says what differs:

```toml
schema = 1
kind = \"filament\"
id = \"maker/product\"
name = \"Product\"
extends = \"rslicer:generic/pla\"

[settings.temperature]
nozzle = 215
```

Use the folder while you work on it, and look for mistakes before you share it:

```
rslicer library add .
rslicer library check .
```

## Share them

Push this folder to GitHub, GitLab, Codeberg or any other public Git service. The address of the repository is all that
others need. Raise `version` in `library.toml` whenever they should get an update.

To publish releases instead of the latest state, run `rslicer library pack .` and put the archive and the `index.toml` that
it writes on a web server, both in the same folder.
";

const INDEX_HEAD: &str = "# Releases of this library. Programs take the newest one that they can read.\n\n";

/// Packs a library into an archive in the folder `out`, and lists it in `index.toml` there.
///
/// `base` is the address of the folder that the archive will be in; without it, that is where the index is. `id` renames the
/// library in the archive, which your own library needs, as `my` is somebody else's elsewhere.
pub fn publish(
    folder: &Path,
    out: &Path,
    base: Option<&str>,
    id: Option<&LibraryId>,
    others: &Libraries,
) -> Result<Published, AuthorError> {
    let manifest = review::manifest(folder)?;
    let id = id.unwrap_or(&manifest.id);
    // The official one is published like any other.
    if id.is_reserved() && id.as_str() != LibraryId::OFFICIAL {
        return Err(AuthorError::Reserved(id.clone()));
    }
    let version = &manifest.version;
    if version.trim().is_empty() {
        return Err(AuthorError::NoVersion);
    }
    if !version.chars().all(|c| c.is_ascii_alphanumeric() || ".-_".contains(c)) {
        return Err(AuthorError::BadVersion(version.clone()));
    }
    let mut others = others.clone();
    others.remove(&manifest.id);
    let findings = review::review(folder, &others)?;
    if review::has_errors(&findings) {
        return Err(AuthorError::Mistakes(findings));
    }

    let files = content::files(folder).map_err(SourceError::from)?;
    let data = pack(&files, id)?;
    // Whoever adds it does the same.
    let trial = tempfile::tempdir().map_err(|error| SourceError::file(folder, error))?;
    let accepted = archive::unpack(&data, trial.path()).map_err(|error| error.to_string());
    let accepted =
        accepted.and_then(|_| review::review(trial.path(), &others).map_err(|error| error.to_string()));
    accepted.map_err(AuthorError::Refused)?;

    let name = format!("{id}-{version}.zip");
    let url = match base {
        Some(base) => format!("{}/{name}", base.trim_end_matches('/')),
        None => name.clone(),
    };
    let sha256 = content::hex(&Sha256::digest(&data));
    let release = Release { schema: manifest.schema, version: version.clone(), url, sha256 };
    let (archive, index) = (out.join(name), out.join(super::address::INDEX));
    let (head, listed) = match std::fs::read_to_string(&index) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => (INDEX_HEAD, String::new()),
        other => ("", other.map_err(|error| SourceError::file(&index, error))?),
    };
    let listed = head.to_owned() + &releases::add(&listed, &release).map_err(SourceError::from)?;
    list::write_file(&archive, &data)?;
    list::write_file(&index, listed.as_bytes())?;
    Ok(Published { archive, index, release, files: files.len(), findings })
}

/// The same files give the same bytes.
fn pack(files: &[(String, PathBuf)], id: &LibraryId) -> Result<Vec<u8>, SourceError> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .last_modified_time(zip::DateTime::default());
    for (name, path) in files {
        let failed = |error| SourceError::file(path, error);
        let mut raw = std::fs::read(path).map_err(failed)?;
        if name == MANIFEST {
            // The manifest was read before, so this works.
            if let Ok(mut document) = String::from_utf8_lossy(&raw).parse::<DocumentMut>()
                && let Some(old) = document.get_mut("id").and_then(|item| item.as_value_mut())
            {
                let decor = old.decor().clone();
                *old = id.as_str().into();
                *old.decor_mut() = decor;
                raw = document.to_string().into_bytes();
            }
        }
        zip.start_file(name.as_str(), options).map_err(|error| failed(error.into()))?;
        zip.write_all(&raw).map_err(failed)?;
    }
    let data = zip.finish().map_err(|error| SourceError::file(Path::new(MANIFEST), error.into()))?;
    Ok(data.into_inner())
}
