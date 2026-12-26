//! What the presets of a project are on this computer.
//!
//! A preset that is the same here is used from here. One that differs is used from the project if it has a copy, and
//! otherwise from here, because it is of a library that everybody can get; [`Opened::differences`] tells what that changes.
//! Presets that are nowhere are made up from the configuration that every project has.

use std::collections::BTreeMap;
use std::sync::Arc;

use rslicer_config::file_value::{Holds, encode};
use rslicer_config::names::clean_name;
use rslicer_config::variants::nozzle_type_of;
use rslicer_config::{DynamicConfig, EnumValue, List, Lookup, MAX_FILAMENTS, OptionId, Value, keys};
use rslicer_model::Document;
use rslicer_presets::pack::{self, Quality};
use rslicer_presets::sources::MAX_DEPTH;
use rslicer_presets::trust::Place;
use rslicer_presets::{
    ComposeError, Conditions, Kind, Libraries, Library, LibraryError, LibraryId, MANIFEST, Preset,
    PresetFile, PresetId, PresetKey, PrinterSection, Reference, Section, Setup, Stated, When, usual_path,
};
use sha2::{Digest, Sha256};

use super::rewrite::{Names, meaning, rename, with_model};
use super::table::to_toml;
use super::{Carried, File, Used, choices, hash_of, hex, official, setup, shown};

/// Changes that do not go with a printer any more, before opening is given up.
const MAX_DROPPED: usize = 200;

/// The presets of a project, ready to be used here.
#[derive(Clone, Debug)]
pub struct Opened {
    pub setup: Setup,
    /// The presets that are not from here: a library of a stranger. [`Document::libraries`](rslicer_model::Document::libraries)
    /// joins it with the others.
    pub library: Option<Arc<Library>>,
    /// Printer, process, then the filaments.
    pub presets: Vec<Use>,
    /// Settings that are not what they were when the project was saved, because presets changed since. Those of this computer
    /// count until [`keep_saved`](Self::keep_saved) is called.
    pub differences: Vec<Difference>,
    /// Changes that do not go with the presets here and were left out.
    pub dropped: Vec<OptionId>,
}

/// A preset of a project, and what became of it.
#[derive(Clone, Debug, PartialEq)]
pub struct Use {
    pub place: Place,
    /// What it was for the author.
    pub saved: PresetKey,
    pub name: String,
    pub origin: Origin,
}

/// Where a preset is from now.
#[derive(Clone, Debug, PartialEq)]
pub enum Origin {
    /// It is the same here.
    Same,
    /// This computer has another version, which is used. These are the versions of the libraries; the older is not always that of
    /// the project.
    Changed { saved: Option<String>, here: String },
    /// The copy in the project is used. `here` is another preset with the same name that could be used instead.
    Copy { here: Option<PresetKey> },
    /// It is neither here nor in the project. What it did is in a preset that was made up, for the installed nozzle only.
    /// `source` is where its library can be had.
    Missing { source: Option<String> },
}

