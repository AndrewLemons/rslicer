//! New presets out of those of Orca.
//!
//! What is made goes into a library of its own, with ids like those of the user's own presets in a project (`my/voron-2.4`).
//! Imports take it apart again into single files, and projects use it as it is.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rslicer_config::enums::NozzleMaterial;
use rslicer_config::names::clean_name;
use rslicer_config::validate::correct_misprints;
use rslicer_config::variants::nozzle_type_of;
use rslicer_config::{
    ConfigEnum, ConfigFile, DynamicConfig, List, LoadReport, Lookup, OptionId, Value, keys,
};
use rslicer_presets::{
    ChainError, Conditions, Facts, Installed, Kind, Libraries, Library, LibraryError, LibraryId, MANIFEST,
    OwnLibrary, Preset, PresetFile, PresetId, PresetKey, PrinterInUse, PrinterSection, Reference, Section,
    usual_path,
};
use serde_json::Value as Json;
use sha2::{Digest, Sha256};

use crate::import::{Note, Why};
use crate::interop::Names;
use crate::names::{bare_name, material_guess, slug};
use crate::sheet::{Base, Sheet, Spot};
use crate::vendor::{self, VendorError};

/// Paths on the computer of the author. A file from elsewhere could name any file of this one.
pub(crate) const FILES: [OptionId; 2] = [keys::BOOKKEEPING_BED_TEXTURE.id, keys::BOOKKEEPING_BED_MODEL.id];

/// Longer names are cut off for ids, which are the names of files too.
const MAX_SLUG: usize = 80;

/// A preset of Orca as it is written.
#[derive(Clone, Debug)]
pub(crate) struct Raw {
    pub kind: Kind,
    pub file: PathBuf,
    pub name: String,
    /// Empty if it builds on nothing.
    pub parent: String,
    /// Whether it has all settings, with those that it inherits.
    pub is_whole: bool,
    pub filament_id: String,
    pub config: DynamicConfig,
    pub notes: Vec<Note>,
    /// For a file in the profiles of a vendor: everything that Orca reads from it, with what [`clean`](Self::clean) drops.
    pub of_vendor: Option<Arc<DynamicConfig>>,
}

impl Raw {
    pub fn parse(path: &Path, text: &str) -> Result<Self, Why> {
        let text = text.trim_start_matches('\u{feff}');
        let (mut file, report) =
            ConfigFile::from_json(text).map_err(|error| Why::Unreadable(error.to_string()))?;
        let kind = kind_of(&file).ok_or(Why::UnknownKind)?;
        // Those of vendors are complete in themselves, with lists that replace those of the parent.
        let is_system = file.meta.from == "system";
        let old_kind = match kind {
            Kind::Printer => crate::Kind::Printer,
            Kind::Filament => crate::Kind::Filament,
            Kind::Process => crate::Kind::Process,
        };
        let mut parent = file.config.get_or_default(keys::BOOKKEEPING_INHERITS).to_string();
        let mut of_vendor = None;
        if let Some(config) = is_system.then(|| vendor::resolve(path, old_kind, &file)).flatten() {
            file.config = config.map_err(|error| match error {
                VendorError::NoParent { parent, .. } => Why::UnknownParent(clean_name(&parent)),
                VendorError::Loop(..) => Why::Loop,
                error => Why::Unreadable(error.to_string()),
            })?;
            parent.clear();
            of_vendor = Some(Arc::new(file.config.clone()));
        }
        let mut raw = Self {
            kind,
            file: path.to_owned(),
            name: file.meta.name.clone(),
            parent,
            is_whole: is_system,
            filament_id: file.meta.filament_id.clone().unwrap_or_default(),
            config: file.config,
            notes: notes(report),
            of_vendor,
        };
        // Reading leaves out how to reach a printer without a word.
        let fields: BTreeMap<String, Json> = serde_json::from_str(text).unwrap_or_default();
        for (name, value) in &fields {
            let Some(id) = OptionId::from_orca_name(name).filter(|id| id.is_connection()) else { continue };
            let value = value.as_str().unwrap_or_default();
            if !value.is_empty() && id.default_value() != &Value::Str(value.into()) {
                raw.notes.push(Note::Connection(id));
            }
        }
        raw.clean();
        Ok(raw)
    }

