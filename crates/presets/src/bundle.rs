//! Presets as files to share: single ones as JSON, several as an archive.
//!
//! An archive with a `bundle_structure.json` becomes a bundle, whose presets stay together and cannot be changed. The
//! presets of other archives become the user's own.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Cursor, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use rslicer_config::names::clean_name;
use rslicer_config::{ConfigFile, FileError, Lookup, keys};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value as Json, json};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::catalog::{Catalog, Entry, Files, Pending, Warning, preset_files};
use crate::kind::Kind;
use crate::load::{LoadError, kind_of};
use crate::names::{alias, bare_name};
use crate::preset::{Origin, Preset};
use crate::risks::{MisnamedPrinter, Risk, misnamed, preset_risks};
use crate::store::{FolderLock, Info, StoreError, is_valid_name, write_atomically};

const STRUCTURE: &str = "bundle_structure.json";
const METADATA: &str = "bundle_metadata.json";

/// Where bundles lie in the folder of user presets: those from files, and those that Orca downloaded.
const LOCAL: &str = "_local";
const SUBSCRIBED: &str = "_subscribed";

/// No preset or picture is larger; an archive that says otherwise is meant to fill the disk.
const MAX_FILE: u64 = 64 << 20;
const MAX_FILES: usize = 10_000;

/// The parts of a printer that bundles can bring along: the option for the path, the name in the archive, and the
/// formats.
const BED_ASSETS: [(rslicer_config::Key<Arc<str>>, &str, &[&str]); 2] =
    [(keys::BED_CUSTOM_TEXTURE, "texture", &["png", "svg"]), (keys::BED_CUSTOM_MODEL, "model", &["stl"])];

/// Forgets which files the bed uses. A file from elsewhere could name any file of this computer, which the next
/// export would then pack.
pub fn drop_bed_files(config: &mut rslicer_config::DynamicConfig) {
    for (key, ..) in BED_ASSETS {
        config.remove(key);
    }
}

/// Presets that the user imported together.
#[derive(Clone, Debug)]
pub struct Bundle {
    /// The folder, such as `_local/shop`. The names of its presets start with it.
    pub id: Arc<str>,
    pub metadata: BundleMetadata,
}

/// Orca: PresetBundle.cpp::BundleMetadata
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BundleMetadata {
    #[serde(deserialize_with = "name")]
    pub id: String,
    #[serde(alias = "bundle_id", deserialize_with = "name")]
    pub name: String,
    #[serde(deserialize_with = "name")]
    pub version: String,
    #[serde(alias = "bundle_type")]
    pub description: String,
    #[serde(deserialize_with = "name")]
    pub author: String,
    /// In seconds since 1970.
    pub imported_time: i64,
    pub updated_time: i64,
    pub printer_presets: Vec<String>,
    pub filament_presets: Vec<String>,
    pub print_presets: Vec<String>,
}

fn name<'de, D: serde::Deserializer<'de>>(source: D) -> Result<String, D::Error> {
    Ok(clean_name(&String::deserialize(source)?))
}