/// A setting that is not what it was.
#[derive(Clone, Debug, PartialEq)]
pub struct Difference {
    pub id: OptionId,
    pub saved: Value,
    pub here: Value,
    /// Whether the old value can still be used. It cannot if the printer has another number of nozzles now.
    pub fits: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum OpenError {
    #[error("these presets are neither on this computer nor in the project: {}", names(.0))]
    Missing(Vec<Use>),
    #[error("the presets of the project cannot be used: {0}")]
    Compose(#[from] ComposeError),
    #[error("the copies of presets in the project cannot be used: {0}")]
    Library(#[from] LibraryError),
    #[error("the copies of presets in the project cannot be unpacked: {0}")]
    Io(#[from] std::io::Error),
}

fn names(presets: &[Use]) -> String {
    let name = |one: &Use| match &one.origin {
        Origin::Missing { source: Some(source) } => format!("`{}` (from {source})", one.name),
        _ => format!("`{}`", one.name),
    };
    presets.iter().map(name).collect::<Vec<_>>().join(", ")
}

impl Opened {
    /// Uses the values that the project was saved with, as changes of the project. Returns those that do not go with the
    /// printer any more.
    pub fn keep_saved(&mut self) -> Vec<OptionId> {
        let mut left = Vec::new();
        for Difference { id, saved, fits, .. } in std::mem::take(&mut self.differences) {
            if !fits || self.setup.project.set_value(id, saved).is_err() {
                left.push(id);
            }
        }
        left
    }

    /// Makes them the presets of the document.
    pub fn put_in(self, document: &mut Document) {
        document.library = self.library;
        document.set_setup(self.setup);
    }

    /// The ids of the libraries that are not to be trusted, as [`trust`](rslicer_presets::trust) wants them.
    pub fn strangers(&self) -> Vec<LibraryId> {
        self.library.iter().map(|library| library.id().clone()).collect()
    }
}

/// Copies that are used, with all they extend among the copies.
#[derive(Default)]
struct Copies {
    files: Vec<File>,
    /// What G-code calls the model of the printer. For a printer of a user, that is the one it builds on, but in another library
    /// than the user's own it would count as a model itself.
    model: Option<String>,
}

impl Copies {
    fn find(&self, kind: Kind, key: &PresetKey) -> Option<&File> {
        find(&self.files, kind, key)
    }

    fn add<'a>(&mut self, line: impl IntoIterator<Item = &'a File>) {
        for file in line {
            if !self.files.iter().any(|known| known.kind == file.kind && known.key() == file.key()) {
                self.files.push(file.clone());
            }
        }
    }

    /// Makes them a library of their own. The id is that of the content, so that two projects never share one by accident.
    fn library(&self, from: &BTreeMap<LibraryId, Used>) -> Result<Library, OpenError> {
        let mut hash = Sha256::new();
        for file in &self.files {
            hash.update(format!("{}\n{}\n{}\n", file.kind, file.key(), file.text.len()));
            hash.update(&file.text);
        }
        hash.update(self.model.as_deref().unwrap_or_default());
        let id: LibraryId = format!("project-{}", &hex(&hash.finalize())[..16]).parse().expect("it is valid");
        // There is no other way to make a library; it does not stay.
        let folder = tempfile::tempdir()?;
        std::fs::write(folder.path().join(MANIFEST), setup::project_manifest(&id, from))?;
        for file in &self.files {
            let home = &file.library;
            let inner = |id: &PresetId| inner_id(home, id).unwrap_or_else(|| id.clone());
            let reference = |kind, one: &Reference| {
                let key = one.within(home);
                match self.find(kind, &key).and_then(|_| inner_id(&key.library, &key.id)) {
                    Some(id) => id.into(),
                    None => key.into(),
                }
            };
            let names = Names { id: &inner, reference: &reference };
            let mut text = rename(&file.text, file.kind, &names, true).unwrap_or_default();
            if let Some(model) = self.model.as_ref().filter(|_| file.is_own_printer()) {
                text = with_model(&text, model).unwrap_or(text);
            }
            let path = folder.path().join(usual_path(file.kind, &inner(&file.id)));
            std::fs::create_dir_all(path.parent().unwrap_or(folder.path()))?;
            std::fs::write(path, text)?;
        }
        let library = Library::open_folder(folder.path())?;
        Ok(Library::from_pack(pack::presets(&library, Quality::Fast)?).map_err(LibraryError::from)?)
    }
}

/// The id of a preset in the library of a project, which has presets of several libraries. `None` if it gets too long.
fn inner_id(library: &LibraryId, id: &PresetId) -> Option<PresetId> {
    format!("{library}/{id}").parse().ok()
}

fn find<'a>(files: &'a [File], kind: Kind, key: &PresetKey) -> Option<&'a File> {
    files.iter().find(|file| file.is(kind, key)).or_else(|| files.iter().find(|file| file.was(kind, key)))
}

impl File {
    fn is_own_printer(&self) -> bool {
        self.kind == Kind::Printer && self.library.as_str() == LibraryId::OWN
    }