    /// Drops what no preset may have, and says so.
    pub fn clean(&mut self) {
        correct_misprints(&mut self.config);
        // Orca says the plate of a printer with its model, and nothing here.
        if self.config.get_or_default(keys::BED_DEFAULT_TYPE).is_empty() {
            self.config.remove(keys::BED_DEFAULT_TYPE);
        }
        let ids: Vec<_> = self.config.ids().filter(|id| id.is_connection() || FILES.contains(id)).collect();
        for id in ids {
            let is_empty = self.config.text(id).is_none_or(|text| text.is_empty());
            let is_told = !is_empty && self.config.value(id) != Some(id.default_value());
            self.notes.extend((is_told && FILES.contains(&id)).then_some(Note::File(id)));
            self.config.remove(id);
        }
        for key in [
            keys::BOOKKEEPING_COMPATIBLE_PRINTERS_CONDITION,
            keys::BOOKKEEPING_COMPATIBLE_PROCESSES_CONDITION,
        ] {
            let condition = self.config.get_or_default(key);
            self.config.remove(key);
            if !condition.trim().is_empty() {
                self.notes.push(Note::Condition(condition.to_string()));
            }
        }
    }
}

fn notes(report: LoadReport) -> Vec<Note> {
    let unknown = report.unknown.into_iter().map(Note::UnknownSetting);
    let bad = report.invalid.into_iter().chain(report.substituted);
    unknown.chain(bad.map(|one| Note::BadValue { id: one.id, value: one.text })).collect()
}

/// The kind a file states, or else the one whose name it holds.
///
// Orca: PresetBundle.cpp::load_config_from_json
fn kind_of(file: &ConfigFile) -> Option<Kind> {
    match file.meta.kind.as_deref() {
        Some(kind) if !kind.is_empty() => kind_from(kind),
        _ => {
            let ids = [
                (Kind::Printer, keys::BOOKKEEPING_PRINTER_PRESET.id),
                (Kind::Process, keys::BOOKKEEPING_PROCESS_PRESET.id),
                (Kind::Filament, keys::BOOKKEEPING_FILAMENT_PRESETS.id),
            ];
            ids.into_iter().find(|(_, id)| file.config.contains(*id)).map(|(kind, _)| kind)
        }
    }
}

pub(crate) fn kind_from(name: &str) -> Option<Kind> {
    Kind::ALL.into_iter().find(|kind| folder(*kind) == name)
}

/// What Orca calls a kind in files, and the folder for it.
pub(crate) fn folder(kind: Kind) -> &'static str {
    match kind {
        Kind::Printer => "machine",
        Kind::Filament => "filament",
        Kind::Process => "process",
    }
}

/// A preset that is here.
#[derive(Clone, Debug)]
pub(crate) struct Found {
    pub key: PresetKey,
    /// Under which facts it is what was looked for: one of the tables is enough. Empty for everywhere, or if it is not one of
    /// Orca's.
    pub facts: Vec<Conditions>,
}

/// What became of a preset.
#[derive(Clone, Debug)]
pub(crate) enum Made {
    New(PresetKey),
    /// It is nothing but one that is here already, for printers with what they are fitted with.
    Known(Found, Installed),
}

impl Made {
    pub fn key(&self) -> &PresetKey {
        match self {
            Self::New(key) | Self::Known(Found { key, .. }, _) => key,
        }
    }
}

/// Makes a library of new presets, printers before the others, because these can be for them.
pub(crate) struct Maker {
    names: &'static Names,
    /// Those that are here, and once they are [published](Self::publish) the new ones.
    pub libraries: Libraries,
    home: LibraryId,
    presets: Vec<Preset>,
    /// What the printers and processes among the files became, by the names in them.
    made: BTreeMap<(Kind, String), PresetKey>,
}

/// How a preset is to be made.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Wish<'a> {
    /// The nozzles that it will be used with, if only those matter. It is offered for their printer then.
    pub places: &'a [Facts],
    /// Whether it is no other than itself, although one that is here may be called the same.
    pub is_new: bool,
    /// Whether it is made even if it says too little. What is missing is as usual then.
    pub is_forced: bool,
}

