//! Presets of OrcaSlicer and Bambu Studio for the user's own library: single files, bundles, and what an installation has.
//!
//! ```text
//! read, read_installation ──► Import ──► ask about the risks of each `incoming` ──► Import::save
//! ```
//!
//! Nothing is written before [`Import::save`]. A preset that inherits from one of a vendor extends the new preset for that, with
//! what is really different. How to reach a printer, and paths of files, are left out.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Cursor, Read};
use std::path::{Path, PathBuf};

use rslicer_config::names::clean_name;
use rslicer_config::{List, Lookup, OptionId, Value, keys};
use rslicer_presets::{
    DEFAULT_COLOR, ImportError, Incoming, Installed, Kind, Libraries, OwnError, OwnLibrary, Preset,
    PresetFile, PresetId, PresetKey, Reference, Saved, Setup,
};
use zip::ZipArchive;

use crate::conf::{LastUsed, OrcaSettings};
use crate::interop::Names;
use crate::make::{Made, Maker, Raw, Wish, folder};

/// No preset is larger; an archive that says otherwise is meant to fill the memory.
const MAX_FILE: u64 = 64 << 20;
const MAX_FILES: usize = 10_000;

/// What was found, ready to be added.
#[derive(Clone, Debug, Default)]
pub struct Import {
    /// Printers first, because others can be made for them.
    pub presets: Vec<Converted>,
    pub left_out: Vec<LeftOut>,
    /// Models that were set up in an installation, to be added with [`OwnLibrary::add_printer`].
    pub printers: Vec<(PresetKey, Installed)>,
    /// Presets of libraries that were marked for use in an installation.
    pub favorites: Vec<(Kind, PresetKey)>,
    /// What was in use last in an installation, as far as it is of the official library.
    pub last: Option<Setup>,
}

/// A preset in our words.
#[derive(Clone, Debug)]
pub struct Converted {
    /// Where it was: a file, or a path in an archive.
    pub file: PathBuf,
    /// What it was called.
    pub name: String,
    /// From a stranger: ask [`Libraries::file_risks`] about it, and use [`Incoming::make_safe`] on it if the user wants that.
    pub incoming: Incoming,
    pub notes: Vec<Note>,
}

/// Something that is not as it was.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum Note {
    /// It inherited from a preset that is not known here, but has enough settings of its own.
    #[error("it was based on “{0}”, which is not known here")]
    UnknownParent(String),
    /// It inherited from a preset that is not known here, and builds on something similar.
    #[error("it was based on “{name}”, which is not known here, and builds on “{instead}” now")]
    SimilarParent { name: String, instead: PresetKey },
    #[error("it was made for the printer “{0}”, which is not known here")]
    UnknownPrinter(String),
    #[error("it was made for the process “{0}”, which is not known here")]
    UnknownProcess(String),
    /// Conditions are formulas in Orca, which files of ours do not have.
    #[error("the condition `{0}` was left out")]
    Condition(String),
    #[error("`{0}` is the path of a file and was left out")]
    File(OptionId),
    #[error("`{0}` tells how to reach a printer and was left out")]
    Connection(OptionId),
    #[error("`{0}` is no setting that is known here")]
    UnknownSetting(String),
    #[error("`{id}` cannot be `{value}`")]
    BadValue { id: OptionId, value: String },
    /// Lists for several nozzles of which some belong to none.
    #[error("the values of `{0}` do not go with the nozzles that the preset is for; the first one is used")]
    Slots(OptionId),
}

/// A file or preset that was not taken over.
#[derive(Debug, Clone)]
pub struct LeftOut {
    pub file: PathBuf,
    pub why: Why,
}

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum Why {
    #[error("it cannot be read: {0}")]
    Unreadable(String),
    #[error("it is not a printer, filament or process preset")]
    UnknownKind,
    #[error("it is based on “{0}”, which is not known here, and says too little to be used without")]
    UnknownParent(String),
    #[error("it is based on itself")]
    Loop,
    /// The presets of vendors are in the official library.
    #[error("it is “{0}”, which is here already")]
    Known(PresetKey),
    #[error("it is not usable: {0}")]
    Unusable(String),
}