    fn key(&self) -> PresetKey {
        PresetKey { library: self.library.clone(), id: self.id.clone() }
    }
}

impl Carried {
    /// The copy of a preset with all it extends, if everything is there. What it extends elsewhere has to be here.
    fn line(&self, libraries: &Libraries, kind: Kind, key: &PresetKey) -> Option<Vec<&File>> {
        let mut line: Vec<&File> = Vec::new();
        let mut next = key.clone();
        loop {
            // Nobody but us has official presets.
            let file = find(&self.files, kind, &next).filter(|file| file.library != official());
            let Some(file) = file else {
                let is_known =
                    || libraries.find(kind, &next).is_some_and(|one| libraries.ancestry(one).is_ok());
                return (!line.is_empty() && is_known()).then_some(line);
            };
            if line.len() == MAX_DEPTH || line.iter().any(|known| std::ptr::eq(*known, file)) {
                return None;
            }
            inner_id(&file.library, &file.id)?;
            line.push(file);
            let Some(parent) = &file.extends else { return Some(line) };
            next = parent.clone();
        }
    }

    /// Finds the presets here.
    ///
    /// `libraries` are those of this computer. `saved` is the configuration that is also in the project: it shows what is
    /// different now, and stands in for presets that are missing.
    ///
    /// The result is the work of a stranger: ask [`setup_risks`](Libraries::setup_risks) before it is used.
    pub fn open(&self, libraries: &Libraries, saved: Option<&DynamicConfig>) -> Result<Opened, OpenError> {
        let mut setup = self.setup.clone();
        let mut copies = Copies::default();
        let mut presets = Vec::new();
        let mut missing = Vec::new();
        // Many filaments can extend the same.
        let mut known = BTreeMap::new();
        // The printer comes first: others can have conditions on it.
        for (index, (place, kind, key)) in choices(&self.setup).enumerate() {
            let note = self.notes.get(index).cloned().unwrap_or_default();
            let here = libraries.find(kind, key).filter(|one| libraries.ancestry(*one).is_ok());
            let line = self.line(libraries, kind, key);
            let depends =
                |file: &&File| file.asks_for.iter().any(|(kind, key)| copies.find(*kind, key).is_some());
            let is_same_file = |file: &&File| {
                *known.entry((kind, file.key())).or_insert_with(|| {
                    let Some(one) = libraries.find(kind, &file.key()) else { return false };
                    let text = one.library.text(kind, &one.entry().id).and_then(Result::ok);
                    text.is_some_and(|text| {
                        meaning(&text, kind, one.library.id()) == meaning(&file.text, kind, &file.library)
                    })
                })
            };
            let is_same = here.is_some() && hash_of(libraries, kind, key).as_ref() == Some(&note.hash);
            let origin = match (&line, here) {
                (Some(line), Some(_))
                    if !line.iter().any(depends) && (is_same || line.iter().all(is_same_file)) =>
                {
                    Origin::Same
                }
                (Some(_), here) => Origin::Copy { here: here.map(|one| one.key()) },
                (None, Some(_)) if is_same => Origin::Same,
                (None, Some(here)) => Origin::Changed {
                    saved: self.libraries.get(&key.library).map(|used| used.version.clone()),
                    here: here.library.manifest().version.clone(),
                },
                (None, None) => Origin::Missing {
                    source: self.libraries.get(&key.library).and_then(|used| used.source.clone()),
                },
            };
            let one = Use { place, saved: key.clone(), name: shown(&note.name, key), origin };
            match &one.origin {
                // It may have been renamed.
                Origin::Same | Origin::Changed { .. } => {
                    set_key(&mut setup, &one.place, here.map(|one| one.key()))
                }
                Origin::Copy { .. } => {
                    set_key(&mut setup, &one.place, line.as_ref().map(|line| line[0].key()));
                    copies.add(line.into_iter().flatten());
                }
                Origin::Missing { .. } => {
                    match saved.and_then(|saved| stand_in(&one, kind, saved, &copies, &mut setup)) {
                        Some(file) => {
                            set_key(&mut setup, &one.place, Some(file.key()));
                            copies.files.push(file);
                        }
                        None => missing.push(one.clone()),
                    }
                }
            }
            presets.push(one);
        }
        if !missing.is_empty() {
            return Err(OpenError::Missing(missing));
        }
        copies.model = saved.and_then(|saved| saved.get(keys::PRINTER_MODEL)).map(|model| clean_name(&model));
        copies.model = copies.model.take().filter(|model| !model.is_empty());
        let library =
            if copies.files.is_empty() { None } else { Some(Arc::new(copies.library(&self.libraries)?)) };
        let mut all = libraries.clone();
        if let Some(library) = &library {
            all.insert(library.clone());
            for one in &presets {
                if matches!(one.origin, Origin::Copy { .. } | Origin::Missing { .. }) {
                    let key = key_of(&setup, &one.place).clone();
                    let id = inner_id(&key.library, &key.id).expect("others are not copied");
                    set_key(&mut setup, &one.place, Some(PresetKey { library: library.id().clone(), id }));
                }
            }
        }
        let mut dropped = Vec::new();
        let composed = loop {
            match all.compose(&setup) {
                Err(ComposeError::Slots { id, .. })
                    if dropped.len() < MAX_DROPPED && drop_edit(&mut setup, id) =>
                {
                    dropped.push(id);
                }
                result => break result?,
            }
        };
        let differences = saved.map(|saved| differences(saved, &composed.config)).unwrap_or_default();
        Ok(Opened { setup, library, presets, differences, dropped })
    }
}

fn key_of<'a>(setup: &'a Setup, place: &Place) -> &'a PresetKey {
    match place {
        Place::Process => &setup.process.preset,
        Place::Filament(slot) => &setup.filaments[*slot].preset,
        _ => &setup.printer.preset,
    }
}