impl Maker {
    pub fn new(libraries: &Libraries) -> Self {
        let home = LibraryId::new(&format!("{}new", LibraryId::PROJECT)).expect("it is a valid id");
        Self {
            names: Names::get(),
            libraries: libraries.clone(),
            home,
            presets: Vec::new(),
            made: BTreeMap::new(),
        }
    }

    /// Finds a preset by the name that it has in Orca, now or formerly, or by the name of one of the user's own.
    pub fn find(&self, kind: Kind, name: &str) -> Option<Found> {
        let bare = bare_name(name);
        if bare.is_empty() {
            return None;
        }
        if let Some(known) =
            self.names.find(kind, bare).filter(|known| self.libraries.find(kind, &known.key()).is_some())
        {
            return Some(Found { key: known.key(), facts: known.facts.iter().map(qualified).collect() });
        }
        let own = self.libraries.get(&OwnLibrary::id())?;
        let entry = own.of_kind(kind).iter().find(|entry| *entry.name == *bare)?;
        Some(Found { key: own.key(entry), facts: Vec::new() })
    }

    pub fn has_parent(&self, kind: Kind, name: &str) -> bool {
        !name.is_empty() && self.parent(kind, name).is_some()
    }

    /// What to build a preset on whose parent has this name.
    fn parent(&self, kind: Kind, name: &str) -> Option<(Found, Option<Note>)> {
        let is_here = |key: &PresetKey| self.libraries.find(kind, key).is_some();
        let known = self.find(kind, name).map(|found| (found, None));
        // Orca has presets that are only there for others to inherit from.
        let base = || {
            let key = self.names.base(kind, name).filter(is_here)?;
            Some((Found { key, facts: Vec::new() }, None))
        };
        // Orca: Preset.cpp::PresetCollection::find_preset2
        let similar = || {
            let guess = material_guess(name).filter(|_| kind == Kind::Filament)?;
            let found = self.find(kind, &guess)?;
            let note = Note::SimilarParent { name: name.to_owned(), instead: found.key.clone() };
            Some((Found { key: found.key, facts: Vec::new() }, Some(note)))
        };
        known.or_else(base).or_else(similar)
    }