/// Nothing could be read at all.
#[derive(Debug, thiserror::Error)]
pub enum ReadError {
    #[error("{}: {source}", path.display())]
    Io { path: PathBuf, source: io::Error },
    #[error("not a readable archive: {0}")]
    Archive(#[from] zip::result::ZipError),
    #[error("neither a preset nor an archive of presets: {}", .0.display())]
    UnknownFormat(PathBuf),
    #[error("the archive is too large")]
    TooLarge,
    #[error("no installation of OrcaSlicer or Bambu Studio: {}", .0.display())]
    NoInstallation(PathBuf),
}

/// A preset could not be added. Those before it were.
#[derive(Debug, thiserror::Error)]
pub enum SaveError {
    #[error(transparent)]
    Own(#[from] OwnError),
    #[error(transparent)]
    Import(#[from] ImportError),
}

/// Reads a preset (`.json`) or an archive of presets (`.orca_printer`, `.orca_filament`, `.orca_bundle`, `.bbscfg`,
/// `.bbsflmt`, `.zip`).
///
// Orca: PresetBundle.cpp::import_presets
pub fn read(path: &Path, libraries: &Libraries) -> Result<Import, ReadError> {
    let data = read_file(path)?;
    let mut found = Files::default();
    if data.starts_with(b"PK") {
        for (name, data) in unpack(&data)? {
            let path = PathBuf::from(name);
            // What describes the archive is no preset.
            let is_about =
                path.file_stem().is_some_and(|name| name == "bundle_structure" || name == "bundle_metadata");
            if is_json(&path) && !is_about {
                found.add(&path, &data, None);
            }
        }
    } else {
        let text = String::from_utf8_lossy(&data);
        if !matches!(
            serde_json::from_str(text.trim_start_matches('\u{feff}')),
            Ok(serde_json::Value::Object(_))
        ) {
            return Err(ReadError::UnknownFormat(path.to_owned()));
        }
        found.add(path, &data, None);
    }
    Ok(convert(found, Maker::new(libraries)).0)
}

fn read_file(path: &Path) -> Result<Vec<u8>, ReadError> {
    let failed = |source| ReadError::Io { path: path.to_owned(), source };
    let file = fs::File::open(path).map_err(failed)?;
    let mut data = Vec::new();
    file.take(MAX_FILE + 1).read_to_end(&mut data).map_err(failed)?;
    if data.len() as u64 > MAX_FILE { Err(ReadError::TooLarge) } else { Ok(data) }
}

/// The files of an archive by their paths in it.
fn unpack(data: &[u8]) -> Result<Vec<(String, Vec<u8>)>, ReadError> {
    let mut archive = ZipArchive::new(Cursor::new(data))?;
    if archive.len() > MAX_FILES {
        return Err(ReadError::TooLarge);
    }
    let mut files = Vec::new();
    let mut left = MAX_FILE;
    for index in 0..archive.len() {
        let mut file = archive.by_index(index)?;
        if file.is_dir() {
            continue;
        }
        let name = file.name()?.replace('\\', "/");
        // The size in the header is only a claim.
        let mut data = Vec::new();
        let read = (&mut file).take(left + 1).read_to_end(&mut data);
        left = left.checked_sub(data.len() as u64).ok_or(ReadError::TooLarge)?;
        read.map_err(zip::result::ZipError::Io)?;
        files.push((name, data));
    }
    Ok(files)
}

fn is_json(path: &Path) -> bool {
    path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
}

#[derive(Default)]
struct Files {
    presets: Vec<Raw>,
    left_out: Vec<LeftOut>,
}

impl Files {
    /// `name` is for files that are called like their preset.
    fn add(&mut self, path: &Path, data: &[u8], name: Option<&str>) {
        let text = String::from_utf8_lossy(data);
        match Raw::parse(path, &text) {
            Ok(mut raw) => {
                if let Some(name) = name {
                    raw.name = name.to_owned();
                }
                self.presets.push(raw);
            }
            Err(why) => self.left_out.push(LeftOut { file: path.to_owned(), why }),
        }
    }

    /// The presets of one account, or of a bundle.
    fn read_folder(&mut self, path: &Path) {
        for kind in Kind::ALL {
            let path = path.join(folder(kind));
            for path in json_files(&path.join("base")).into_iter().chain(json_files(&path)) {
                match read_file(&path) {
                    Ok(data) => self.add(&path, &data, path.file_stem().and_then(OsStr::to_str)),
                    Err(error) => {
                        self.left_out.push(LeftOut { why: Why::Unreadable(error.to_string()), file: path });
                    }
                }
            }
        }
    }
}

/// The preset files directly in a folder, sorted. Backups and the like have other extensions.
fn json_files(folder: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(folder) else { return Vec::new() };
    let paths = entries.filter_map(|entry| Some(entry.ok()?.path()));
    let is_hidden =
        |path: &Path| path.file_name().is_some_and(|name| name.to_string_lossy().starts_with('.'));
    let mut files: Vec<_> =
        paths.filter(|path| is_json(path) && !is_hidden(path) && path.is_file()).collect();
    files.sort();
    files
}

/// Printers come first, because others can be made for them, and processes before the filaments that ask for them.
pub(crate) const ORDER: [Kind; 3] = [Kind::Printer, Kind::Process, Kind::Filament];

/// Makes presets of all files. Also returns what each name became.
fn convert(files: Files, mut maker: Maker) -> (Import, BTreeMap<(Kind, String), PresetKey>) {
    let mut import = Import { left_out: files.left_out, ..Import::default() };
    let all = files.presets;
    let mut became = BTreeMap::new();
    for kind in ORDER {
        for (index, raw) in all.iter().enumerate().filter(|(_, raw)| raw.kind == kind) {
            let made = maker.make(&all, index, Wish::default());
            let done = made.and_then(|(made, notes)| {
                became.insert((kind, raw.name.clone()), made.key().clone());
                match made {
                    Made::Known(found, installed) => {
                        if kind == Kind::Printer {
                            import.printers.push((found.key.clone(), installed));
                        }
                        Err(Why::Known(found.key))
                    }
                    Made::New(_) => {
                        let preset = maker.presets().last().expect("it was just made");
                        // On its own it needs nothing of what came with it, except for the printers it is for.
                        let text =
                            to_own(preset, maker.home()).map_err(|error| Why::Unusable(error.to_string()))?;
                        let incoming = Incoming::parse(&text, &raw.file.to_string_lossy(), &maker.libraries);
                        let incoming = incoming.map_err(|error| Why::Unusable(error.to_string()))?;
                        import.presets.push(Converted {
                            file: raw.file.clone(),
                            name: clean_name(&raw.name),
                            incoming,
                            notes,
                        });
                        Ok(())
                    }
                }
            });
            if let Err(why) = done {
                import.left_out.push(LeftOut { file: raw.file.clone(), why });
            }
        }
        if let Err(error) = maker.publish() {
            // Each file was tried on its own already, so this is not about what is in them.
            tracing::error!("new presets cannot be used by others: {error}");
        }
    }
    (import, became)
}

/// The file of a new preset as one of the user's library.
fn to_own(preset: &Preset, home: &rslicer_presets::LibraryId) -> Result<String, rslicer_presets::EditError> {
    let mut preset = preset.clone();
    preset.id = own_id(&preset.id);
    let rename = |one: &mut Reference| {
        if one.library.as_ref().is_none_or(|library| library == home) {
            *one = own_id(&one.id).into();
        }
    };
    each_reference(&mut preset, rename);
    Ok(PresetFile::new(&preset, "")?.text().to_owned())
}

/// The id of a preset in a project, without the library that it is from.
fn own_id(id: &PresetId) -> PresetId {
    let own = id.as_str().split_once('/').map_or(id.as_str(), |(_, own)| own);
    PresetId::new(own).unwrap_or_else(|_| id.clone())
}

/// What presets that are made here can refer to besides their parent.
fn each_reference(preset: &mut Preset, mut change: impl FnMut(&mut Reference)) {
    for table in preset.offered_for.iter_mut().flatten() {
        table.printer.iter_mut().chain(&mut table.process).for_each(&mut change);
    }
}

/// Reads what an installed OrcaSlicer or Bambu Studio has in its data folder: the presets of the user, and which printers and
/// filaments were in use. `folder` can also be that of one account in it.
pub fn read_installation(folder: &Path, libraries: &Libraries) -> Result<Import, ReadError> {
    let settings = OrcaSettings::read(folder);
    let accounts = accounts(folder, settings.as_ref().ok());
    if accounts.is_empty() && settings.is_err() {
        return Err(ReadError::NoInstallation(folder.to_owned()));
    }
    let mut files = Files::default();
    for account in accounts {
        // Bundles come first, since presets can be based on them.
        for group in ["_local", "_subscribed"] {
            let mut bundles: Vec<_> = (fs::read_dir(account.join(group)).into_iter().flatten())
                .filter_map(|entry| Some(entry.ok()?.path()))
                .filter(|path| path.is_dir())
                .collect();
            bundles.sort();
            bundles.iter().for_each(|bundle| files.read_folder(bundle));
        }
        files.read_folder(&account);
    }
    let (mut import, became) = convert(files, Maker::new(libraries));
    let Ok(settings) = settings else { return Ok(import) };
    let maker = Maker::new(libraries);

    let names = Names::get();
    let mut printers: Vec<(PresetKey, Installed)> = Vec::new();
    for printer in &settings.printers {
        let Some(key) =
            names.model(&printer.model).filter(|key| libraries.find(Kind::Printer, key).is_some())
        else {
            continue;
        };
        let name = format!("{} {} nozzle", printer.model, printer.nozzle);
        let nozzle = printer.nozzle.split_whitespace().next().and_then(|size| size.parse().ok());
        let mut installed = Installed { nozzle: nozzle.into_iter().collect(), ..Installed::default() };
        if let Some(facts) = maker.find(Kind::Printer, &name).and_then(|found| found.facts.into_iter().next())
        {
            installed = installed_by(&facts);
        }
        printers.push((key, installed));
    }
    printers.append(&mut import.printers);
    // Orca has one for each nozzle that somebody has for a printer. Here it is one printer, with the nozzle that was in use
    // last.
    let last = maker.find(Kind::Printer, &settings.printer);
    let last_installed = last.as_ref().and_then(|last| Some(installed_by(last.facts.first()?)));
    for (key, installed) in printers {
        let is_last =
            last.as_ref().is_some_and(|last| last.key == key) && Some(&installed) == last_installed.as_ref();
        match import.printers.iter_mut().find(|(known, _)| *known == key) {
            Some((_, known)) if is_last => *known = installed,
            Some(_) => {}
            None => import.printers.push((key, installed)),
        }
    }

    let find = |kind: Kind, name: &str| {
        let is_new = became.get(&(kind, name.to_owned())).is_some_and(|key| key.library.is_project());
        // New ones have no id in the user's library yet.
        if is_new { None } else { maker.find(kind, name) }
    };
    for name in &settings.filaments {
        if let Some(found) = find(Kind::Filament, name)
            && !import.favorites.contains(&(Kind::Filament, found.key.clone()))
        {
            import.favorites.push((Kind::Filament, found.key));
        }
    }
    let used = settings.last_used.iter().find(|used| used.printer == settings.printer);
    if let Some((used, printer)) = used.zip(find(Kind::Printer, &settings.printer)) {
        let mut in_use = rslicer_presets::PrinterInUse::from(printer.key);
        in_use.installed = printer.facts.first().map(installed_by).unwrap_or_default();
        import.last = restore(libraries, in_use.clone(), used, find)
            .inspect_err(|error| tracing::warn!("what was in use last is not taken over: {error}"))
            .ok();
    }
    Ok(import)
}

fn installed_by(facts: &rslicer_presets::Conditions) -> Installed {
    Installed {
        nozzle: facts.nozzle.first().copied().into_iter().collect(),
        nozzle_flow: facts.nozzle_flow.first().cloned().into_iter().collect(),
        nozzle_material: facts.nozzle_material.first().cloned().into_iter().collect(),
    }
}

/// What Orca would start with. What is not known here is replaced by what is usual for the printer.
///
// Orca: PresetBundle.cpp::load_selections
fn restore(
    libraries: &Libraries,
    printer: rslicer_presets::PrinterInUse,
    used: &LastUsed,
    find: impl Fn(Kind, &str) -> Option<crate::make::Found>,
) -> Result<Setup, rslicer_presets::OfferError> {
    let mut setup = libraries.start(printer.clone())?;
    if let Some(process) = find(Kind::Process, &used.process) {
        setup.process = process.key.into();
    }
    let usual = setup.filaments.first().cloned();
    let filament =
        |name: &String| find(Kind::Filament, name).map(|found| found.key.into()).or_else(|| usual.clone());
    let filaments: Vec<_> = used.filaments.iter().filter_map(filament).collect();
    if !filaments.is_empty() {
        let colors: List<std::sync::Arc<str>> = used.project.get_or_default(keys::PROJECT_FILAMENT_COLORS);
        let color = |index: usize| colors.get(index).filter(|color| !color.is_empty()).cloned();
        let count = filaments.len();
        setup.filaments = filaments;
        setup.project.set(
            keys::PROJECT_FILAMENT_COLORS,
            (0..count).map(|index| color(index).unwrap_or_else(|| DEFAULT_COLOR.into())).collect(),
        );
    }
    libraries.adapt(&mut setup, printer)?;
    // Volumes for other numbers of filaments and nozzles cannot be used. The composition fills in those that belong.
    if let Ok(composition) = libraries.compose(&setup) {
        for (id, value) in used.project.iter().filter(|(id, _)| *id != keys::PROJECT_FILAMENT_COLORS.id) {
            if value.list_len() == composition.config.value(id).and_then(Value::list_len) {
                _ = setup.project.set_value(id, value.clone());
            }
        }
    }
    Ok(setup)
}

/// The folders with presets of the user, that of the account in use first.
fn accounts(folder: &Path, settings: Option<&OrcaSettings>) -> Vec<PathBuf> {
    let has_presets =
        |path: &Path| Kind::ALL.iter().any(|kind| path.join(crate::make::folder(*kind)).is_dir());
    if has_presets(folder) {
        return vec![folder.to_owned()];
    }
    let entries = fs::read_dir(folder.join("user")).into_iter().flatten();
    let mut accounts: Vec<_> =
        entries.filter_map(|entry| Some(entry.ok()?.path())).filter(|path| has_presets(path)).collect();
    let current = settings.map_or("", |settings| &settings.account).trim();
    let current = if current.is_empty() { "default" } else { current };
    accounts.sort_by_key(|path| (path.file_name() != Some(current.as_ref()), path.clone()));
    accounts
}

impl Import {
    /// Adds the presets to the user's own library. Each result can be [undone](OwnLibrary::undo), the last one first.
    ///
    /// Add [`printers`](Self::printers) and [`favorites`](Self::favorites) apart from this: they are choices, not presets.
    pub fn save(&self, own: &OwnLibrary, libraries: &mut Libraries) -> Vec<Result<Saved, SaveError>> {
        // Ids that were taken change on the way, and what comes later must name the new ones.
        let mut renamed: BTreeMap<(Kind, PresetId), PresetId> = BTreeMap::new();
        let mut save = |one: &Converted| -> Result<Saved, SaveError> {
            let preset = one.incoming.preset();
            let mut changed = preset.clone();
            for table in changed.offered_for.iter_mut().flatten() {
                for (kind, list) in [(Kind::Printer, &mut table.printer), (Kind::Process, &mut table.process)]
                {
                    for reference in list.iter_mut().filter(|one| one.library.is_none()) {
                        if let Some(id) = renamed.get(&(kind, reference.id.clone())) {
                            reference.id = id.clone();
                        }
                    }
                }
            }
            let saved = if changed == *preset {
                own.import(libraries, &one.incoming)?
            } else {
                let file = PresetFile::new(&changed, "").map_err(ImportError::from)?;
                let incoming = Incoming::parse(file.text(), &one.file.to_string_lossy(), libraries)?;
                own.import(libraries, &incoming)?
            };
            renamed.insert((preset.kind(), preset.id.clone()), saved.key.id.clone());
            Ok(saved)
        };
        self.presets.iter().map(&mut save).collect()
    }
}

#[cfg(test)]
mod tests {
    use rslicer_presets::{Facts, Section};

    use super::*;

    fn official() -> Libraries {
        let mut libraries = Libraries::new();
        libraries.insert(rslicer_library::official());
        libraries
    }

    fn key(key: &str) -> PresetKey {
        let one: Reference = key.parse().unwrap();
        PresetKey { library: one.library.unwrap(), id: one.id }
    }

    fn write(folder: &Path, name: &str, text: &str) -> PathBuf {
        let path = folder.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        path
    }

    /// The value that a preset has for some nozzle.
    fn value(libraries: &Libraries, kind: Kind, key: &PresetKey, facts: &Facts, setting: &str) -> String {
        let id = OptionId::from_orca_name(setting).unwrap();
        let config = libraries.chain(kind, key).unwrap().resolve(facts);
        config.orca_text(id).unwrap_or_else(|| "unset".into())
    }

    const PLA: &str = r#"{"type": "filament", "name": "My PLA", "from": "User", "inherits": "Bambu PLA Basic @BBL P1S 0.4 nozzle",
        "filament_extruder_variant": ["Direct Drive Standard"], "nozzle_temperature": ["225"], "filament_flow_ratio": ["0.98"],
        "filament_cost": ["12.5"], "version": "2.0.0.0"}"#;

    #[test]
    fn a_filament_extends_what_its_vendor_has() {
        let folder = tempfile::tempdir().unwrap();
        let mut libraries = official();
        let import = read(&write(folder.path(), "My PLA.json", PLA), &libraries).unwrap();
        assert!(import.left_out.is_empty(), "{:?}", import.left_out);
        let one = &import.presets[0];
        assert_eq!(one.notes, []);
        let preset = one.incoming.preset();
        assert_eq!(preset.extends.as_ref().unwrap().to_string(), "rslicer:bambu/pla-basic");
        assert!(preset.offered_for.as_ref().unwrap().iter().all(|table| !table.printer.is_empty()));
        // Only what is different: the flow ratio is that of the vendor with this nozzle, but not with the other one that the
        // file says nothing about. Orca takes the first value for that too.
        let keys: Vec<_> = preset.settings.iter().map(|one| one.id.path()).collect();
        assert!(keys.contains(&"temperature.nozzle") && keys.contains(&"material.price"), "{keys:?}");
        assert!(!keys.contains(&"flow.max_volumetric_speed"));

        let own = OwnLibrary::open(folder.path().join("my"), &mut libraries).unwrap();
        let saved: Vec<_> = import.save(&own, &mut libraries).into_iter().map(Result::unwrap).collect();
        assert_eq!(saved[0].key, key("my:my-pla"));
        let facts = libraries.facts(&key("rslicer:bambu/p1s"), Some(1)).unwrap();
        assert_eq!(value(&libraries, Kind::Filament, &saved[0].key, &facts, "nozzle_temperature"), "225");
        // The same again is another preset with another name only if something is different.
        let again = import.save(&own, &mut libraries).pop().unwrap().unwrap();
        assert_eq!(again.key, saved[0].key);
    }

    #[test]
    fn printers_become_mine_and_their_presets_are_for_them() {
        let folder = tempfile::tempdir().unwrap();
        let mut libraries = official();
        let printer = r#"{"type": "machine", "name": "Garage", "from": "User", "inherits": "Voron 2.4 350 0.4 nozzle",
            "print_host": "192.168.0.7", "printhost_apikey": "secret", "bed_custom_model": "/home/me/bed.stl",
            "machine_max_speed_x": ["400", "100"], "nonsense": "1", "nozzle_diameter": ["0.6"]}"#;
        let process = r#"{"type": "process", "name": "Fast", "from": "User", "inherits": "0.20mm Standard @Voron",
            "compatible_printers": ["Garage", "Voron 2.4 350 0.4 nozzle", "Nobody's"], "wall_loops": "5"}"#;
        let zip = folder.path().join("a.orca_printer");
        let mut writer = zip::ZipWriter::new(fs::File::create(&zip).unwrap());
        for (name, text) in [
            ("process/Fast.json", process),
            ("printer/Garage.json", printer),
            ("bundle_structure.json", "{}"),
            ("notes.json", "[]"),
        ] {
            writer.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            io::Write::write_all(&mut writer, text.as_bytes()).unwrap();
        }
        writer.finish().unwrap();
        let import = read(&zip, &libraries).unwrap();
        assert_eq!(import.left_out.len(), 1, "{:?}", import.left_out);
        let [garage, fast] = &*import.presets else { panic!("{:?}", import.presets) };
        assert_eq!(garage.name, "Garage");
        for note in [
            Note::File(keys::BOOKKEEPING_BED_MODEL.id),
            Note::Connection(keys::CONNECTION_ADDRESS.id),
            Note::Connection(keys::CONNECTION_API_KEY.id),
            Note::UnknownSetting("nonsense".into()),
        ] {
            assert!(garage.notes.contains(&note), "{:?} lack {note:?}", garage.notes);
        }
        let text = PresetFile::new(garage.incoming.preset(), "").unwrap().text().to_owned();
        assert!(!text.contains("secret") && !text.contains("192.168") && !text.contains("bed.stl"), "{text}");
        let Section::Printer(section) = &garage.incoming.preset().section else { panic!() };
        assert_eq!(section.installed.nozzle, [0.6]);
        assert_eq!(fast.notes, [Note::UnknownPrinter("Nobody's".into())]);