fn set_key(setup: &mut Setup, place: &Place, key: Option<PresetKey>) {
    let Some(key) = key else { return };
    match place {
        Place::Process => setup.process.preset = key,
        Place::Filament(slot) => setup.filaments[*slot].preset = key,
        _ => setup.printer.preset = key,
    }
}

/// Takes a change out wherever it is. Returns whether there was one.
fn drop_edit(setup: &mut Setup, id: OptionId) -> bool {
    let Setup { printer, process, filaments, project } = setup;
    let filaments = filaments.iter_mut().map(|one| &mut one.edits);
    let all = [&mut printer.edits, &mut process.edits, project].into_iter().chain(filaments);
    // Wherever it is: all of them, not only the first.
    all.filter_map(|edits| edits.remove(id)).count() > 0
}

fn differences(saved: &DynamicConfig, config: &DynamicConfig) -> Vec<Difference> {
    let is_of_preset = |id: &OptionId| Kind::ALL.iter().any(|kind| id.is_in(*kind));
    let each = config.iter().filter(|(id, _)| is_of_preset(id)).filter_map(|(id, here)| {
        let old = saved.value(id)?;
        // Texts that stand for something else can say the same in several ways.
        let text = |value| to_toml(id, value).map(|value| value.to_string());
        let is_same = old == here || text(old).is_some_and(|old| Some(old) == text(here));
        let fits = old.list_len() == here.list_len();
        (!is_same).then(|| Difference { id, saved: old.clone(), here: here.clone(), fits })
    });
    each.collect()
}