#[derive(Debug, thiserror::Error)]
pub enum BundleError {
    #[error("{}: {source}", path.display())]
    Io { path: PathBuf, source: io::Error },
    #[error("not a readable archive: {0}")]
    Archive(#[from] zip::result::ZipError),
    #[error("neither a preset nor an archive of presets: {}", .0.display())]
    UnknownFormat(PathBuf),
    #[error("the archive is too large")]
    TooLarge,
    #[error("the bundle has the unusable id `{0}`")]
    InvalidId(String),
    #[error("the preset `{0}` is not for any known printer")]
    NoPrinter(String),
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// What was imported, and what was not.
#[derive(Debug, Default)]
pub struct Imported {
    pub presets: Vec<Arc<Preset>>,
    /// The id of the bundle, if it was one.
    pub bundle: Option<Arc<str>>,
    pub warnings: Vec<Warning>,
}

impl Imported {
    /// The presets with settings that go further than what they build on, such as G-code of their own. From now on the user
    /// is taken to know them.
    pub fn risks(&self) -> Vec<(&Preset, Vec<Risk>)> {
        let risks = self.presets.iter().map(|preset| (&**preset, preset_risks(preset, &self.presets)));
        risks.filter(|(_, risks)| !risks.is_empty()).collect()
    }

    /// The printers that build on another one than their name says.
    pub fn misnamed_printers(&self) -> Vec<MisnamedPrinter> {
        let printers = self.presets.iter().filter(|preset| preset.kind == Kind::Printer);
        printers.filter_map(|preset| misnamed(preset, &self.presets)).collect()
    }
}

/// The bundles in a folder of user presets.
///
/// Orca: PresetBundle.cpp::load_user_presets
pub(crate) fn list(folder: &Path) -> Vec<(String, BundleMetadata)> {
    let mut bundles = Vec::new();
    for group in [LOCAL, SUBSCRIBED] {
        let Ok(entries) = fs::read_dir(folder.join(group)) else { continue };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !entry.path().is_dir() || !is_valid_name(&name) {
                continue;
            }
            let text = fs::read_to_string(entry.path().join(METADATA)).unwrap_or_default();
            let metadata = serde_json::from_str(&text).unwrap_or_else(|_| BundleMetadata {
                id: name.clone(),
                name: name.clone(),
                ..Default::default()
            });
            bundles.push((format!("{group}/{name}"), metadata));
        }
    }
    bundles.sort_by(|a, b| a.0.cmp(&b.0));
    bundles
}

/// The contents of an archive.
pub(crate) struct Contents {
    files: Vec<(String, Vec<u8>)>,
}

impl Contents {
    fn read(archive: impl Read + Seek) -> Result<Self, BundleError> {
        let mut archive = ZipArchive::new(archive)?;
        if archive.len() > MAX_FILES {
            return Err(BundleError::TooLarge);
        }
        let mut files = Vec::new();
        let mut left = MAX_FILE;
        for i in 0..archive.len() {
            let mut file = archive.by_index(i)?;
            if file.is_dir() {
                continue;
            }
            let name = file.name()?.replace('\\', "/");
            // The size in the header is only a claim.
            let mut data = Vec::new();
            let read = (&mut file).take(left + 1).read_to_end(&mut data);
            left = left.checked_sub(data.len() as u64).ok_or(BundleError::TooLarge)?;
            read.map_err(zip::result::ZipError::Io)?;
            files.push((name, data));
        }
        Ok(Self { files })
    }

    /// A bundle that is already unpacked.
    pub fn from_folder(folder: &Path) -> Self {
        let mut files = Vec::new();
        for kind in Kind::ALL {
            for path in preset_files(&folder.join(kind.name())) {
                match fs::read(&path) {
                    Ok(data) => files.push((path.to_string_lossy().replace('\\', "/"), data)),
                    Err(error) => tracing::warn!(%error, "skipping {}", path.display()),
                }
            }
        }
        Self { files }
    }

    fn get(&self, name: &str) -> Option<&[u8]> {
        self.files.iter().find(|(own, _)| own == name).map(|(_, data)| &**data)
    }

    /// The presets, by the names in the files rather than of the files.
    fn presets(&self, origin: &Origin) -> Files {
        let mut files = Files::default();
        for (path, data) in &self.files {
            let is_json = Path::new(path).extension().is_some_and(|ext| ext.eq_ignore_ascii_case("json"));
            if !is_json || path == STRUCTURE || path.ends_with(&format!("/{STRUCTURE}")) {
                continue;
            }
            add_preset(&mut files, PathBuf::from(path), data, origin.clone());
        }
        files
    }
}

fn add_preset(files: &mut Files, path: PathBuf, data: &[u8], origin: Origin) {
    let parsed = ConfigFile::from_json(&String::from_utf8_lossy(data));
    let issue = match parsed {
        Err(source) => LoadError::File { path: path.clone(), source },
        Ok((file, report)) => match kind_of(&file) {
            None => LoadError::UnknownKind(path.clone()),
            Some(kind) => {
                let name = file.meta.name.clone();
                files.add(Pending {
                    kind,
                    name,
                    origin,
                    path,
                    file,
                    report,
                    info: Info::default(),
                    is_stored: false,
                });
                return;
            }
        },
    };
    files.warnings.push(Warning { file: path, issue: issue.into() });
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs() as i64)
}

