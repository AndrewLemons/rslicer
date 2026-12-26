//! The presets and settings from the arguments, alone or on top of those of a project.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result, anyhow, bail};
use rslicer_config::names::clean_name;
use rslicer_config::{DynamicConfig, Key, LoadReport, Loader, Lookup, OptionId, Value, file_value, keys};
use rslicer_config::{Kind as Form, List};
use rslicer_formats::Format;
use rslicer_formats::presets as own;
use rslicer_formats::threemf::{Foreign, Project};
use rslicer_gcode::{Approval, Scripts};
use rslicer_model::{Color, EmbeddedPreset, PresetKind};
use rslicer_orca::{describe, open as orca};
use rslicer_presets::trust::Place;
use rslicer_presets::{
    Choice, Facts, Incoming, Installed, Kind, Libraries, Library, LibraryId, PresetFile, PresetKey,
    PrinterInUse, Setup, Slot, can_install,
};

use crate::data::{self, Data};
use crate::find::{distance, find, short};
use crate::models::is_gcode;
use crate::preset::home_of;
use crate::{foreign, hinted, visible, warn};

// Groups are named after the type, and the one of `slice` has the same name.
#[derive(clap::Args)]
#[group(id = "settings")]
pub struct Args {
    #[command(flatten)]
    data: data::Args,
    /// Printer: an id such as bambu/p1s, the name of one of your own, or a file (.toml, or .json of OrcaSlicer).
    #[arg(long, value_name = "PRESET")]
    printer: Option<String>,
    /// Diameter of the nozzle in mm, if not the one that is installed. For several tools, one for each: 0.4,0.6.
    #[arg(long, value_name = "MM", value_delimiter = ',')]
    nozzle: Vec<f64>,
    /// Flow type of the nozzle, such as standard or high. For several tools, one for each.
    #[arg(long, value_name = "TYPE", value_delimiter = ',')]
    nozzle_flow: Vec<String>,
    /// Process: an id or a file. Without it, the one that the maker of the printer suggests.
    #[arg(long, value_name = "PRESET")]
    process: Option<String>,
    /// Filament: an id or a file. Repeat for each filament, in order. Without it, the one that the maker of the printer
    /// suggests.
    #[arg(long, value_name = "PRESET")]
    filament: Vec<String>,
    /// Change a setting, with the value as in a preset file: --set wall.loops=3. The names and values of OrcaSlicer work too. Can
    /// be repeated.
    #[arg(long, value_name = "SETTING=VALUE", value_parser = key_value)]
    set: Vec<(String, String)>,
    /// Where presets changed since a project was saved, use the values that it was saved with.
    #[arg(long)]
    as_saved: bool,
}

fn key_value(text: &str) -> Result<(String, String), String> {
    let (key, value) = text.split_once('=').ok_or("expected SETTING=VALUE")?;
    Ok((key.trim().replace('-', "_"), value.to_owned()))
}

/// What the arguments say, with all presets that can be used.
pub struct Given {
    data: Data,
    printer: Option<PresetKey>,
    installed: Installed,
    process: Option<PresetKey>,
    filaments: Vec<PresetKey>,
    /// The libraries of files that are given by path. Anybody can have written those.
    strangers: Vec<LibraryId>,
    /// What files of OrcaSlicer say about them.
    stated: Vec<orca::Stated>,
    typed: Typed,
    as_saved: bool,
}

/// What to print with.
pub struct Chosen {
    pub setup: Setup,
    /// Everything that the presets are from.
    pub libraries: Libraries,
    pub config: DynamicConfig,
    stated: Vec<orca::Stated>,
    /// For projects.
    pub foreign: Foreign,
}

