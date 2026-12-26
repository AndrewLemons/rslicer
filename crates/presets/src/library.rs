//! One library, from a folder or packed into one file.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use rayon::prelude::*;

use crate::file::{FileError, PresetFile, read_text, text_of};
use crate::index::{Entry, usual_path};
use crate::manifest::{MANIFEST, Manifest};
use crate::names::{Kind, LibraryId, PresetId, PresetKey, folder as kind_folder};
use crate::pack::{self, Assets, PackError, Texts};
use crate::parse::{self, ParseError};
use crate::preset::{Preset, Problem};

/// What the index of a library has a file for.
type Read = Result<Entry, FileError>;

/// A library and an index of its presets. Settings are read when they are asked for.
#[derive(Debug)]
pub struct Library {
    pub(crate) manifest: Manifest,
    manifest_problems: Vec<Problem>,
    /// Sorted by kind and id.
    pub(crate) entries: Vec<Entry>,
    /// Former ids, sorted, with the index of what has them.
    former: Vec<(Kind, PresetId, u32)>,
    loaded: Box<[OnceLock<Result<Arc<Preset>, Arc<LoadError>>>]>,
    source: Source,
    pub(crate) problems: Vec<FileProblem>,
}

#[derive(Debug)]
enum Source {
    Folder(PathBuf),
    Memory(BTreeMap<Box<str>, Box<[u8]>>),
    Pack {
        pack: Cow<'static, [u8]>,
        texts: Texts,
        assets: Option<Assets>,
        /// The folder that was packed, if it is still there.
        folder: Option<PathBuf>,
    },
}