/// What exported bundles say about themselves.
fn structure(kind: &str, name: &str) -> Map<String, Json> {
    // Characters that are fine in the name of a preset are so in the name of a folder.
    let fields = json!({
        "version": "",
        "bundle_id": format!("offline_{name}_{}", now()),
        "bundle_type": kind,
    });
    let Json::Object(fields) = fields else { unreachable!("written as one") };
    fields
}

struct Writer<W: Write + Seek>(ZipWriter<W>);

impl<W: Write + Seek> Writer<W> {
    fn add(&mut self, name: &str, data: &[u8]) -> Result<(), BundleError> {
        // No time stamps: the same presets give the same archive.
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        self.0.start_file(name, options)?;
        self.0.write_all(data).map_err(zip::result::ZipError::Io)?;
        Ok(())
    }

    fn finish(mut self, structure: Map<String, Json>) -> Result<(), BundleError> {
        self.add(STRUCTURE, Json::Object(structure).to_string().as_bytes())?;
        self.0.finish()?;
        Ok(())
    }
}

impl Catalog {
    /// Imports a preset (`.json`) or an archive of presets (`.orca_printer`, `.orca_filament`, `.orca_bundle`,
    /// `.bbscfg`, `.bbsflmt`, `.zip`). `replace` decides whether a preset of the user that has the same name is
    /// replaced.
    ///
    /// Orca: PresetBundle.cpp::import_presets
    pub fn import(
        &mut self,
        path: &Path,
        replace: impl FnMut(Kind, &str) -> bool,
    ) -> Result<Imported, BundleError> {
        let failed = |source| BundleError::Io { path: path.to_owned(), source };
        let size = fs::metadata(path).map_err(failed)?.len();
        if size > MAX_FILE {
            return Err(BundleError::TooLarge);
        }
        let data = fs::read(path).map_err(failed)?;
        if data.starts_with(b"PK") {
            let contents = Contents::read(Cursor::new(data))?;
            let fallback = path.file_stem().map(|name| name.to_string_lossy().into_owned());
            return match contents.get(STRUCTURE).and_then(|text| serde_json::from_slice(text).ok()) {
                Some(structure) => self.import_contents(&contents, &structure, &fallback.unwrap_or_default()),
                None => {
                    let mut files = contents.presets(&Origin::User);
                    files.edit(|_, file| drop_bed_files(&mut file.config));
                    self.import_files(files, replace)
                }
            };
        }
        let text = String::from_utf8_lossy(&data);
        if matches!(ConfigFile::from_json(&text), Err(FileError::Json(_) | FileError::NotAnObject)) {
            return Err(BundleError::UnknownFormat(path.to_owned()));
        }
        let mut files = Files::default();
        add_preset(&mut files, path.to_owned(), &data, Origin::User);
        files.edit(|_, file| drop_bed_files(&mut file.config));
        self.import_files(files, replace)
    }