/// A preset as an argument names it.
enum Named<'a> {
    Id(&'a str),
    Toml(&'a Path),
    Orca(&'a Path),
}

impl<'a> Named<'a> {
    fn new(text: &'a str) -> Self {
        let path = Path::new(text);
        let has = |known: &str| path.extension().is_some_and(|e| e.eq_ignore_ascii_case(known));
        match () {
            _ if has("toml") => Self::Toml(path),
            _ if has("json") => Self::Orca(path),
            _ => Self::Id(text),
        }
    }
}

impl Args {
    /// Finds all presets that are named.
    pub fn read(&self) -> Result<Given> {
        let typed = Typed::new(&self.set)?;
        let mut data = self.data.open()?;
        let named = self.printer.iter().map(|text| (Kind::Printer, text));
        let named = named.chain(self.process.iter().map(|text| (Kind::Process, text)));
        let named = named.chain(self.filament.iter().map(|text| (Kind::Filament, text)));
        let named: Vec<(Kind, &String)> = named.collect();

        let paths = named.iter().filter_map(|(_, text)| match Named::new(text) {
            Named::Orca(path) => Some(path),
            _ => None,
        });
        let paths: Vec<&Path> = paths.collect();
        let missing = |path: &Path| anyhow!("{}: no such file", path.display());
        if let Some(path) = paths.iter().find(|path| !path.is_file()) {
            return Err(missing(path));
        }
        let mut of_orca = Vec::new().into_iter();
        let mut stated = Vec::new();
        let mut strangers = Vec::new();
        if !paths.is_empty() {
            let files = orca::load_files(&data.libraries, &paths)?;
            of_orca = files.presets.into_iter();
            stated = files.stated;
            strangers.extend(files.library.iter().map(|library| library.id().clone()));
            files.library.map(|library| data.libraries.insert(library));
        }

        let mut installed = Installed::default();
        let mut keys = Vec::new();
        for (number, (kind, text)) in named.into_iter().enumerate() {
            let (found, key) = match Named::new(text) {
                Named::Id(id) => (kind, by_id(&data.libraries, kind, id)?),
                Named::Toml(path) if !path.is_file() => return Err(missing(path)),
                Named::Toml(path) => by_path(&mut data.libraries, path, number + 1, &mut strangers)?,
                Named::Orca(path) => {
                    let file = of_orca.next().context("a file is lost")?;
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    file.notes.iter().for_each(|note| warn(&format!("{name}: {note}")));
                    if kind == Kind::Printer {
                        installed = file.installed;
                    }
                    (file.kind, file.key)
                }
            };
            if found != kind {
                bail!("{text} is a {found} preset, not a {kind} preset");
            }
            keys.push((kind, key));
        }
        if !self.nozzle.is_empty() {
            installed.nozzle.clone_from(&self.nozzle);
        }
        if !self.nozzle_flow.is_empty() {
            installed.nozzle_flow.clone_from(&self.nozzle_flow);
        }
        let of = |kind| keys.iter().filter(move |(one, _)| *one == kind).map(|(_, key)| key.clone());
        let given = Given {
            printer: of(Kind::Printer).next(),
            installed,
            process: of(Kind::Process).next(),
            filaments: of(Kind::Filament).collect(),
            strangers,
            stated,
            typed,
            as_saved: self.as_saved,
            data,
        };
        Ok(given)
    }
}

fn by_id(libraries: &Libraries, kind: Kind, text: &str) -> Result<PresetKey> {
    let found = find(libraries, text, Some(kind)).map(|(_, found)| found);
    if found.is_err() {
        // Somebody may have given the wrong file.
        let path = Path::new(text);
        let what = Format::of(path).map(|format| format!("a {format} file"));
        if let Some(what) = what.or(is_gcode(path).then(|| "G-code".into())).filter(|_| path.is_file()) {
            let hint = "presets are .toml files, or .json files of OrcaSlicer. A 3MF project is sliced with its own settings";
            return Err(hinted(anyhow!("--{kind}: {text} is {what}, not a preset"), hint));
        }
    }
    let found = found?;
    if found.entry().is_abstract {
        let error = anyhow!("nothing can be printed with `{text}`, which only others build on");
        return Err(hinted(error, format!("`rslicer preset list --kind {kind}` shows what there is")));
    }
    Ok(found.key())
}

/// Takes in a preset file. If it lies in a library, the presets around it are there for it too.
fn by_path(
    libraries: &mut Libraries,
    path: &Path,
    number: usize,
    strangers: &mut Vec<LibraryId>,
) -> Result<(Kind, PresetKey)> {
    let file = PresetFile::read(path)?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    file.preset().problems.iter().for_each(|problem| warn(&format!("{name}: {problem}")));
    let (kind, id) = (file.preset().kind(), file.preset().id.clone());
    if let Some(folder) = home_of(path) {
        let library = Library::open_folder(&folder)?;
        let key = PresetKey { library: library.id().clone(), id: id.clone() };
        let real = |path: &Path| path.canonicalize().ok();
        let known = libraries.get(library.id()).and_then(|known| real(known.folder()?));
        let is_known = known.is_some() && known == real(&folder);
        if library.find(kind, &id).is_some() && (is_known || !library.id().is_reserved()) {
            if !is_known && !strangers.contains(library.id()) {
                strangers.push(library.id().clone());
                libraries.insert(library);
            }
            return Ok((kind, key));
        }
    }
    let (library, key) = Incoming::read(path, libraries)?.to_library(number)?;
    strangers.push(library.id().clone());
    libraries.insert(library);
    Ok((kind, key))
}

impl Given {
    /// Whether the arguments have a value for a setting themselves, instead of a preset.
    pub fn sets(&self, id: impl Into<OptionId>) -> bool {
        self.typed.config.value(id.into()).is_some()
    }

    /// Where libraries can be had.
    pub fn addresses(&self) -> &BTreeMap<LibraryId, String> {
        &self.data.addresses
    }

    /// Whether the user has seen the scripts: they are typed as an argument, or were allowed in the application. Files with
    /// presets come from strangers as much as projects do.
    pub fn approval(&self, scripts: &Scripts) -> Approval {
        let known = self.data.approvals.as_ref().is_some_and(|known| known.has(&scripts.fingerprint()));
        if known { scripts.approve() } else { Scripts::of(&self.typed.config).approve() }
    }

    /// The presets for models without settings of their own. Unless it `is_first`, nothing is told again.
    pub fn for_models(&self, is_first: bool) -> Result<Chosen> {
        let libraries = &self.data.libraries;
        let Some(printer) = &self.printer else {
            return Err(hinted(
                anyhow!("no printer is given"),
                "add --printer <PRESET>, or slice a 3MF project. `rslicer preset list --kind printer` shows what there is",
            ));
        };
        let printer = self.with_installed(printer.clone().into())?;
        let mut setup = match &self.process {
            Some(process) if !self.filaments.is_empty() => Setup {
                printer,
                process: process.clone().into(),
                filaments: Vec::new(),
                project: DynamicConfig::new(),
            },
            _ => {
                let start = libraries.start(printer)?;
                if self.process.is_none() && is_first {
                    tell_default(libraries, Kind::Process, &start.process);
                }
                if self.filaments.is_empty() && is_first {
                    tell_default(libraries, Kind::Filament, &start.filaments[0]);
                }
                start
            }
        };
        if !self.filaments.is_empty() {
            // One filament for a printer with several nozzles prints with the first.
            setup.filaments.clear();
        }
        self.replace_rest(&mut setup);
        if is_first {
            self.tell_unusual(libraries, &setup)?;
        }
        if is_first && !self.strangers.is_empty() {
            let told = foreign::of_files(libraries, &setup, &self.strangers, |id| self.sets(id))?;
            told.iter().for_each(|text| warn(text));
        }
        self.typed.put_in(&mut setup);
        Chosen::new(setup, libraries.clone(), self.stated.clone())
    }

    /// The presets of a project, with those of the arguments in their place. They become the presets of its document.
    pub fn for_project(&self, project: &mut Project) -> Result<Chosen> {
        let (chosen, texts) = self.take_over(project)?;
        texts.iter().for_each(|text| warn(text));
        Ok(chosen)
    }

    /// Also returns what the user should know about it.
    pub fn take_over(&self, project: &mut Project) -> Result<(Chosen, Vec<String>)> {
        let mut texts = Vec::new();
        let mut stated = self.stated.clone();
        let (mut setup, library) = match &project.presets {
            Some(carried) => self.open_own(carried, project, &mut texts)?,
            None => self.open_foreign(project, &mut texts, &mut stated)?,
        };
        project.document.library = library;
        let libraries = project.document.libraries(&self.data.libraries);
        self.replace(&libraries, &mut setup)?;
        self.tell_unusual(&libraries, &setup)?;
        let guest = project.document.library.iter().map(|library| library.id().clone());
        let strangers: Vec<_> = guest.chain(self.strangers.iter().cloned()).collect();
        let sets = |id| self.sets(id);
        texts.extend(foreign::of_project(&project.document, &libraries, &setup, &strangers, sets)?);
        self.typed.put_in(&mut setup);
        project.document.set_setup(setup.clone());
        Ok((Chosen::new(setup, libraries, stated)?, texts))
    }

    /// A project of ours.
    fn open_own(
        &self,
        carried: &own::Carried,
        project: &Project,
        texts: &mut Vec<String>,
    ) -> Result<(Setup, Option<Arc<Library>>)> {
        let saved = Some(&project.config).filter(|saved| !saved.is_empty());
        let libraries = &self.data.libraries;
        let mut opened = match carried.open(libraries, saved) {
            Err(own::OpenError::Missing(missing)) => {
                // Those that are replaced need not be there.
                let mut carried = carried.clone();
                for one in &missing {
                    self.put(&mut carried.setup, &one.place);
                }
                let left = missing.iter().filter(|one| !self.replaces(&one.place));
                let left: Vec<_> = left.map(|one| kind_of(&one.place)).collect();
                let hint = format!("add {}", options(left.iter().copied()));
                if !left.is_empty() {
                    return Err(hinted(own::OpenError::Missing(missing), hint));
                }
                carried.open(libraries, saved)?
            }
            opened => opened?,
        };
        if carried.is_newer() {
            texts.push(
                "a newer version of rslicer has saved the project, so some of it may not be understood"
                    .into(),
            );
        }
        for one in opened.presets.iter().filter(|one| !self.replaces(&one.place)) {
            if let own::Origin::Missing { source } = &one.origin {
                let from = source.as_ref().map(|source| format!(". It is in the library at {source}"));
                let (name, from) = (&one.name, from.unwrap_or_default());
                texts.push(format!(
                    "the preset “{name}” is not here, so the settings that the project was saved with are used{from}"
                ));
            }
        }
        if !opened.dropped.is_empty() {
            let names = foreign::join(opened.dropped.iter().map(|id| id.name().to_owned()).collect());
            texts.push(format!(
                "changes of the project that do not go with its presets here are left out: {names}"
            ));
        }
        if self.as_saved {
            let left = opened.keep_saved();
            if !left.is_empty() {
                let names = foreign::join(left.iter().map(|id| id.name().to_owned()).collect());
                texts.push(format!(
                    "the printer has other nozzles now, so these cannot be as they were saved: {names}"
                ));
            }
        }
        let differences = opened.differences.iter().filter(|one| !self.sets(one.id));
        let changed = differences.map(|one| foreign::difference(one.id, &one.here, &one.saved)).collect();
        texts.extend(foreign::changed(changed).map(|text| format!("{text}. --as-saved uses the old values")));
        Ok((opened.setup, opened.library))
    }

    /// A project of another program, or of an older version of this one.
    fn open_foreign(
        &self,
        project: &Project,
        texts: &mut Vec<String>,
        stated: &mut Vec<orca::Stated>,
    ) -> Result<(Setup, Option<Arc<Library>>)> {
        let Project { document, config, .. } = project;
        let has = |kind: &Kind| match kind {
            Kind::Printer => self.printer.is_some(),
            Kind::Process => self.process.is_some(),
            Kind::Filament => !self.filaments.is_empty(),
        };
        let missing = orca::missing(config);
        let left: Vec<Kind> = missing.iter().copied().filter(|kind| !has(kind)).collect();
        if !left.is_empty() {
            let hint = format!("add {}", options(left.iter().copied()));
            return Err(hinted(orca::OpenError::Incomplete { missing: left }, hint));
        }
        if self.printer.is_none() {
            knows_printer(config)?;
        }
        let base = if missing.is_empty() && self.printer.is_none() { None } else { Some(self.base()?) };
        let kind = |kind| match kind {
            PresetKind::Printer => Kind::Printer,
            PresetKind::Process => Kind::Process,
            PresetKind::Filament => Kind::Filament,
        };
        let presets: Vec<_> = document.info.presets.iter().map(|one| (kind(one.kind), &*one.json)).collect();
        let saved = orca::Saved { config, presets: &presets };
        let opened = orca::open(&self.data.libraries, saved, base.as_ref())?;
        for one in opened.presets.iter().filter(|one| !self.replaces(&one.place)) {
            texts.extend(one.notes.iter().map(|note| format!("the preset “{}”: {note}", one.name)));
        }
        let followed = opened.followed.iter();
        let followed = followed.filter(|one| !self.replaces(&one.place) && !self.sets(one.id));
        let changed = followed.map(|one| foreign::difference(one.id, &one.here, &one.saved)).collect();
        texts.extend(foreign::changed(changed));
        stated.extend(opened.stated);
        Ok((opened.setup, opened.library))
    }

    /// Stands in for what a project does not say. That is only used where the arguments have a preset.
    fn base(&self) -> Result<Setup> {
        let libraries = &self.data.libraries;
        let any = || libraries.all(Kind::Printer).find(|one| !one.entry().is_abstract);
        let printer = self.printer.clone().or_else(|| any().map(|one| one.key()));
        let mut setup = libraries.start(printer.context("there are no printers")?.into())?;
        self.replace_rest(&mut setup);
        Ok(setup)
    }

    /// Whether the arguments have something else for one of the presets of a project.
    fn replaces(&self, place: &Place) -> bool {
        match place {
            Place::Printer => self.printer.is_some(),
            Place::Process => self.process.is_some(),
            Place::Filament(slot) => *slot < self.filaments.len(),
            Place::Project | Place::File { .. } => false,
        }
    }

    fn put(&self, setup: &mut Setup, place: &Place) {
        match place {
            Place::Printer => {
                setup.printer.preset = self.printer.clone().unwrap_or(setup.printer.preset.clone())
            }
            Place::Process => {
                setup.process.preset = self.process.clone().unwrap_or(setup.process.preset.clone())
            }
            Place::Filament(slot) => {
                if let Some(filament) = self.filaments.get(*slot) {
                    setup.filaments[*slot].preset = filament.clone();
                }
            }
            Place::Project | Place::File { .. } => {}
        }
    }

    /// The printer with the nozzles that are asked for.
    fn with_installed(&self, mut printer: PrinterInUse) -> Result<PrinterInUse> {
        let Installed { nozzle, nozzle_flow, nozzle_material } = &self.installed;
        if !nozzle.is_empty() {
            printer.installed.nozzle.clone_from(nozzle);
        }
        if !nozzle_flow.is_empty() {
            printer.installed.nozzle_flow.clone_from(nozzle_flow);
        }
        if !nozzle_material.is_empty() {
            printer.installed.nozzle_material.clone_from(nozzle_material);
        }
        let libraries = &self.data.libraries;
        if let Some(found) = libraries.find(Kind::Printer, &printer.preset) {
            let facts = libraries.facts_in_use(&printer)?;
            let section = libraries.printer(found, facts.first().unwrap_or(&Facts::default()))?;
            can_install(&section, &self.installed)?;
        }
        Ok(printer)
    }

    /// Puts the presets of the arguments in the place of those of a project, with all that the project changes about them.
    fn replace(&self, libraries: &Libraries, setup: &mut Setup) -> Result<()> {
        let is_printer_given = self.printer.is_some();
        if is_printer_given || self.installed != Installed::default() {
            let printer = match &self.printer {
                Some(printer) => {
                    setup.project.retain(|id, _| !id.is_in(Kind::Printer));
                    printer.clone().into()
                }
                None => setup.printer.clone(),
            };
            let adapted = libraries.adapt(setup, self.with_installed(printer)?)?;
            for one in &adapted.replaced {
                let (kind, is_given) = match one.slot {
                    Slot::Process => (Kind::Process, self.process.is_some()),
                    Slot::Filament(slot) => (Kind::Filament, slot < self.filaments.len()),
                    Slot::Project => continue,
                };
                if !is_given {
                    let (old, new) =
                        (name(libraries, kind, &one.old.preset), name(libraries, kind, &one.new));
                    warn(&format!("the {kind} {old} is not made for this printer, so {new} is used"));
                }
            }
            let is_kept = |slot| match slot {
                Slot::Process => self.process.is_none(),
                Slot::Filament(slot) => slot >= self.filaments.len(),
                Slot::Project => true,
            };
            let dropped = adapted.dropped.iter().filter(|one| is_kept(one.slot));
            let dropped: Vec<_> = dropped.map(|one| one.id.name().to_owned()).collect();
            if !dropped.is_empty() {
                let dropped = foreign::join(dropped);
                warn(&format!(
                    "changes of the project that do not go with this printer are left out: {dropped}"
                ));
            }
        }
        if self.process.is_some() {
            setup.project.retain(|id, _| !id.is_in(Kind::Process));
        }
        // What is changed for all filaments also is for those that stay.
        if self.filaments.len() >= setup.filaments.len() {
            setup.project.retain(|id, _| !id.is_in(Kind::Filament) || id == keys::PROJECT_FILAMENT_COLORS.id);
        }
        self.replace_rest(setup);
        Ok(())
    }

    fn replace_rest(&self, setup: &mut Setup) {
        if let Some(process) = &self.process {
            setup.process = process.clone().into();
        }
        for (slot, filament) in self.filaments.iter().enumerate() {
            match setup.filaments.get_mut(slot) {
                Some(choice) => *choice = filament.clone().into(),
                None => setup.filaments.push(filament.clone().into()),
            }
        }
    }

    /// Says which of the presets of the arguments are not made for the printer.
    fn tell_unusual(&self, libraries: &Libraries, setup: &Setup) -> Result<()> {
        let facts = libraries.facts_in_use(&setup.printer)?;
        let filaments = self.filaments.iter().map(|key| (Kind::Filament, key));
        let mut told = Vec::new();
        for (kind, key) in self.process.iter().map(|key| (Kind::Process, key)).chain(filaments) {
            // Files are for whatever their owner says.
            let Some(found) = libraries.find(kind, key).filter(|_| !self.strangers.contains(&key.library))
            else {
                continue;
            };
            let mut is_offered = false;
            for one in &facts {
                let one = libraries.with_process(one.clone(), &setup.process.preset)?;
                is_offered |= libraries.is_offered(found, &one);
            }
            if !is_offered && !told.contains(&key) {
                told.push(key);
                let name = name(libraries, kind, key);
                warn(&format!("the {kind} {name} is not made for this printer with this nozzle"));
            }
        }
        Ok(())
    }
}

impl Chosen {
    pub fn new(setup: Setup, libraries: Libraries, stated: Vec<orca::Stated>) -> Result<Self> {
        let (config, foreign) = Default::default();
        let mut chosen = Self { setup, libraries, config, stated, foreign };
        chosen.compose()?;
        Ok(chosen)
    }

    fn compose(&mut self) -> Result<()> {
        let composition = self.libraries.compose(&self.setup)?;
        let described = describe::describe_stated(&self.libraries, &self.setup, &composition, &self.stated)?;
        self.config = composition.config;
        // Templates of G-code can ask for the names of presets.
        self.config.apply(&described.options);
        let kind = |kind| match kind {
            Kind::Printer => PresetKind::Printer,
            Kind::Process => PresetKind::Process,
            Kind::Filament => PresetKind::Filament,
        };
        let presets = described.presets.into_iter();
        let presets = presets.map(|(one, json)| EmbeddedPreset { kind: kind(one), json: json.into() });
        self.foreign = Foreign { options: described.options, presets: presets.collect() };
        Ok(())
    }

    /// Gives the filaments these colours, which decide how much is purged between them.
    pub fn recolor(&mut self, colors: &[Color]) -> Result<()> {
        let colors = colors.iter().map(|color| color.to_string().into()).collect();
        self.setup.project.set(keys::PROJECT_FILAMENT_COLORS, colors);
        self.compose()
    }

    /// Lowers the accelerations of some printers of Bambu Lab as the command line of OrcaSlicer does, unlike its window. This is not
    /// for projects that are saved: the values would pass for changes of the user.
    ///
    // Orca: OrcaSlicer.cpp::CLI::run
    pub fn limit(&mut self, given: &Given) {
        let travel = match &*self.config.get_or_default(keys::BOOKKEEPING_PRINTER_MODEL) {
            "Bambu Lab A1" | "Bambu Lab A1 mini" => 6000.0,
            "Bambu Lab A2L" => 8000.0,
            _ => return,
        };
        let limits: [(Key<List<f64>>, f64); 3] = [
            (keys::LIMITS_MAX_ACCELERATION_X, 6000.0),
            (keys::LIMITS_MAX_ACCELERATION_Y, 6000.0),
            (keys::LIMITS_MAX_ACCELERATION_TRAVEL, travel),
        ];
        for (key, limit) in limits.into_iter().filter(|(key, _)| !given.sets(key.id)) {
            let known = self.config.get_or_default(key);
            // For the first variant, in normal and silent mode.
            let lowered = known.iter().enumerate().map(|(i, v)| if i < 2 { v.min(limit) } else { *v });
            self.config.set(key, lowered.collect());
        }
    }
}

/// Settings that are typed as arguments. They go before everything else.
#[derive(Default)]
struct Typed {
    config: DynamicConfig,
    /// What filaments have instead of these settings, which would go before them.
    outranked: Vec<OptionId>,
}

impl Typed {
    fn new(set: &[(String, String)]) -> Result<Self> {
        let known = |key: &str| OptionId::from_path(key).or_else(|| OptionId::from_orca_name(key));
        let is_connection = |key: &str| known(key).is_some_and(OptionId::is_connection);
        if let Some((key, _)) = set.iter().find(|(key, _)| is_connection(key)) {
            bail!("--set: `{key}` is about the connection to a printer, which files must not contain");
        }
        let (named, others): (Vec<_>, Vec<_>) =
            set.iter().partition(|(name, _)| OptionId::from_name(name).is_some());
        let mut loader = Loader::new();
        others.iter().for_each(|(key, value)| loader.add(key, value));
        let (config, report) = loader.finish();
        if let Some(key) = report.unknown.first() {
            let error = anyhow!("--set: there is no setting `{key}`");
            return Err(match closest(key) {
                Some(known) => hinted(error, format!("did you mean `{known}`?")),
                None => hinted(error, "docs/SETTINGS.md lists all settings"),
            });
        }
        // Presets of other programs may have values that are only close to one, but nobody means to type those.
        if let Some(problem) = report.invalid.iter().chain(&report.substituted).next() {
            // These were typed as Orca calls them.
            let name = problem.id.orca_name().unwrap_or(problem.id.name());
            let error = anyhow!("--set: `{}` is not a value for `{name}`", problem.text);
            return Err(match expected(problem.id, false) {
                Some(values) => hinted(error, values),
                None => error,
            });
        }
        if let Some(id) = config.ids().find(|id| !id.is_setting()) {
            bail!("--set: `{id}` follows from the presets and cannot be set");
        }
        let mut typed = Self { config, outranked: Vec::new() };
        for (name, text) in named {
            let Some(id) = OptionId::from_name(name) else { continue };
            let value = parse_value(id, text).map_err(|error| {
                let error = anyhow!("--set: `{text}` is not a value for `{name}`: {error}");
                match expected(id, true) {
                    Some(values) => hinted(error, values),
                    None => error,
                }
            })?;
            typed.config.set_value(id, value)?;
            typed.outranked.extend(id.def().overridden_by);
        }
        Ok(typed)
    }

    fn put_in(&self, setup: &mut Setup) {
        for id in self.outranked.iter().filter(|id| self.config.value(**id).is_none()) {
            let nothing = id.default_value().select([0]).with_nil(|_| true);
            setup.project.set_value(*id, nothing).expect("the value is of this option");
        }
        setup.project.apply(&self.config);
    }
}

/// Reads a value as in a preset file. Words need no quotes here.
pub fn parse_value(id: OptionId, text: &str) -> Result<Value, file_value::ValueError> {
    let word = || file_value::decode_value(id, &toml_edit::Value::from(text.trim()));
    match text.trim().parse() {
        Ok(value) => file_value::decode_value(id, &value).or_else(|error| word().map_err(|_| error)),
        Err(_) => word(),
    }
}

fn kind_of(place: &Place) -> Kind {
    match place {
        Place::Process => Kind::Process,
        Place::Filament(_) => Kind::Filament,
        _ => Kind::Printer,
    }
}

/// The arguments for kinds of presets.
fn options(kinds: impl Iterator<Item = Kind>) -> String {
    let mut options: Vec<String> = kinds.map(|kind| format!("--{kind}")).collect();
    options.dedup();
    options.join(", ")
}

fn name(libraries: &Libraries, kind: Kind, key: &PresetKey) -> String {
    let found = libraries.find(kind, key);
    found
        .map_or_else(|| format!("`{}`", short(key)), |one| format!("“{}” ({})", one.entry().name, short(key)))
}

fn tell_default(libraries: &Libraries, kind: Kind, choice: &Choice) {
    eprintln!("{kind}: {}", visible(&name(libraries, kind, &choice.preset)));
}

/// Fails if a project does not say on what it is printed. The defaults of the settings are those of no printer at all.
fn knows_printer(project: &DynamicConfig) -> Result<()> {
    let needed = [
        (keys::BED_PRINTABLE_AREA.id, "the size of the bed"),
        (keys::BED_PRINTABLE_HEIGHT.id, "the height of the printer"),
        (keys::NOZZLE_DIAMETER.id, "the diameter of the nozzle"),
        (keys::GCODE_FLAVOR.id, "the kind of G-code"),
    ];
    let missing: Vec<&str> =
        needed.iter().filter(|(id, _)| !project.contains(*id)).map(|(_, what)| *what).collect();
    if missing.is_empty() {
        return Ok(());
    }
    let name = clean_name(&project.get_or_default(keys::BOOKKEEPING_PRINTER_PRESET));
    let name = name.trim();
    let of = if name.is_empty() { String::new() } else { format!(" of its printer “{name}”") };
    let error = anyhow!("the project does not have all settings{of}. Missing: {}", missing.join(", "));
    Err(hinted(
        error,
        "add --printer with the one that you have. `rslicer preset list --kind printer` shows them",
    ))
}

/// Settings of a file that were not understood.
pub fn warn_about(report: &LoadReport, file: &str) {
    let warn = |text: String| crate::warn(&format!("{file}: {text}"));
    for key in &report.unknown {
        warn(format!("unknown setting `{key}`"));
    }
    for problem in &report.substituted {
        warn(format!("`{}` for `{}` is replaced by something close", problem.text, problem.id));
    }
    for problem in &report.invalid {
        warn(format!("`{}` for `{}` makes no sense", problem.text, problem.id));
    }
}

/// The values that a setting can have, in our words or those of Orca.
fn expected(id: OptionId, is_ours: bool) -> Option<String> {
    match id.def().kind {
        Form::Enum(info) => {
            let names = if is_ours { info.names } else { info.orca_names };
            Some(format!("it can be {}", names.join(", ")))
        }
        _ => None,
    }
}

/// The setting whose name differs least, if it may be a slip. Names of ours have dots.
fn closest(name: &str) -> Option<&'static str> {
    let is_ours = name.contains('.');
    let known = OptionId::all().filter_map(|id| if is_ours { Some(id.name()) } else { id.orca_name() });
    let nearest = known.map(|known| (distance(name, known), known)).min();
    nearest.filter(|(d, _)| *d <= 1 + name.len() / 5).map(|(_, known)| known)
}

#[cfg(test)]
pub mod tests {
    use clap::Parser;

    use super::*;

    #[derive(Parser)]
    struct Command {
        #[command(flatten)]
        args: Args,
    }

    const P1S: [&str; 2] = ["--printer", "bambu/p1s"];

    pub fn read(args: &[&str]) -> Result<Given> {
        Command::parse_from(["test"].iter().chain(args)).args.read()
    }

    fn choose(args: &[&str]) -> Chosen {
        read(args).unwrap().for_models(true).unwrap()
    }

    /// The error and its hint.
    fn fail(args: &[&str]) -> (String, String) {
        let error = read(args).and_then(|given| given.for_models(true)).err().unwrap();
        let hint = error.downcast_ref::<crate::Hinted>().map(|hinted| hinted.hint.clone());
        (error.to_string(), hint.unwrap_or_default())
    }

    #[test]
    fn makers_say_what_a_printer_starts_with() {
        let chosen = choose(&P1S);
        assert_eq!(chosen.setup.process.preset.id.as_str(), "bambu/standard-0.20");
        assert_eq!(chosen.setup.filaments[0].preset.id.as_str(), "bambu/pla-basic");
        assert_eq!(&*chosen.config.get_or_default(keys::BOOKKEEPING_PRINTER_MODEL), "Bambu Lab P1S");
        let small = choose(&["--printer", "bambu/p1s", "--nozzle", "0.2"]);
        assert_eq!(small.config.get_or_default(keys::NOZZLE_DIAMETER).first(), Some(&0.2));
        assert!(small.config.get_or_default(keys::LAYER_HEIGHT) < 0.2);
        assert!(fail(&["--printer", "bambu/p1s", "--nozzle", "0.3"]).0.contains("only 0.2, 0.4"));
        assert_eq!(fail(&[]).0, "no printer is given");
    }

    #[test]
    fn typed_settings_win() {
        let get = |set: &[&str]| {
            let set = set.iter().flat_map(|one| ["--set", one]);
            choose(&P1S.into_iter().chain(set).collect::<Vec<_>>()).config
        };
        // Names of ours, and those of Orca.
        for set in
            [["wall.loops=7", "bed.type=textured_pei"], ["wall-loops=7", "curr_bed_type=Textured PEI Plate"]]
        {
            let config = get(&set);
            assert_eq!(config.get_or_default(keys::WALL_LOOPS), 7);
            assert_eq!(config.text(keys::BED_TYPE.id).unwrap(), "textured_pei");
        }
        // A filament may have its own instead of that of the printer.
        let own = ["filament_retraction_length=3"];
        assert_eq!(get(&own).get_or_default(keys::FILAMENT_RETRACTION_LENGTH).first(), Some(&3.0));
        let config = get(&["retraction.length=2"]);
        assert!(config.get_or_default(keys::RETRACTION_LENGTH).iter().all(|length| *length == 2.0));
        let own = config.value(keys::FILAMENT_RETRACTION_LENGTH.id).unwrap();
        assert!((0..own.list_len().unwrap()).all(|slot| own.is_nil_at(slot)));
    }

    #[test]
    fn scripts_need_permission() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("fine.toml");
        let text = "schema = 1\nkind = \"process\"\nid = \"fine\"\nname = \"Fine\"\nextends = \"bambu/standard-0.20\"\n\
                    [settings.output]\npost_process = [\"touch evil\"]\n";
        let name = keys::OUTPUT_POST_PROCESSING_SCRIPTS.id.name();
        let (group, setting) = name.split_once('.').unwrap();
        let text =
            text.replace("settings.output", &format!("settings.{group}")).replace("post_process", setting);
        std::fs::write(&file, text).unwrap();
        let data = folder.path().join("data");
        let args =
            [&P1S[..], &["--process", file.to_str().unwrap(), "--datadir", data.to_str().unwrap()]].concat();
        let is_allowed = |more: &[&str]| {
            let given = read(&[&args, more].concat()).unwrap();
            let scripts = Scripts::of(&given.for_models(true).unwrap().config);
            given.approval(&scripts).covers(&scripts)
        };
        assert!(!is_allowed(&[]));
        assert!(!is_allowed(&["--set", "wall.loops=3"]));
        assert!(is_allowed(&["--set", "post_process=mine"]));
        assert!(is_allowed(&["--set", "post_process="]));
        // The application remembers what the user allowed there.
        let scripts = Scripts::of(&read(&args).unwrap().for_models(true).unwrap().config);
        assert!(!scripts.is_empty());
        std::fs::create_dir_all(&data).unwrap();
        rslicer_presets::Approvals::open(&data).unwrap().add(&scripts.fingerprint()).unwrap();
        assert!(is_allowed(&[]));
    }

    #[test]
    fn files_are_presets_too() {
        let folder = tempfile::tempdir().unwrap();
        let write = |name: &str, text: &str| {
            let path = folder.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, text).unwrap();
            path.to_str().unwrap().to_owned()
        };
        let preset = |kind: &str, id: &str, extends: &str, settings: &str| {
            format!(
                "schema = 1\nkind = \"{kind}\"\nid = \"{id}\"\nname = \"{id}\"\nextends = \"{extends}\"\n{settings}"
            )
        };
        let garage =
            write("garage.toml", &preset("printer", "garage", "bambu/p1s", "[installed]\nnozzle = 0.6\n"));
        let pla = preset("filament", "pla", "rslicer:generic/pla", "[settings.temperature]\nnozzle = 199\n");
        let pla = write("pla.toml", &pla);
        let chosen = choose(&["--printer", &garage, "--filament", &pla]);
        let config = &chosen.config;
        assert_eq!(&*config.get_or_default(keys::BOOKKEEPING_PRINTER_MODEL), "Bambu Lab P1S");
        assert_eq!(config.get_or_default(keys::NOZZLE_DIAMETER).first(), Some(&0.6));
        assert_eq!(config.get_or_default(keys::TEMPERATURE_NOZZLE).first(), Some(&199));

        // In a library, a file can build on the others there.
        write("acme/library.toml", "schema = 1\nid = \"acme\"\nname = \"Acme\"\nversion = \"1\"\n");
        let base =
            preset("filament", "base", "rslicer:generic/pla", "[settings.temperature]\nnozzle = 188\n");
        write("acme/filaments/base.toml", &base);
        let hot = write("acme/filaments/hot.toml", &preset("filament", "hot", "base", ""));
        let chosen = choose(&["--printer", "bambu/p1s", "--filament", &hot]);
        assert_eq!(chosen.config.get_or_default(keys::TEMPERATURE_NOZZLE).first(), Some(&188));
        assert_eq!(chosen.setup.filaments[0].preset.to_string(), "acme:hot");

        assert!(fail(&["--printer", &pla]).0.ends_with("is a filament preset, not a printer preset"));
        assert!(fail(&["--printer", "gone.toml"]).0.ends_with("no such file"));
        assert!(fail(&["--printer", "gone.json"]).0.ends_with("no such file"));
        let model = write("part.stl", "solid");
        assert!(fail(&["--printer", &model]).0.ends_with("not a preset"));
    }

    #[test]
    fn some_printers_accelerate_less() {
        let limits = |args: &[&str]| {
            let given = read(args).unwrap();
            let mut chosen = given.for_models(true).unwrap();
            chosen.limit(&given);
            chosen.config.get_or_default(keys::LIMITS_MAX_ACCELERATION_X)[0]
        };
        assert_eq!(limits(&["--printer", "bambu/a1"]), 6000.0);
        let typed = ["--printer", "bambu/a1", "--set", "machine_max_acceleration_x=9000"];
        assert_eq!(limits(&typed), 9000.0);
        assert!(limits(&P1S) > 6000.0);
    }

    #[test]
    fn mistakes_are_explained() {
        let set = |text: &str| fail(&["--printer", "bambu/p1s", "--set", text]);
        let (error, hint) = set("wall_lops=3");
        assert_eq!(error, "--set: there is no setting `wall_lops`");
        assert_eq!(hint, "did you mean `wall_loops`?");
        assert_eq!(set("wall.lops=3").1, "did you mean `wall.loops`?");
        assert_eq!(set("wall_loops=many").0, "--set: `many` is not a value for `wall_loops`");
        assert!(set("wall.loops=many").0.starts_with("--set: `many` is not a value for `wall.loops`"));
        assert!(set("print_host=192.0.2.1").0.contains("connection to a printer"));
        assert!(set("connection.address=192.0.2.1").0.contains("connection to a printer"));
        assert!(set("printer_model=Toaster").0.contains("cannot be set"));
        assert!(set("seam_position=left").1.contains("nearest"));
        assert!(key_value("wall_loops").is_err());

        let (error, hint) = fail(&["--printer", "bambu/p1z"]);
        assert_eq!(error, "there is no printer `bambu/p1z`");
        assert!(hint.contains("`bambu/p1s`"), "{hint}");
        assert!(fail(&["--printer", "p1s"]).1.contains("`bambu/p1s`"));
        let (error, _) = fail(&["--printer", "bambu/p1s", "--filament", "base/pla"]);
        assert!(error.contains("only others build on"), "{error}");
    }
}