/// A file of a library that is left out.
#[derive(Debug, thiserror::Error)]
pub enum FileProblem {
    #[error(transparent)]
    Unreadable(#[from] FileError),
    #[error("{file}: `{id}` is already the id of another {kind}, in {other}")]
    Duplicate { file: String, other: String, kind: Kind, id: PresetId },
}

#[derive(Debug, thiserror::Error)]
pub enum LibraryError {
    #[error("{} cannot be read: {error}", .path.display())]
    Folder { path: PathBuf, error: std::io::Error },
    #[error(transparent)]
    Manifest(#[from] FileError),
    #[error(transparent)]
    Pack(#[from] PackError),
    #[error("{} files cannot be used; the first problem: {}", .0.len(), .0[0])]
    Files(Vec<FileProblem>),
    #[error("a library with files that cannot be used cannot be packed: {0}")]
    Incomplete(String),
    #[error(transparent)]
    Load(#[from] LoadError),
}

/// A preset that the index lists cannot be read.
#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    #[error(transparent)]
    File(#[from] FileError),
    #[error(transparent)]
    Pack(#[from] PackError),
    #[error("{file} describes another preset now; the library must be opened again")]
    Changed { file: String },
}

impl From<ParseError> for LoadError {
    fn from(error: ParseError) -> Self {
        Self::File(error.into())
    }
}

/// A picture or a model of a library.
#[derive(Debug, thiserror::Error)]
pub enum AssetError {
    #[error("the library has no file `{0}`")]
    Missing(String),
    #[error("`{0}` is not a path in the `assets` folder of a library")]
    BadPath(String),
    #[error("`{path}` cannot be read: {error}")]
    Read { path: String, error: std::io::Error },
    #[error(transparent)]
    Pack(#[from] PackError),
}

impl Library {
    /// Reads the index of a folder. Files that cannot be read are left out and listed in [`problems`](Self::problems).
    pub fn open_folder(folder: &Path) -> Result<Self, LibraryError> {
        let path = folder.join(MANIFEST);
        let (manifest, manifest_problems) = match read_text(&path) {
            Ok(text) => Manifest::parse(&text, &path.to_string_lossy()).map_err(FileError::from)?,
            Err(FileError::Read { error, .. }) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(FileError::from(Manifest::missing(&path.to_string_lossy())).into());
            }
            Err(error) => return Err(error.into()),
        };
        let mut files = Vec::new();
        for kind in Kind::ALL {
            files.extend(files_below(folder, kind_folder(kind))?);
        }
        files.retain(|(name, _)| name.ends_with(".toml"));
        let read = files
            .into_par_iter()
            .map(|(name, path)| PresetFile::read(&path).map(|file| Entry::new(file.preset(), &name)))
            .collect();
        let mut library = Self::index(manifest, read, Source::Folder(folder.to_owned()));
        library.manifest_problems = manifest_problems;
        Ok(library)
    }

    /// Opens a library whose files are in memory, by their paths in it such as `library.toml` and `printers/a/one.toml`. It
    /// is the same as one in a folder with these files.
    pub fn from_files(
        files: impl IntoIterator<Item = (impl Into<Box<str>>, impl Into<Box<[u8]>>)>,
    ) -> Result<Self, LibraryError> {
        let files: BTreeMap<Box<str>, Box<[u8]>> =
            files.into_iter().map(|(name, content)| (name.into(), content.into())).collect();
        let text = files.get(MANIFEST).ok_or_else(|| FileError::from(Manifest::missing(MANIFEST)))?;
        let (manifest, manifest_problems) =
            Manifest::parse(&text_of(MANIFEST, text)?, MANIFEST).map_err(FileError::from)?;
        let is_preset = |name: &str| {
            let top = name.split_once('/').map(|(top, _)| top);
            Kind::ALL.iter().any(|kind| Some(kind_folder(*kind)) == top)
                && name.ends_with(".toml")
                && !name.split('/').any(|part| part.starts_with('.'))
        };
        let read = files.par_iter().filter(|(name, _)| is_preset(name)).map(|(name, content)| {
            let file = PresetFile::parse(text_of(name, content)?, &format!("{}:{name}", manifest.id))?;
            Ok(Entry::new(file.preset(), name))
        });
        let read = read.collect();
        let mut library = Self::index(manifest, read, Source::Memory(files));
        library.manifest_problems = manifest_problems;
        Ok(library)
    }

    fn index(manifest: Manifest, read: Vec<Read>, source: Source) -> Self {
        let mut problems = Vec::new();
        let mut entries: Vec<Entry> = Vec::with_capacity(read.len());
        for result in read {
            match result {
                Ok(entry) => entries.push(entry),
                Err(error) => problems.push(error.into()),
            }
        }
        // Of several files with one id, the one in the right place counts.
        entries.sort_by(|a, b| {
            (a.kind(), &a.id, a.path.is_some(), &a.path).cmp(&(b.kind(), &b.id, b.path.is_some(), &b.path))
        });
        entries.dedup_by(|later, kept| {
            let is_same = later.kind() == kept.kind() && later.id == kept.id;
            if is_same {
                let file = |entry: &Entry| source.file_name(&manifest.id, entry);
                let (kind, id) = (kept.kind(), kept.id.clone());
                problems.push(FileProblem::Duplicate { file: file(later), other: file(kept), kind, id });
            }
            is_same
        });
        for problem in &problems {
            tracing::warn!("{problem}");
        }
        let mut library = Self::new(manifest, entries, source);
        library.problems = problems;
        library
    }

    /// Opens a library that `pack::pack` wrote, such as one that is embedded in the program.
    pub fn from_pack(pack: impl Into<Cow<'static, [u8]>>) -> Result<Self, PackError> {
        let pack = pack.into();
        let (manifest, entries, texts) = pack::open(&pack)?;
        Ok(Self::new(manifest, entries, Source::Pack { pack, texts, assets: None, folder: None }))
    }

    /// Adds the pictures and models of a packed library.
    pub fn with_assets(mut self, pack: impl Into<Cow<'static, [u8]>>) -> Result<Self, PackError> {
        if let Source::Pack { assets, .. } = &mut self.source {
            *assets = Some(Assets::open(pack.into())?);
        }
        Ok(self)
    }

    /// Names the folder that was packed. It has the pictures and models if there is no pack of them, and what is said about
    /// files leads there.
    pub fn with_folder(mut self, path: impl Into<PathBuf>) -> Self {
        if let Source::Pack { folder, .. } = &mut self.source {
            *folder = Some(path.into());
        }
        self
    }

    fn new(manifest: Manifest, entries: Vec<Entry>, source: Source) -> Self {
        let mut former: Vec<_> = entries
            .iter()
            .zip(0..)
            .flat_map(|(entry, index)| entry.formerly.iter().map(move |id| (entry.kind(), id.clone(), index)))
            .collect();
        former.sort_unstable();
        let loaded = entries.iter().map(|_| OnceLock::new()).collect();
        Self {
            manifest,
            manifest_problems: Vec::new(),
            entries,
            former,
            loaded,
            source,
            problems: Vec::new(),
        }
    }

    pub fn id(&self) -> &LibraryId {
        &self.manifest.id
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// What of the manifest could not be used.
    pub fn manifest_problems(&self) -> &[Problem] {
        &self.manifest_problems
    }

    /// The files that were left out.
    pub fn problems(&self) -> &[FileProblem] {
        &self.problems
    }

    /// The folder this was read or packed from, if it is known.
    pub fn folder(&self) -> Option<&Path> {
        self.source.folder()
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// The presets of one kind, bases included, sorted by id.
    pub fn of_kind(&self, kind: Kind) -> &[Entry] {
        let start = self.entries.partition_point(|entry| entry.kind() < kind);
        let end = self.entries.partition_point(|entry| entry.kind() <= kind);
        &self.entries[start..end]
    }

    /// Finds a preset by its id, or by one that it had before.
    pub fn find(&self, kind: Kind, id: &PresetId) -> Option<&Entry> {
        self.position(kind, id).map(|index| &self.entries[index])
    }

    pub(crate) fn position(&self, kind: Kind, id: &PresetId) -> Option<usize> {
        let current = self.entries.binary_search_by(|entry| (entry.kind(), &entry.id).cmp(&(kind, id)));
        current.ok().or_else(|| {
            let first = self.former.partition_point(|(k, former, _)| (*k, former) < (kind, id));
            let (k, former, index) = self.former.get(first)?;
            (*k == kind && former == id).then_some(*index as usize)
        })
    }

    pub fn key(&self, entry: &Entry) -> PresetKey {
        PresetKey { library: self.id().clone(), id: entry.id.clone() }
    }

    /// The name of a preset's file for people.
    pub fn file_name(&self, entry: &Entry) -> String {
        self.source.file_name(self.id(), entry)
    }

    /// Everything a preset says. It is read once and kept.
    pub fn load(&self, kind: Kind, id: &PresetId) -> Option<Result<Arc<Preset>, Arc<LoadError>>> {
        self.position(kind, id).map(|index| self.load_at(index))
    }

    pub(crate) fn load_at(&self, index: usize) -> Result<Arc<Preset>, Arc<LoadError>> {
        let read = || {
            let entry = &self.entries[index];
            let file: Arc<str> = self.file_name(entry).into();
            let (preset, _) = parse::preset(&self.text_at(index)?, &file)?;
            // The folder may have changed since it was indexed.
            if preset.kind() != entry.kind() || preset.id != entry.id {
                return Err(LoadError::Changed { file: file.to_string() });
            }
            Ok(Arc::new(preset))
        };
        self.loaded[index].get_or_init(|| read().map_err(Arc::new)).clone()
    }

    /// The file of a preset as it is, comments included: to show it, or to copy it into another library.
    pub fn text(&self, kind: Kind, id: &PresetId) -> Option<Result<Cow<'_, str>, LoadError>> {
        self.position(kind, id).map(|index| self.text_at(index))
    }

    pub(crate) fn text_at(&self, index: usize) -> Result<Cow<'_, str>, LoadError> {
        Ok(match &self.source {
            Source::Folder(folder) => read_text(&folder.join(self.entries[index].path()))?.into(),
            Source::Memory(files) => {
                let path = self.entries[index].path();
                text_of(&path, files.get(&*path).expect("the index is of these files"))?
            }
            Source::Pack { pack, texts, .. } => texts.get(pack, index)?.into(),
        })
    }

    /// A file that a preset names, such as `assets/bambu/p1s.png`.
    pub fn asset(&self, path: &str) -> Result<Cow<'_, [u8]>, AssetError> {
        if !is_asset_path(path) {
            return Err(AssetError::BadPath(path.into()));
        }
        let missing = || AssetError::Missing(path.into());
        if let Source::Pack { assets: Some(assets), .. } = &self.source {
            return Ok(assets.get(path).ok_or_else(missing)??);
        }
        if let Source::Memory(files) = &self.source {
            return Ok((&**files.get(path).ok_or_else(missing)?).into());
        }
        match std::fs::read(self.folder().ok_or_else(missing)?.join(path)) {
            Ok(content) => Ok(content.into()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Err(missing()),
            Err(error) => Err(AssetError::Read { path: path.into(), error }),
        }
    }
}

impl Source {
    fn folder(&self) -> Option<&Path> {
        match self {
            Self::Folder(folder) => Some(folder),
            Self::Pack { folder, .. } => folder.as_deref(),
            Self::Memory(_) => None,
        }
    }

    /// The name of a preset's file for people.
    fn file_name(&self, library: &LibraryId, entry: &Entry) -> String {
        match self.folder() {
            Some(folder) => folder.join(entry.path()).to_string_lossy().into_owned(),
            None => format!("{library}:{}", entry.path()),
        }
    }
}

/// Whether a path leads into the `assets` folder of a library and not out of it.
pub(crate) fn is_asset_path(path: &str) -> bool {
    path.strip_prefix("assets/").is_some_and(|rest| {
        !rest.contains(['\\', ':', '\0'])
            && rest.split('/').all(|part| !part.is_empty() && part != "." && part != "..")
    })
}

/// All files below a folder of a library, with their paths from its top, sorted. Links are not followed: they could lead
/// anywhere.
pub(crate) fn files_below(library: &Path, folder: &str) -> Result<Vec<(String, PathBuf)>, LibraryError> {
    let mut files = Vec::new();
    let mut folders = vec![(folder.to_owned(), library.join(folder))];
    while let Some((name, path)) = folders.pop() {
        let failed = |error| LibraryError::Folder { path: path.clone(), error };
        let entries = match std::fs::read_dir(&path) {
            Ok(entries) => entries,
            // Libraries need not have presets of every kind.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(failed(error)),
        };
        for entry in entries {
            let entry = entry.map_err(failed)?;
            let file_name = entry.file_name();
            let file_name = file_name.to_string_lossy();
            if file_name.starts_with('.') {
                continue;
            }
            let name = format!("{name}/{file_name}");
            let kind = entry.file_type().map_err(failed)?;
            if kind.is_dir() {
                folders.push((name, entry.path()));
            } else if kind.is_file() {
                files.push((name, entry.path()));
            }
        }
    }
    files.sort_unstable();
    Ok(files)
}

/// Where a preset is saved in a library folder.
pub fn path_in(folder: &Path, preset: &Preset) -> PathBuf {
    folder.join(usual_path(preset.kind(), &preset.id))
}