    /// Makes one of the files a preset. The others came with it, and it can inherit from them. Also tells what is not as it
    /// was.
    pub fn make(&mut self, all: &[Raw], index: usize, wish: Wish) -> Result<(Made, Vec<Note>), Why> {
        let raw = &all[index];
        let kind = raw.kind;
        let mut line = vec![raw];
        let mut outside = raw.parent.as_str();
        while !outside.is_empty() {
            let is_it = |other: &&Raw| other.kind == kind && bare_name(&other.name) == bare_name(outside);
            let Some(next) = all.iter().find(is_it) else { break };
            if line.iter().any(|one| std::ptr::eq(*one, next)) {
                // Users can call a preset like the one of the vendor that it is based on.
                if self.find(kind, outside).is_some() {
                    break;
                }
                return Err(Why::Loop);
            }
            line.push(next);
            outside = &next.parent;
        }
        let mut notes: Vec<Note> = line.iter().flat_map(|one| one.notes.clone()).collect();
        let itself = self.find(kind, &raw.name).filter(|_| !wish.is_new);
        let itself = itself.filter(|found| found.key.library.as_str() == LibraryId::OFFICIAL);
        // One of a vendor is closest to itself, whatever it was made of.
        let base = if outside.is_empty() || raw.is_whole && itself.is_some() {
            itself.clone()
        } else {
            match self.parent(kind, outside) {
                Some((found, note)) => {
                    notes.extend(note);
                    Some(found)
                }
                None if wish.is_forced || is_enough(kind, &line) => {
                    notes.push(Note::UnknownParent(clean_name(outside)));
                    None
                }
                None => return Err(Why::UnknownParent(clean_name(outside))),
            }
        };
        if base.is_none() && !wish.is_forced && !is_enough(kind, &line) {
            return Err(Why::Unusable("it says too little to print with".into()));
        }
        let is_itself =
            base.as_ref().zip(itself.as_ref()).is_some_and(|(base, itself)| base.key == itself.key);

        let configs: Vec<DynamicConfig> = line.iter().map(|one| one.config.clone()).collect();
        let filament_id = line.iter().map(|one| &one.filament_id).find(|id| !id.is_empty()).cloned();
        let id = self.new_id(kind, &raw.name);
        let mut preset = Preset::new(kind, id.clone(), clean_name(bare_name(&raw.name)));
        preset.extends = base.as_ref().map(|base| base.key.clone().into());
        let mut installed = Installed::default();
        let places = match kind {
            Kind::Printer => {
                let section = self.printer(&raw.name, &configs, base.as_ref())?;
                installed = section.installed.clone();
                let places = self.tools(base.as_ref(), &section);
                preset.section = Section::Printer(Box::new(section));
                places
            }
            _ => {
                preset.offered_for = match wish.places {
                    [] => self.offered_for(&configs, base.as_ref(), &mut notes),
                    [first, ..] => {
                        let printer = first.printer.first().map(|key| self.reference(key));
                        Some(vec![Conditions {
                            printer: printer.into_iter().collect(),
                            ..Conditions::default()
                        }])
                    }
                };
                match wish.places {
                    [] => self.places(preset.offered_for.as_deref().unwrap_or_default()),
                    places => places.to_vec(),
                }
            }
        };
        let chain = match &base {
            Some(base) => {
                let chain = self.libraries.chain(kind, &base.key);
                Some(chain.map_err(|error| Why::Unusable(error.to_string()))?)
            }
            None => None,
        };
        if let Section::Filament(section) = &mut preset.section {
            let known = base.as_ref().and_then(|base| crate::bambu::code(&self.libraries, kind, &base.key));
            // Orca gives each filament an id, which no spool has.
            let is_of_orca = |id: &str| self.names.filament_ids().any(|(known, _)| known == id);
            if let Some(id) = filament_id.filter(|id| known.as_deref() != Some(id) && !is_of_orca(id)) {
                section.codes.insert("bambu".into(), clean_name(&id));
            }
        }
        let is_whole = base.is_none() || raw.is_whole;
        let sheet = if is_whole {
            Sheet::whole(kind, configs, &usual_spots(kind, &places))
        } else {
            Sheet::new(kind, configs, &places)
        };
        notes.extend(sheet.misfits().into_iter().map(Note::Slots));
        let base_of = Base { chain: chain.as_ref(), places };
        (preset.settings, preset.when) = sheet.state(&base_of, |id| !FILES.contains(&id));

        let is_plain = match &preset.section {
            Section::Printer(section) => {
                **section
                    == PrinterSection { installed: section.installed.clone(), ..PrinterSection::default() }
            }
            Section::Filament(section) => section.codes.is_empty(),
            Section::Process => true,
        };
        if is_itself && is_plain && preset.settings.is_empty() && preset.when.is_empty() {
            let base = base.expect("it is one that is here");
            self.made.insert((kind, raw.name.clone()), base.key.clone());
            return Ok((Made::Known(base, installed), notes));
        }
        // Whatever cannot be written would only be noticed when the library is put together.
        PresetFile::new(&preset, &id.to_string()).map_err(|error| Why::Unusable(error.to_string()))?;
        let key = PresetKey { library: self.home.clone(), id };
        self.made.insert((kind, raw.name.clone()), key.clone());
        self.presets.push(preset);
        Ok((Made::New(key), notes))
    }

    /// Makes the new presets known to those that follow.
    pub fn publish(&mut self) -> Result<(), LibraryError> {
        if !self.presets.is_empty() {
            self.libraries.insert(self.library(&self.home)?);
        }
        Ok(())
    }

    pub fn home(&self) -> &LibraryId {
        &self.home
    }

    pub fn presets(&self) -> &[Preset] {
        &self.presets
    }

    fn texts(&self) -> Vec<(String, String)> {
        let text = |preset: &Preset| {
            let file = PresetFile::new(preset, "").expect("it was tried when it was made");
            (usual_path(preset.kind(), &preset.id), file.text().to_owned())
        };
        self.presets.iter().map(text).collect()
    }

    fn library(&self, id: &LibraryId) -> Result<Arc<Library>, LibraryError> {
        let manifest = format!(
            "schema = {}\nid = \"{id}\"\nname = \"Project\"\nversion = \"1\"\n",
            rslicer_config::SCHEMA
        );
        let files = [(MANIFEST.to_owned(), manifest)].into_iter().chain(self.texts());
        Ok(Arc::new(Library::from_files(files.map(|(path, text)| (path, text.into_bytes())))?))
    }