    /// Adds presets as the user's own.
    ///
    /// Orca: PresetBundle.cpp::import_json_presets
    pub(crate) fn import_files(
        &mut self,
        files: Files,
        mut replace: impl FnMut(Kind, &str) -> bool,
    ) -> Result<Imported, BundleError> {
        self.folder()?;
        // Those to replace make room first, but only in memory: their files are replaced when the new ones are
        // written.
        let mut old = Vec::new();
        files.for_each(|kind, name| {
            if let Some(Entry::Own(stored)) = self.get(kind, name)
                && stored.preset.origin == Origin::User
                && replace(kind, name)
            {
                old.push(stored.clone());
            }
        });
        for stored in &old {
            self.forget(stored.preset.kind, &stored.preset.name);
        }
        let before: Vec<_> = Kind::ALL.iter().map(|kind| self.names(*kind)).collect();
        let warnings = self.add_files(files);
        let mut imported = Imported { warnings, ..Imported::default() };
        for stored in old {
            // Did not work out after all.
            if self.get(stored.preset.kind, &stored.preset.name).is_none() {
                self.insert(stored);
            }
        }
        for (kind, before) in Kind::ALL.into_iter().zip(before) {
            for name in self.names(kind).into_iter().filter(|name| !before.contains(name)) {
                let written = self.write(kind, &name);
                match written {
                    Ok(preset) => imported.presets.push(preset),
                    Err(error) => {
                        self.forget(kind, &name);
                        imported.warnings.push(Warning { file: PathBuf::from(&*name), issue: error.into() });
                    }
                }
            }
        }
        Ok(imported)
    }

    /// Adds a bundle, or replaces it by a newer version.
    pub(crate) fn import_contents(
        &mut self,
        contents: &Contents,
        structure: &Json,
        fallback: &str,
    ) -> Result<Imported, BundleError> {
        let before = self.snapshot();
        self.import_bundle(contents, structure, fallback).inspect_err(|_| self.reset(before))
    }

    fn import_bundle(
        &mut self,
        contents: &Contents,
        structure: &Json,
        fallback: &str,
    ) -> Result<Imported, BundleError> {
        let mut metadata = BundleMetadata::deserialize(structure).unwrap_or_default();
        if metadata.name.is_empty() {
            metadata.name = fallback.into();
        }
        if metadata.id.is_empty() {
            // Orca makes one up each time. The name lets a newer version replace the older one.
            metadata.id = metadata.name.replace(|c: char| "<>[]:/\\|?*\"".contains(c), "_");
        }
        if !is_valid_name(&metadata.id) {
            return Err(BundleError::InvalidId(metadata.id));
        }
        let id: Arc<str> = format!("{LOCAL}/{}", metadata.id).into();
        let origin = Origin::Bundle(id.clone());
        let folder = self.folder()?.to_owned();
        let target = folder.join(&*id);
        let _lock = FolderLock::take(&folder)?;

        // Check the presets here before anything is written.
        self.drop_own(|other| *other != origin);
        let mut files = contents.presets(&origin);
        let mut assets = Vec::new();
        files.edit(|path, file| {
            drop_bed_files(&mut file.config);
            for (key, stem, formats) in BED_ASSETS {
                let entry = structure.pointer("/printer_asset").and_then(|printers| {
                    printers.get(path.to_string_lossy().as_ref())?.get(key.id.key())?.as_str()
                });
                let Some(entry) = entry.filter(|entry| is_asset(entry, stem, formats)) else { continue };
                if let Some(data) = contents.get(entry) {
                    let place = target.join(entry);
                    file.config.set(key, place.to_string_lossy().as_ref().into());
                    assets.push((place, data));
                }
            }
        });
        let mut imported =
            Imported { warnings: self.add_files(files), bundle: Some(id.clone()), presets: Vec::new() };
        let own = Kind::ALL.into_iter().flat_map(|kind| self.own(kind));
        let presets: Vec<_> = own.filter(|stored| stored.preset.origin == origin).cloned().collect();
        let names = |kind| {
            let names = presets.iter().filter(|stored| stored.preset.kind == kind);
            names.map(|stored| bare_name(&stored.preset.name).to_owned()).collect()
        };
        metadata.printer_presets = names(Kind::Printer);
        metadata.filament_presets = names(Kind::Filament);
        metadata.print_presets = names(Kind::Process);
        metadata.imported_time = now();

        // A new folder takes the place of the old one when it is complete.
        let staging = folder.join(LOCAL).join(format!(".{}.tmp", metadata.id));
        let _ = fs::remove_dir_all(&staging);
        for (place, data) in assets {
            let place = staging.join(place.strip_prefix(&target).expect("made from it"));
            write_atomically(&place, data)?;
        }
        for stored in &presets {
            let preset = &stored.preset;
            let mut path = staging.join(preset.kind.name());
            if preset.parent.is_none() {
                path.push("base");
            }
            path.push(format!("{}.json", bare_name(&preset.name)));
            write_atomically(&path, stored.to_file().to_json().as_bytes())?;
        }
        let text = serde_json::to_string_pretty(&metadata).expect("plain fields");
        write_atomically(&staging.join(METADATA), text.as_bytes())?;
        let old = folder.join(LOCAL).join(format!(".{}.old", metadata.id));
        let _ = fs::remove_dir_all(&old);
        if target.exists() {
            fs::rename(&target, &old).map_err(StoreError::io(&target))?;
        }
        fs::rename(&staging, &target).map_err(StoreError::io(&target))?;
        let _ = fs::remove_dir_all(&old);
        for stored in &presets {
            self.update_children(&stored.preset);
        }

        self.bundles.retain(|bundle| bundle.id != id);
        self.bundles.push(Bundle { id, metadata });
        self.bundles.sort_by(|a, b| a.id.cmp(&b.id));
        imported.presets = presets.into_iter().map(|stored| stored.preset).collect();
        Ok(imported)
    }