        let own = OwnLibrary::open(folder.path().join("my"), &mut libraries).unwrap();
        // The id is taken, so that the process must follow.
        own.add_printer(&mut libraries, &key("rslicer:bambu/p1s"), Some("Garage"), &Installed::default())
            .unwrap();
        let saved: Vec<_> = import.save(&own, &mut libraries).into_iter().map(Result::unwrap).collect();
        assert_ne!(saved[0].key.id.as_str(), "garage");
        let facts = libraries.facts(&saved[0].key, Some(1)).unwrap();
        assert_eq!(facts.nozzle, Some(0.6));
        let found = libraries.find(Kind::Process, &saved[1].key).unwrap();
        assert!(libraries.is_offered(found, &facts));
        assert_eq!(value(&libraries, Kind::Process, &saved[1].key, &facts, "wall_loops"), "5");
        assert_eq!(value(&libraries, Kind::Printer, &saved[0].key, &facts, "machine_max_speed_x"), "400");
        let quiet = facts.with_mode("quiet");
        assert_eq!(value(&libraries, Kind::Printer, &saved[0].key, &quiet, "machine_max_speed_x"), "100");
    }

    #[test]
    fn presets_without_a_known_parent_stand_alone_or_are_left_out() {
        let folder = tempfile::tempdir().unwrap();
        let libraries = official();
        let read = |text: &str| read(&write(folder.path(), "one.json", text), &libraries).unwrap();
        let import = read(
            r#"{"type": "process", "name": "X", "from": "User", "inherits": "Lost", "wall_loops": "4"}"#,
        );
        assert_eq!(import.left_out[0].why, Why::UnknownParent("Lost".into()));
        let import = read(
            r#"{"type": "process", "name": "Größe 1", "from": "User", "inherits": "Lost", "wall_loops": "4", "layer_height": "0.3"}"#,
        );
        assert_eq!(import.presets[0].notes, [Note::UnknownParent("Lost".into())]);
        assert_eq!(import.presets[0].incoming.preset().extends, None);
        let import =
            read(r#"{"type": "process", "name": "X", "from": "User", "inherits": "X", "wall_loops": "4"}"#);
        assert_eq!(import.left_out[0].why, Why::Loop);
        let import = read(r#"{"name": "X"}"#);
        assert_eq!(import.left_out[0].why, Why::UnknownKind);
        // Generic filaments of vendors have a similar one.
        let import = read(
            r#"{"type": "filament", "name": "Y", "from": "User", "inherits": "Nobody Generic PLA", "filament_cost": ["99"]}"#,
        );
        assert!(
            matches!(&*import.presets[0].notes, [Note::SimilarParent { .. }]),
            "{:?}",
            import.presets[0].notes
        );
        let error = super::read(&write(folder.path(), "text.json", "hello"), &libraries).unwrap_err();
        assert!(matches!(error, ReadError::UnknownFormat(_)));
    }

    #[test]
    fn an_installation_brings_printers_and_favorites() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let libraries = official();
        assert!(matches!(read_installation(root, &libraries), Err(ReadError::NoInstallation(_))));
        let filament =
            Names::get().names(Kind::Filament, &"generic/pla".parse().unwrap()).next().unwrap().name.clone();
        let conf = serde_json::json!({
            "app": {"preset_folder": "77"},
            "models": [{"vendor": "Voron", "model": "Voron 2.4 350", "nozzle_diameter": "\"0.4\";\"0.6\""}],
            "filaments": [&*filament, "Lost"],
            "presets": {"machine": "Voron 2.4 350 0.6 nozzle"},
            "orca_presets": [{"machine": "Voron 2.4 350 0.6 nozzle", "process": "Mine", "filament": &*filament,
                "filament_01": "Lost", "filament_colors": "#112233,#445566"}],
        });
        write(root, "OrcaSlicer.conf", &format!("{conf}\n# MD5 checksum 0\n"));
        write(
            root,
            "user/77/filament/My PLA.json",
            &PLA.replace("Bambu PLA Basic @BBL P1S 0.4 nozzle", &filament),
        );
        write(root, "user/default/process/broken.json", "{");
        let import = read_installation(root, &libraries).unwrap();
        assert_eq!(import.presets.len(), 1);
        assert!(matches!(import.left_out[0].why, Why::Unreadable(_)));
        let [(printer, installed)] = &*import.printers else { panic!("{:?}", import.printers) };
        assert!(printer.id.as_str().starts_with("voron/"), "{printer}");
        assert_eq!(installed.nozzle, [0.6]);
        assert_eq!(import.favorites, [(Kind::Filament, key("rslicer:generic/pla"))]);
        let last = import.last.unwrap();
        assert_eq!(last.printer.preset, *printer);
        assert_eq!(last.filaments.len(), 2);
        assert_eq!(&*last.project.get(keys::PROJECT_FILAMENT_COLORS).unwrap()[1], "#445566");
        assert!(libraries.compose(&last).is_ok());
    }
}