    /// The new presets as a library whose id follows from what is in it, so that two projects do not get in each other's way.
    pub fn finish(self) -> Result<Option<Arc<Library>>, LibraryError> {
        if self.presets.is_empty() {
            return Ok(None);
        }
        let mut hash = Sha256::new();
        for (path, text) in self.texts() {
            hash.update(path);
            hash.update([0]);
            hash.update(text);
            hash.update([0]);
        }
        let hash: String = hash.finalize().iter().take(8).map(|byte| format!("{byte:02x}")).collect();
        let id = LibraryId::new(&format!("{}{hash}", LibraryId::PROJECT)).expect("it is a valid id");
        self.library(&id).map(Some)
    }

    fn new_id(&self, kind: Kind, name: &str) -> PresetId {
        let slug = slug(bare_name(name));
        let slug: String = slug.chars().take(MAX_SLUG).collect();
        // Names in other scripts have no letters that ids can have.
        let slug = Some(slug.trim_matches(['-', '.'])).filter(|slug| !slug.is_empty()).unwrap_or("preset");
        let id = |text: String| PresetId::new(&text).expect("slugs are valid in ids");
        let is_taken = |id: &PresetId| self.presets.iter().any(|one| one.kind() == kind && one.id == *id);
        let first = id(format!("{}/{slug}", LibraryId::OWN));
        let more = (2..).map(|number| id(format!("{}/{slug}-{number}", LibraryId::OWN)));
        std::iter::once(first).chain(more).find(|id| !is_taken(id)).expect("there is no end of them")
    }

    fn reference(&self, key: &PresetKey) -> Reference {
        if key.library == self.home { key.id.clone().into() } else { key.clone().into() }
    }