    /// Removes a bundle and its presets. Fails if presets of the user are based on them.
    pub fn remove_bundle(&mut self, id: &str) -> Result<(), StoreError> {
        let Some(index) = self.bundles.iter().position(|bundle| *bundle.id == *id) else {
            return Err(StoreError::NotFound(id.into()));
        };
        let origin = Origin::Bundle(id.into());
        let own = Kind::ALL.into_iter().flat_map(|kind| self.own(kind));
        let others = own.filter(|stored| stored.preset.origin != origin);
        let dependent = others.filter(|o| o.preset.parent.as_ref().is_some_and(|p| p.origin == origin));
        let by: Vec<_> = dependent.map(|stored| stored.preset.name.clone()).collect();
        if !by.is_empty() {
            return Err(StoreError::InUse { name: self.bundles[index].metadata.name.clone(), by });
        }
        let folder = self.folder()?;
        let _lock = FolderLock::take(folder)?;
        let path = folder.join(id);
        fs::remove_dir_all(&path).map_err(StoreError::io(&path))?;
        self.drop_own(|other| *other != origin);
        self.bundles.remove(index);
        Ok(())
    }

    /// Writes a printer with some of its filaments and processes as `.orca_printer`. Pictures and models of its bed
    /// are included, passwords are not.
    ///
    /// Orca: CreatePresetsDialog.cpp::ExportConfigsDialog::archive_preset_bundle_to_file
    pub fn export_printer(
        &self,
        printer: &Arc<Preset>,
        others: &[Arc<Preset>],
        out: impl Write + Seek,
    ) -> Result<(), BundleError> {
        let mut archive = Writer(ZipWriter::new(out));
        let name = bare_name(&printer.name);
        let mut structure = structure("printer config bundle", name);
        structure.insert("printer_preset_name".into(), name.into());

        let entry = format!("printer/{name}.json");
        let mut file = self.file_of(printer);
        let mut assets = Map::new();
        for (key, stem, formats) in BED_ASSETS {
            let stored = printer.config.get_or_default(key);
            // The path means nothing on another computer.
            file.config.remove(key);
            let path = Path::new(&*stored);
            let format = path.extension().map(|ext| ext.to_string_lossy().to_lowercase());
            let Some(format) = format.filter(|format| formats.contains(&&**format)) else { continue };
            match fs::read(path) {
                Ok(data) => {
                    let place = format!("bed/0/{stem}.{format}");
                    archive.add(&place, &data)?;
                    assets.insert(key.id.key().into(), place.into());
                }
                Err(error) => tracing::warn!(%error, "leaving out {}", path.display()),
            }
        }
        if !assets.is_empty() {
            structure.insert("printer_asset".into(), json!({ &entry: assets }));
        }
        archive.add(&entry, file.to_json().as_bytes())?;
        structure.insert("printer_config".into(), json!([entry]));
        for (kind, folder) in [(Kind::Filament, "filament"), (Kind::Process, "process")] {
            let mut entries = Vec::new();
            for preset in others.iter().filter(|preset| preset.kind == kind) {
                let entry = format!("{folder}/{}.json", bare_name(&preset.name));
                if !entries.contains(&entry) {
                    archive.add(&entry, self.export(preset).as_bytes())?;
                    entries.push(entry);
                }
            }
            structure.insert(format!("{folder}_config"), entries.into());
        }
        archive.finish(structure)
    }