/// Makes a preset that does what a missing one did, from the configuration that was sliced with it. What has more values
/// than a file can hold becomes a change. `None` if the configuration does not have enough.
fn stand_in(
    missing: &Use,
    kind: Kind,
    saved: &DynamicConfig,
    copies: &Copies,
    setup: &mut Setup,
) -> Option<File> {
    let mut key = missing.saved.clone();
    // The same filament can have been changed in one of two slots.
    if let (Place::Filament(slot), Some(_)) = (&missing.place, copies.find(kind, &key)) {
        key.id = format!("{}-slot-{}", key.id, slot + 1).parse().ok()?;
    }
    inner_id(&key.library, &key.id)?;
    let mut preset = Preset::new(kind, key.id.clone(), missing.name.clone());
    let nozzles = saved.get(keys::NOZZLE_DIAMETER).filter(|nozzles| !nozzles.is_empty())?;
    saved.get(keys::LAYER_HEIGHT)?;
    if let Section::Printer(section) = &mut preset.section {
        saved.get(keys::PRINTABLE_AREA).filter(|area| area.len() >= 3)?;
        section.model = saved.get(keys::PRINTER_MODEL).map(|model| clean_name(&model));
        section.tools = Some(nozzles.len() as u32);
        section.nozzles = nozzles.to_vec();
        section.nozzles.sort_by(f64::total_cmp);
        section.nozzles.dedup();
        section.installed.nozzle = nozzles.to_vec();
        section.installed.nozzle_flow = words(saved, keys::NOZZLE_VOLUME_TYPE.id);

        // The slots of each tool say which nozzles it can have, and what they are made of.
        let tools: List<i32> = saved.get(keys::PRINTER_EXTRUDER_ID).unwrap_or_default();
        let variants = saved.get(keys::PRINTER_EXTRUDER_VARIANT).unwrap_or_default();
        let materials = words(saved, keys::NOZZLE_TYPE.id);
        for tool in 1..=nozzles.len().min(MAX_FILAMENTS) as u32 {
            let slots =
                || tools.iter().zip(0..).filter(|(one, _)| **one == tool as i32).map(|(_, slot)| slot);
            let flows = slots().filter_map(|slot: usize| nozzle_type_of(variants.get(slot)?));
            let flows: Vec<_> = flows.map(|flow| EnumValue::new(flow).canonical().to_owned()).collect();
            section
                .installed
                .nozzle_material
                .extend(slots().next().and_then(|slot| materials.get(slot)).cloned());
            if tool == 1 {
                section.nozzle_flows = flows;
            } else if flows != section.nozzle_flows {
                let conditions = Conditions { tool: vec![tool], ..Conditions::default() };
                let printer = PrinterSection { nozzle_flows: flows, ..PrinterSection::default() };
                preset.when.push(When { conditions, printer: Some(printer.into()), ..When::default() });
            }
        }
        if section.installed.nozzle_material.len() != nozzles.len() {
            section.installed.nozzle_material.clear();
        }
    }
    // Lists have the values of all filaments one after the other.
    let slot = match missing.place {
        Place::Filament(slot) => Some(slot),
        _ => None,
    };
    let owners: List<i32> = saved.get(keys::FILAMENT_SELF_INDEX).unwrap_or_default();
    let count = setup.filaments.len();
    let mut edits = DynamicConfig::new();
    let is_derived =
        |id| [keys::NOZZLE_DIAMETER.id, keys::NOZZLE_VOLUME_TYPE.id, keys::NOZZLE_TYPE.id].contains(&id);
    for (id, value) in saved.iter().filter(|(id, _)| id.is_setting() && id.is_in(kind) && !is_derived(*id)) {
        // Lists as a whole are joined too. Which part is whose is only known if there is one value for each.
        if slot.is_some() && id.def().holds() == Holds::List && value.list_len() != Some(count) {
            continue;
        }
        let value = match (slot, value.list_len()) {
            (Some(slot), Some(len)) => {
                if len == count {
                    value.select([slot])
                } else if len == owners.len() {
                    let own = owners.iter().zip(0..).filter(|(owner, _)| **owner == slot as i32 + 1);
                    value.select(own.map(|(_, index)| index).collect::<Vec<_>>())
                } else {
                    continue;
                }
            }
            _ => value.clone(),
        };
        if encode(id, &value).is_ok() {
            preset.settings.push(Stated { id, value, line: 0 });
            continue;
        }
        let first = value.list_len().filter(|len| *len > 0).map(|_| value.select([0]));
        if let Some(first) = first.filter(|first| encode(id, first).is_ok()) {
            preset.settings.push(Stated { id, value: first, line: 0 });
            edits.set_value(id, value).ok()?;
        }
    }
    let text = PresetFile::new(&preset, "").ok()?.text().to_owned();
    // What was changed is in the configuration already. What has one value is that of the file.
    let old = match &missing.place {
        Place::Process => &mut setup.process.edits,
        Place::Filament(slot) => &mut setup.filaments[*slot].edits,
        _ => &mut setup.printer.edits,
    };
    *old = edits;
    File::new(key.library.clone(), text).ok()
}

/// The words of a list of choices.
fn words(config: &DynamicConfig, id: OptionId) -> Vec<String> {
    let Some(Value::Enums(list)) = config.value(id) else { return Vec::new() };
    list.iter().filter_map(|value| Some(value.as_ref()?.canonical().to_owned())).collect()
}