    /// `[printer]` and `[installed]` for a printer.
    pub fn printer(
        &self,
        name: &str,
        configs: &[DynamicConfig],
        base: Option<&Found>,
    ) -> Result<PrinterSection, Why> {
        let stated = |id: OptionId| configs.iter().find_map(|config| config.value(id));
        let floats = |id| match stated(id) {
            Some(Value::Floats(list)) => list.iter().filter_map(|one| *one).collect(),
            _ => Vec::new(),
        };
        let nozzles: Vec<f64> = floats(keys::NOZZLE_DIAMETER.id);
        if nozzles.len() > rslicer_config::MAX_FILAMENTS {
            return Err(Why::Unusable(format!("{} nozzles are more than can be used", nozzles.len())));
        }
        let mut section = PrinterSection::default();
        let installed = &mut section.installed;
        installed.nozzle.clone_from(&nozzles);
        installed.nozzle_flow = words(stated(keys::NOZZLE_FLOW.id));
        let facts = base.and_then(|base| base.facts.first());
        if let Some(facts) = facts {
            let one = |own: &mut Vec<String>, known: &[String]| {
                if own.is_empty() {
                    own.extend(known.first().cloned());
                }
            };
            if installed.nozzle.is_empty() {
                installed.nozzle.extend(facts.nozzle.first());
            }
            // Orca only knows the flow of nozzles of some printers. For others it has a preset for each.
            if !facts.nozzle_flow.is_empty()
                && installed.nozzle_flow.iter().any(|flow| !facts.nozzle_flow.contains(flow))
            {
                installed.nozzle_flow.clear();
            }
            one(&mut installed.nozzle_flow, &facts.nozzle_flow);
            one(&mut installed.nozzle_material, &facts.nozzle_material);
        }
        let known = base.and_then(|base| {
            let found = self.libraries.find(Kind::Printer, &base.key)?;
            let facts = self.libraries.facts_with(&base.key, installed, None).ok()?;
            Some((self.libraries.printer(found, &facts).ok()?, facts))
        });

        // One for each slot of the extruders, or one for all.
        let materials = words(stated(keys::NOZZLE_MATERIAL.id));
        let owners: List<i32> =
            configs[0].get(keys::BOOKKEEPING_PRINTER_VARIANT_EXTRUDERS).unwrap_or_default();
        let variants = configs[0].get(keys::BOOKKEEPING_PRINTER_VARIANTS).unwrap_or_default();
        let tools = nozzles.len().max(1);
        let slots = |tool: usize| {
            let is_its = |slot: &usize| owners.get(*slot).map_or(1, |own| *own) == tool as i32;
            (0..variants.len()).filter(is_its).collect::<Vec<_>>()
        };
        let of_tools = (1..=tools).map(|tool| {
            let slot = slots(tool).first().copied().unwrap_or(0);
            materials.get(slot).or(materials.first()).cloned()
        });
        if let Some(of_tools) = of_tools.collect::<Option<Vec<_>>>() {
            let usual = known.as_ref().and_then(|(_, facts)| facts.nozzle_material.as_ref());
            // Orca writes the first of its list for nozzles of which nobody said anything.
            let is_told = |one: &String| one != NozzleMaterial::Undefined.name();
            if of_tools.iter().all(is_told) && !of_tools.iter().all(|one| Some(one) == usual) {
                installed.nozzle_material = of_tools;
            }
        }
        dedup_whole(&mut installed.nozzle_material);
        dedup_whole(&mut installed.nozzle_flow);

        let mut own = nozzles.clone();
        own.sort_by(f64::total_cmp);
        own.dedup();
        match known {
            Some((known, _)) => {
                if own.iter().any(|nozzle| !known.nozzles.contains(nozzle)) {
                    own.extend(&known.nozzles);
                    own.sort_by(f64::total_cmp);
                    own.dedup();
                    section.nozzles = own;
                }
                if tools as u32 > known.tools.unwrap_or(1) {
                    section.tools = Some(tools as u32);
                }
            }
            None => {
                let model = configs.iter().find_map(|config| config.get(keys::BOOKKEEPING_PRINTER_MODEL));
                section.model =
                    Some(clean_name(model.as_deref().filter(|model| !model.is_empty()).unwrap_or(name)));
                section.nozzles = if own.is_empty() { vec![0.4] } else { own };
                if section.installed.nozzle.is_empty() {
                    section.installed.nozzle.clone_from(&section.nozzles);
                }
                section.tools = (tools > 1).then_some(tools as u32);
                for slot in slots(1) {
                    let flow = nozzle_type_of(&variants[slot]);
                    let flow = flow.map(|flow| flow.name().to_owned());
                    section.nozzle_flows.extend(flow.filter(|flow| !section.nozzle_flows.contains(flow)));
                }
            }
        }
        Ok(section)
    }

    /// The nozzles that a printer reads its settings for. None if there is nothing to compare them with.
    fn tools(&self, base: Option<&Found>, own: &PrinterSection) -> Vec<Facts> {
        let Some(base) = base else { return Vec::new() };
        // Orca has a preset for each kind of nozzle of some printers, which says nothing about the others.
        let flows = base.facts.first().map(|facts| facts.nozzle_flow.clone()).unwrap_or_default();
        let table = Conditions { nozzle_flow: flows, ..Conditions::default() };
        self.nozzles(&base.key, &own.installed, own.tools, &table)
    }

    /// The facts for each tool of a printer and each kind of nozzle that it can have.
    fn nozzles(
        &self,
        printer: &PresetKey,
        installed: &Installed,
        tools: Option<u32>,
        table: &Conditions,
    ) -> Vec<Facts> {
        let Some(found) = self.libraries.find(Kind::Printer, printer) else { return Vec::new() };
        let mut all = Vec::new();
        for tool in 1..=rslicer_config::MAX_FILAMENTS as u32 {
            let Ok(facts) = self.libraries.facts_with(printer, installed, Some(tool)) else { break };
            let Ok(section) = self.libraries.printer(found, &facts) else { break };
            let mut flows = section.nozzle_flows;
            // The one that is installed comes first, as that is what counts for lists that name none.
            flows.extend(facts.nozzle_flow.clone());
            let mut seen: Vec<&String> = Vec::new();
            for flow in &flows {
                if seen.contains(&flow) {
                    continue;
                }
                seen.push(flow);
                let facts = facts.clone().with_nozzle_flow(flow);
                if table.hold(&facts, &self.home) {
                    all.push(facts);
                }
            }
            if tool >= tools.or(section.tools).unwrap_or(1) {
                break;
            }
        }
        all
    }