    /// Writes the versions of a filament for different printers as `.orca_filament`.
    ///
    /// Orca: CreatePresetsDialog.cpp::ExportConfigsDialog::archive_filament_bundle_to_file
    pub fn export_filament(
        &self,
        filaments: &[Arc<Preset>],
        out: impl Write + Seek,
    ) -> Result<(), BundleError> {
        let mut archive = Writer(ZipWriter::new(out));
        let name = filaments.first().map_or("", |filament| alias(bare_name(&filament.name)));
        let mut structure = structure("filament config bundle", name);
        structure.insert("filament_name".into(), name.into());
        let mut vendors = BTreeMap::<String, Vec<String>>::new();
        for filament in filaments {
            let printers = filament.config.get_or_default(keys::COMPATIBLE_PRINTERS);
            let vendor = printers.iter().find_map(|name| {
                let printer = self.find(Kind::Printer, name)?.preset().ok()?;
                Some(printer.system(self.library())?.vendor().id())
            });
            // Those for all printers belong to nobody in particular.
            let vendor = match vendor {
                Some(vendor) => vendor,
                None if printers.is_empty() => crate::load::FILAMENT_LIBRARY,
                None => return Err(BundleError::NoPrinter(filament.name.to_string())),
            };
            let entry = format!("{vendor}/{}.json", bare_name(&filament.name));
            let entries = vendors.entry(vendor.into()).or_default();
            if !entries.contains(&entry) {
                archive.add(&entry, self.export(filament).as_bytes())?;
                entries.push(entry);
            }
        }
        let vendors =
            vendors.into_iter().map(|(vendor, paths)| json!({ "vendor": vendor, "filament_path": paths }));
        structure.insert("printer_vendor".into(), vendors.collect());
        archive.finish(structure)
    }

    /// The user's presets that are made for a printer: what to suggest for
    /// [`export_printer`](Self::export_printer).
    pub fn made_for(&self, printer: &str) -> Vec<Arc<Preset>> {
        let own = [Kind::Filament, Kind::Process].into_iter().flat_map(|kind| self.own(kind));
        let own = own.filter(|stored| stored.preset.origin == Origin::User);
        let presets = own.map(|stored| stored.preset.clone());
        let names = |preset: &Arc<Preset>| preset.config.get_or_default(keys::COMPATIBLE_PRINTERS);
        presets.filter(|preset| names(preset).iter().any(|name| **name == *printer)).collect()
    }
}

/// Orca: PresetBundle.cpp::pending_bed_assets
fn is_asset(entry: &str, stem: &str, formats: &[&str]) -> bool {
    let mut parts = entry.split('/');
    let is_number = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    parts.next() == Some("bed")
        && parts.next().is_some_and(is_number)
        && parts
            .next()
            .and_then(|name| name.split_once('.'))
            .is_some_and(|(s, f)| s == stem && formats.contains(&f))
        && parts.next().is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_bundles_are_cut() {
        let long = "x".repeat(5000);
        let fields =
            ["id", "name", "version", "author"].map(|key| format!("\"{key}\": \"{long}\"")).join(",");
        let read: BundleMetadata = serde_json::from_str(&format!("{{{fields}}}")).unwrap();
        for name in [read.id, read.name, read.version, read.author] {
            assert_eq!(name.len(), rslicer_config::names::MAX_NAME);
        }
    }
}