    /// The nozzles that a printer in use can have in its tools, with the diameters that are installed.
    pub fn in_use(&self, printer: &PrinterInUse) -> Result<Vec<Facts>, ChainError> {
        let facts = self.libraries.facts_in_use(printer)?;
        let Some(found) = self.libraries.find(Kind::Printer, &printer.preset) else { return Ok(facts) };
        let mut places = Vec::new();
        for facts in facts {
            let mut flows = self.libraries.printer(found, &facts)?.nozzle_flows;
            flows.extend(facts.nozzle_flow.clone().filter(|flow| !flows.contains(flow)));
            places.extend(flows.iter().map(|flow| facts.clone().with_nozzle_flow(flow)));
        }
        Ok(places)
    }

    /// All nozzles that a preset is for.
    pub fn places(&self, offered_for: &[Conditions]) -> Vec<Facts> {
        let mut all: Vec<Facts> = Vec::new();
        for table in offered_for {
            // Whatever the process is, the values are the same.
            let table = &Conditions { process: Vec::new(), ..table.clone() };
            for printer in &table.printer {
                let key = printer.within(&self.home);
                let Some(found) = self.libraries.find(Kind::Printer, &key) else { continue };
                let Ok(facts) = self.libraries.facts(&key, None) else { continue };
                let Ok(section) = self.libraries.printer(found, &facts) else { continue };
                let nozzles = match (&*table.nozzle, &*section.installed.nozzle) {
                    ([], []) => section.nozzles,
                    ([], [first, ..]) => vec![*first],
                    (nozzles, _) => nozzles.to_vec(),
                };
                for nozzle in nozzles {
                    let installed = Installed { nozzle: vec![nozzle], ..Installed::default() };
                    for facts in self.nozzles(&key, &installed, None, table) {
                        if !all.contains(&facts) {
                            all.push(facts);
                        }
                    }
                }
            }
        }
        all
    }

    /// `[for]` of a preset, by the names of printers and processes.
    fn offered_for(
        &self,
        configs: &[DynamicConfig],
        base: Option<&Found>,
        notes: &mut Vec<Note>,
    ) -> Option<Vec<Conditions>> {
        let list = |key| configs.iter().find_map(|config| config.get(key));
        let mut tables = Vec::new();
        let printers: Option<List<Arc<str>>> = list(keys::BOOKKEEPING_COMPATIBLE_PRINTERS);
        for name in printers.iter().flat_map(|list| list.iter()).filter(|name| !name.is_empty()) {
            if let Some(key) =
                self.made.get(&(Kind::Printer, name.to_string())).filter(|key| key.library == self.home)
            {
                tables.push(Conditions { printer: vec![self.reference(key)], ..Conditions::default() });
                continue;
            }
            match self.find(Kind::Printer, name) {
                Some(found) if found.facts.is_empty() => {
                    tables.push(Conditions { printer: vec![found.key.into()], ..Conditions::default() });
                }
                Some(found) => tables.extend(found.facts),
                None => notes.push(Note::UnknownPrinter(clean_name(name))),
            }
        }
        let is_everywhere = printers.is_some_and(|list| list.iter().all(|name| name.is_empty()));
        if tables.is_empty() && !is_everywhere {
            tables = base.map(|base| base.facts.clone()).unwrap_or_default();
            if tables.is_empty() {
                return None;
            }
        }
        let mut tables = self.joined(tables);

        let processes: List<Arc<str>> = list(keys::BOOKKEEPING_COMPATIBLE_PROCESSES).unwrap_or_default();
        let mut known: Vec<Reference> = Vec::new();
        for name in processes.iter().filter(|name| !name.is_empty()) {
            let made = self.made.get(&(Kind::Process, name.to_string())).cloned();
            match made.or_else(|| Some(self.find(Kind::Process, name)?.key)) {
                Some(key) => {
                    let one = self.reference(&key);
                    if !known.contains(&one) {
                        known.push(one);
                    }
                }
                None => notes.push(Note::UnknownProcess(clean_name(name))),
            }
        }
        if !known.is_empty() {
            if tables.is_empty() {
                tables.push(Conditions::default());
            }
            tables.iter_mut().for_each(|table| table.process.clone_from(&known));
        }
        Some(tables)
    }

    /// Joins tables that only name a printer and a nozzle: Orca has a preset for each nozzle.
    fn joined(&self, tables: Vec<Conditions>) -> Vec<Conditions> {
        let mut out: Vec<Conditions> = Vec::new();
        let mut plain: Vec<(Reference, Vec<f64>)> = Vec::new();
        for table in tables {
            let rest = Conditions { printer: Vec::new(), nozzle: Vec::new(), ..table.clone() };
            let ([printer], true) = (&*table.printer, rest == Conditions::default()) else {
                if !out.contains(&table) {
                    out.push(table);
                }
                continue;
            };
            let all = || {
                let entry = self.libraries.find(Kind::Printer, &printer.within(&self.home));
                let summary = entry.and_then(|entry| self.libraries.summary(entry).ok());
                match summary.map(|summary| summary.section) {
                    Some(Section::Printer(section)) => section.nozzles,
                    _ => Vec::new(),
                }
            };
            let nozzles = if table.nozzle.is_empty() { all() } else { table.nozzle.clone() };
            match plain.iter_mut().find(|(one, _)| one == printer) {
                Some((_, known)) => known.extend(nozzles),
                None => plain.push((printer.clone(), nozzles)),
            }
        }
        let mut groups: Vec<Conditions> = Vec::new();
        for (printer, mut nozzles) in plain {
            nozzles.sort_by(f64::total_cmp);
            nozzles.dedup();
            let entry = self.libraries.find(Kind::Printer, &printer.within(&self.home));
            let summary = entry.and_then(|entry| self.libraries.summary(entry).ok());
            if let Some(Section::Printer(section)) = summary.map(|summary| summary.section)
                && section.nozzles.iter().all(|nozzle| nozzles.contains(nozzle))
            {
                nozzles.clear();
            }
            match groups.iter_mut().find(|group| group.nozzle == nozzles) {
                Some(group) => group.printer.push(printer),
                None => groups.push(Conditions {
                    printer: vec![printer],
                    nozzle: nozzles,
                    ..Conditions::default()
                }),
            }
        }
        groups.extend(out);
        groups
    }
}

/// The nozzles in the order in which presets of Orca without a table have their values.
pub(crate) fn usual_spots(kind: Kind, places: &[Facts]) -> Vec<Spot> {
    let Some(first) = places.first() else { return Vec::new() };
    let mut spots: Vec<Spot> = Vec::new();
    for facts in places.iter().take_while(|one| one.printer == first.printer && one.nozzle == first.nozzle) {
        let mut spot = Spot::of(facts);
        if kind == Kind::Filament {
            spot.tool = 1;
        }
        if !spots.contains(&spot) {
            spots.push(spot);
        }
    }
    spots
}

/// Whether presets say enough to print with, without what they were based on.
fn is_enough(kind: Kind, line: &[&Raw]) -> bool {
    let needed: &[OptionId] = match kind {
        Kind::Printer => &[keys::BED_PRINTABLE_AREA.id, keys::GCODE_START.id],
        Kind::Process => &[keys::LAYER_HEIGHT.id, keys::WALL_LOOPS.id],
        Kind::Filament => &[keys::MATERIAL_TYPE.id, keys::TEMPERATURE_NOZZLE.id],
    };
    needed.iter().all(|id| line.iter().any(|one| one.config.contains(*id)))
}

fn words(value: Option<&Value>) -> Vec<String> {
    let Some(Value::Enums(list)) = value else { return Vec::new() };
    list.iter().filter_map(|value| Some(value.as_ref()?.name().to_owned())).collect()
}

fn dedup_whole(list: &mut Vec<String>) {
    if list.iter().all(|one| Some(one) == list.first()) {
        list.truncate(1);
    }
}

/// Conditions of the official library as another one has to write them.
pub(crate) fn qualified(table: &Conditions) -> Conditions {
    let mut table = table.clone();
    let home = LibraryId::new(LibraryId::OFFICIAL).expect("it is a valid id");
    for one in table.printer.iter_mut().chain(&mut table.process) {
        one.library.get_or_insert_with(|| home.clone());
    }
    table
}
