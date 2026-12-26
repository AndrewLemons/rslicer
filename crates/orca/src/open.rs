//! Projects of OrcaSlicer, Bambu Studio and older versions of this program: one configuration for everything, which names the
//! presets, what those inherit from, and the settings that differ.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rslicer_config::names::clean_name;
use rslicer_config::normalize::normalize;
use rslicer_config::variants::{Table, resize_mixed_filaments};
use rslicer_config::{DynamicConfig, Key, List, Lookup, MAX_FILAMENTS, OptionId, Value, keys};
use rslicer_presets::trust::{Danger, Place};
use rslicer_presets::{
    ComposeError, Composition, DEFAULT_COLOR, Facts, Installed, Kind, Libraries, Library, LibraryError,
    LibraryId, PresetKey, PrinterInUse, Setup,
};

use crate::import::{LeftOut, Note, ORDER, Why};
use crate::inherit;
use crate::interop::Names;
use crate::make::{FILES, Found, Made, Maker, Raw, Wish, usual_spots};
use crate::sheet::{INSTALLED, Sheet, lists, table};

/// What a project file says about its presets.
#[derive(Clone, Copy, Debug)]
pub struct Saved<'a> {
    /// All settings, as in `threemf::Project::config`.
    pub config: &'a DynamicConfig,
    /// The presets in the project, as JSON.
    pub presets: &'a [(Kind, &'a str)],
}

/// The presets of a project, ready to be used here.
#[derive(Clone, Debug)]
pub struct Opened {
    /// Settings of the project that differ from the presets are edits in it.
    pub setup: Setup,
    /// The presets that are not from here: a library of a stranger, for `Document::library`.
    pub library: Option<Arc<Library>>,
    /// Printer, process, then the filaments.
    pub presets: Vec<Use>,
    /// Settings that the project does not declare as changed but that are not what they are here now. The project may just be
    /// older than the presets, so those here count. If the project declares no change of the preset at all, that is only for what
    /// could do harm, and other values are kept as edits.
    pub followed: Vec<Followed>,
    /// For [`describe_stated`](crate::describe::describe_stated), as long as the presets stay the same.
    pub stated: Vec<Stated>,
}

/// A preset of a project, and what became of it.
#[derive(Clone, Debug, PartialEq)]
pub struct Use {
    pub place: Place,
    /// The name in the project; empty if it has none.
    pub name: String,
    pub origin: Origin,
    pub notes: Vec<Note>,
}

/// Where a preset is from now.
#[derive(Clone, Debug, PartialEq)]
pub enum Origin {
    /// A preset that is here.
    Known(PresetKey),
    /// The project had it, or it was made from the settings of the project.
    Project(PresetKey),
    /// The project says nothing about it, so that of the user is kept.
    Kept,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Followed {
    pub place: Place,
    pub id: OptionId,
    pub saved: rslicer_config::Value,
    pub here: rslicer_config::Value,
}

#[derive(Debug, thiserror::Error)]
pub enum OpenError {
    #[error("the settings do not say which {} they are for", list(missing))]
    Incomplete { missing: Vec<Kind> },
    #[error("the settings of {found} nozzle variants do not fit {filaments} filaments")]
    Variants { filaments: usize, found: usize },
    #[error("{found} {what} are more than can be used")]
    TooMany { what: &'static str, found: usize },
    #[error("a preset of the project cannot be used: {0}")]
    Preset(Why),
    #[error("the presets of the project cannot be used: {0}")]
    Compose(#[from] ComposeError),
    #[error("the presets of the project cannot be used: {0}")]
    Library(#[from] LibraryError),
    #[error("the presets of the project cannot be unpacked: {0}")]
    Io(#[from] std::io::Error),
}

fn list(kinds: &[Kind]) -> String {
    kinds.iter().map(ToString::to_string).collect::<Vec<_>>().join(" and ")
}

/// Options that belong to a project rather than to presets. The type of the nozzles is among what is installed.
///
// Orca: PresetBundle.cpp::s_project_options
pub(crate) const PROJECT: [OptionId; 23] = [
    keys::PROJECT_FLUSH_LOAD_UNLOAD_VOLUMES.id,
    keys::PROJECT_FLUSH_VOLUMES.id,
    keys::PROJECT_FILAMENT_COLORS.id,
    keys::PROJECT_FILAMENT_COLOR_TYPES.id,
    keys::PROJECT_FILAMENT_MULTI_COLORS.id,
    keys::PROJECT_PRIME_TOWER_X.id,
    keys::PROJECT_PRIME_TOWER_Y.id,
    keys::BED_TYPE.id,
    keys::PROJECT_FLUSH_MULTIPLIER.id,
    keys::PROJECT_FLUSH_FAST_MULTIPLIER.id,
    keys::PROJECT_PRIME_VOLUME_MODE.id,
    keys::PROJECT_FILAMENT_ASSIGNMENT.id,
    keys::PROJECT_FILAMENT_TO_EXTRUDER.id,
    keys::PROJECT_FILAMENT_TO_NOZZLE_FLOW.id,
    keys::PROJECT_FILAMENT_TO_NOZZLE.id,
    keys::PROJECT_HAS_FILAMENT_SWITCHER.id,
    keys::MIXED_FILAMENT_ENABLED.id,
    keys::MIXED_FILAMENT_COMPONENTS.id,
    keys::MIXED_FILAMENT_SUBLAYER_RATIOS.id,
    keys::MIXED_FILAMENT_GRADIENT_ENABLED.id,
    keys::MIXED_FILAMENT_GRADIENT_RANGE.id,
    keys::MIXED_FILAMENT_GRADIENT_CURVE.id,
    keys::MIXED_FILAMENT_GRADIENT_PER_PART.id,
];

/// Lists whose length says nothing about filaments or nozzles.
const FREE: [OptionId; 2] = [keys::PROJECT_PRIME_TOWER_X.id, keys::PROJECT_PRIME_TOWER_Y.id];

/// Finds the presets of a project that has none of ours. `base` stands in for what the project says nothing about, for example
/// because somebody cleaned it up to share just the models; without it, that is an error.
///
/// The result is the work of a stranger: ask [`Libraries::setup_risks`] before it is used.
///
// Orca: PresetBundle.cpp::load_config_file_config
pub fn open(libraries: &Libraries, saved: Saved, base: Option<&Setup>) -> Result<Opened, OpenError> {
    let missing = missing(saved.config);
    if base.is_none() && !missing.is_empty() {
        return Err(OpenError::Incomplete { missing });
    }
    Opening::new(libraries, saved, base, missing)?.open()
}

/// The part of a project's settings that belongs to one preset.
struct Part {
    kind: Kind,
    place: Place,
    name: String,
    parent: String,
    /// The settings that differ from the parent, by the project's own account.
    declared: Vec<OptionId>,
    filament_id: String,
    config: DynamicConfig,
}

/// A preset that was found or made for a part.
struct Recognized {
    key: PresetKey,
    origin: Origin,
    notes: Vec<Note>,
    /// Whether the settings of the project are in it already.
    is_complete: bool,
    /// For the presets of Orca. What the project does not declare as changed is as it is here.
    is_official: bool,
}

struct Opening<'a> {
    config: DynamicConfig,
    base: Option<&'a Setup>,
    missing: Vec<Kind>,
    maker: Maker,
    /// The presets in the project.
    embedded: Vec<Raw>,
    uses: Vec<Use>,
    followed: Vec<Followed>,
}

impl<'a> Opening<'a> {
    fn new(
        libraries: &Libraries,
        saved: Saved,
        base: Option<&'a Setup>,
        missing: Vec<Kind>,
    ) -> Result<Self, OpenError> {
        let mut config = saved.config.clone();
        let nozzles = config.value(keys::NOZZLE_DIAMETER.id).and_then(Value::list_len).unwrap_or(0);
        for (what, found) in [("filaments", filament_count(&config)), ("nozzles", nozzles)] {
            if found > MAX_FILAMENTS {
                return Err(OpenError::TooMany { what, found });
            }
        }
        // Tells what a printer had loaded when the project was saved.
        config.remove(keys::PROJECT_DYNAMIC_FILAMENT_ASSIGNMENT);
        config.retain(|id, _| !id.is_connection() && !FILES.contains(&id));
        let read = |(kind, text): &(Kind, &str)| {
            let raw = Raw::parse(Path::new("project"), text);
            raw.inspect_err(|why| tracing::warn!("skipping a preset of the project: {why}"))
                .ok()
                .map(|raw| Raw { kind: *kind, ..raw })
        };
        Ok(Self {
            config,
            base,
            missing,
            maker: Maker::new(libraries),
            embedded: saved.presets.iter().filter_map(read).collect(),
            uses: Vec::new(),
            followed: Vec::new(),
        })
    }

    /// What stands in for a kind that the project says nothing about.
    fn base_of(&self, kind: Kind) -> Option<&'a Setup> {
        self.base.filter(|_| self.missing.contains(&kind))
    }

    fn part(&self, kind: Kind, index: usize, place: Place, name: String, config: DynamicConfig) -> Part {
        let text = |key: Key<List<Arc<str>>>, index: usize| {
            self.config.get_or_default(key).get(index).map(ToString::to_string).unwrap_or_default()
        };
        let declared = text(keys::BOOKKEEPING_CHANGED_SETTINGS, index);
        let declared = declared.split(';').filter_map(|key| OptionId::from_orca_name(key.trim())).collect();
        let filament_id = match place {
            Place::Filament(slot) => text(keys::BOOKKEEPING_FILAMENT_IDS, slot),
            _ => String::new(),
        };
        Part {
            kind,
            place,
            name,
            parent: text(keys::BOOKKEEPING_INHERITS_ALL, index),
            declared,
            filament_id,
            config,
        }
    }

    fn own(&self, kind: Kind) -> DynamicConfig {
        let (ids, names) = table(kind).keys();
        let more = [ids.id, names.id, keys::BOOKKEEPING_PRINTER_MODEL.id, keys::NOZZLE_DIAMETER.id];
        let mut own = DynamicConfig::new();
        let is_own = |id: &OptionId| {
            (id.is_in(kind) && !PROJECT.contains(id))
                || more.contains(id)
                || INSTALLED.contains(id) && kind == Kind::Printer
        };
        own.apply_only(&self.config, self.config.ids().filter(is_own));
        own
    }

    fn open(mut self) -> Result<Opened, OpenError> {
        let count = match self.base_of(Kind::Filament) {
            Some(base) => base.filaments.len(),
            None => filament_count(&self.config),
        };
        let text = |config: &DynamicConfig, key| config.get_or_default::<Arc<str>>(key).to_string();
        let printer_name = text(&self.config, keys::BOOKKEEPING_PRINTER_PRESET);
        let printer = self.part(
            Kind::Printer,
            count + 1,
            Place::Printer,
            printer_name.clone(),
            self.own(Kind::Printer),
        );
        let process_name = text(&self.config, keys::BOOKKEEPING_PROCESS_PRESET);
        let process = self.part(Kind::Process, 0, Place::Process, process_name, self.own(Kind::Process));

        let (printer_in_use, printer_found) = self.printer(&printer)?;
        self.maker.publish()?;
        let facts = self.maker.libraries.facts_in_use(&printer_in_use).map_err(ComposeError::from)?;
        let places = self.maker.in_use(&printer_in_use).map_err(ComposeError::from)?;
        let process_found = match self.base_of(Kind::Process) {
            Some(base) => kept(&base.process.preset),
            None => self.recognize(&process, &places)?,
        };
        let mut filaments = Vec::new();
        if self.base_of(Kind::Filament).is_none() {
            let names: List<Arc<str>> = self.config.get_or_default(keys::BOOKKEEPING_FILAMENT_PRESETS);
            let mut parts: Vec<Part> = (0..count)
                .map(|slot| {
                    let name = names.get(slot).map(ToString::to_string).unwrap_or_default();
                    self.part(Kind::Filament, slot + 1, Place::Filament(slot), name, DynamicConfig::new())
                })
                .collect();
            for part in &mut parts {
                let name = if part.parent.is_empty() { &mut part.name } else { &mut part.parent };
                if let Some(new) = split_preset(&printer_name, name) {
                    *name = new.into();
                }
            }
            let configs = self.split_filaments(&parts, facts.first().unwrap_or(&Facts::default()))?;
            for (mut part, config) in parts.into_iter().zip(configs) {
                part.config = config;
                let found = self.recognize(&part, &places)?;
                filaments.push((part, found));
            }
        }
        self.maker.publish()?;

        let base_filaments = self.base_of(Kind::Filament).map(|base| base.filaments.clone());
        let mut setup = Setup {
            printer: printer_in_use,
            process: match self.base_of(Kind::Process) {
                Some(base) => base.process.clone(),
                None => process_found.key.clone().into(),
            },
            filaments: base_filaments
                .unwrap_or_else(|| filaments.iter().map(|(_, found)| found.key.clone().into()).collect()),
            project: DynamicConfig::new(),
        };
        let composition = self.maker.libraries.compose(&setup)?;
        setup.project = self.project(&composition, count);
        // Where the cutter is belongs to the printer, though no preset says it.
        let cutter = keys::PROJECT_CUTTER_PATH.id;
        if let Some(saved) = self.config.value(cutter).filter(|saved| !saved.is_close(cutter.default_value()))
        {
            let (saved, here) = (saved.clone(), cutter.default_value().clone());
            self.followed.push(Followed { place: Place::Project, id: cutter, saved, here });
        }
        // Filaments get the slots of the tool that prints them, which the project says.
        let composition = self.maker.libraries.compose(&setup)?;

        // Orca has a preset for each kind of nozzle of some printers where we have one with a slot for each. What a project says
        // about the others is not about this printer then.
        let slots = self.config.get(keys::BOOKKEEPING_PRINTER_VARIANTS).map_or(0, |list| list.len());
        let is_mounted_only = (1..composition.printer.places.len()).contains(&slots);
        let all = [(&printer, &printer_found), (&process, &process_found)];
        let all: Vec<_> =
            all.into_iter().chain(filaments.iter().map(|(part, found)| (part, found))).collect();
        let mut meant = Vec::new();
        for (part, found) in &all {
            let (own, edits) = match part.place {
                Place::Filament(slot) => (&composition.filaments[slot], &mut setup.filaments[slot].edits),
                Place::Process => (&composition.process, &mut setup.process.edits),
                _ => (&composition.printer, &mut setup.printer.edits),
            };
            let elsewhere = self.elsewhere(part, found, own);
            if !found.is_complete {
                let (changes, others) = edits_of(part, found, own, elsewhere.as_ref(), is_mounted_only);
                edits.apply(&changes);
                self.followed.extend(others.iter().map(|(id, saved)| Followed {
                    place: part.place.clone(),
                    id,
                    saved: saved.clone(),
                    here: own.settings.value(id).unwrap_or(id.default_value()).clone(),
                }));
            }
            meant.push(elsewhere);
        }
        self.follow(&mut setup, &composition, &all, &meant)?;

        for (part, found) in all {
            let (place, name) = (part.place.clone(), clean_name(&part.name));
            self.uses.push(Use { place, name, origin: found.origin.clone(), notes: found.notes.clone() });
        }
        if let Some(base) = self.base_of(Kind::Filament) {
            let kept = |slot| Use {
                place: Place::Filament(slot),
                name: String::new(),
                origin: Origin::Kept,
                notes: Vec::new(),
            };
            self.uses.extend((0..base.filaments.len()).map(kept));
        }
        self.finish(setup)
    }

    /// Gives the new library its name for good.
    fn finish(self, mut setup: Setup) -> Result<Opened, OpenError> {
        let home = self.maker.home().clone();
        let library = self.maker.finish()?;
        let mut presets = self.uses;
        let mut config = self.config;
        if let Some(printers) = config.get(keys::BOOKKEEPING_PROCESS_COMPATIBLE_PRINTERS) {
            config.set(keys::BOOKKEEPING_COMPATIBLE_PRINTERS, printers);
        }
        let config = Arc::new(config);
        let stated = presets.iter().filter_map(|one| {
            let Origin::Known(key) = &one.origin else { return None };
            let kind = match one.place {
                Place::Printer => Kind::Printer,
                Place::Process => Kind::Process,
                _ => Kind::Filament,
            };
            let is_official = key.library.as_str() == LibraryId::OFFICIAL;
            let (name, config) = (one.name.clone(), config.clone());
            is_official.then(|| Stated { kind, key: key.clone(), name, config })
        });
        let stated = stated.collect();
        if let Some(library) = &library {
            let rename = |key: &mut PresetKey| {
                if key.library == home {
                    key.library = library.id().clone();
                }
            };
            rename(&mut setup.printer.preset);
            rename(&mut setup.process.preset);
            setup.filaments.iter_mut().for_each(|one| rename(&mut one.preset));
            for one in &mut presets {
                if let Origin::Known(key) | Origin::Project(key) = &mut one.origin {
                    rename(key);
                }
            }
        }
        Ok(Opened { setup, library, presets, followed: self.followed, stated })
    }

    /// The printer, with what is installed in it.
    fn printer(&mut self, part: &Part) -> Result<(PrinterInUse, Recognized), OpenError> {
        if let Some(base) = self.base_of(Kind::Printer) {
            return Ok((base.printer.clone(), kept(&base.printer.preset)));
        }
        let found = self.recognize(part, &[])?;
        let mut printer = PrinterInUse::from(found.key.clone());
        let known = self.maker.find(Kind::Printer, &part.name).filter(|known| known.key == found.key);
        let known = known.or_else(|| {
            let key = found.key.clone();
            (!found.is_complete).then_some(Found { key, facts: Vec::new() })
        });
        if let Some(known) = known {
            // Its name says what is installed, unless the project declares another nozzle.
            let mut config = part.config.clone();
            let usual = known.facts.first().and_then(|facts| facts.nozzle.first()).copied();
            let nozzles = config.get_or_default(keys::NOZZLE_DIAMETER);
            if let Some(usual) = usual.filter(|_| !part.declared.contains(&keys::NOZZLE_DIAMETER.id)) {
                let here = List::from(vec![usual]);
                if nozzles.iter().any(|nozzle| (nozzle - usual).abs() > 1e-6) {
                    self.followed.push(Followed {
                        place: Place::Printer,
                        id: keys::NOZZLE_DIAMETER.id,
                        saved: nozzles.to_vec().into(),
                        here: here.to_vec().into(),
                    });
                }
                // Some presets list a nozzle twice for a printer that has one.
                config.set(keys::NOZZLE_DIAMETER, here);
            }
            match self.maker.printer(&part.name, &[config], Some(&known)) {
                Ok(section) => printer.installed = section.installed,
                Err(why) => return Err(OpenError::Preset(why)),
            }
        }
        Ok((printer, found))
    }

    /// Finds what a part of the project was made from.
    ///
    // Orca: Preset.cpp::PresetCollection::load_external_preset
    fn recognize(&mut self, part: &Part, places: &[Facts]) -> Result<Recognized, OpenError> {
        let is_it = |raw: &Raw| raw.kind == part.kind && raw.name == part.name;
        if let Some(index) = self.embedded.iter().position(is_it) {
            let wish = Wish { places, ..Wish::default() };
            match self.maker.make(&self.embedded, index, wish) {
                Ok((made, notes)) => {
                    let key = made.key().clone();
                    let (origin, is_official) = match made {
                        Made::New(_) => (Origin::Project(key.clone()), false),
                        Made::Known(..) => (Origin::Known(key.clone()), true),
                    };
                    return Ok(Recognized { key, origin, notes, is_complete: false, is_official });
                }
                // The settings of the project have everything too.
                Err(why) => tracing::warn!("the preset `{}` of the project is not used: {why}", part.name),
            }
        }
        if let Some(found) = self.maker.find(part.kind, &part.name) {
            let is_official = found.key.library.as_str() == LibraryId::OFFICIAL;
            let origin = Origin::Known(found.key.clone());
            return Ok(Recognized {
                key: found.key,
                origin,
                notes: Vec::new(),
                is_complete: false,
                is_official,
            });
        }
        let mut raw = Raw {
            kind: part.kind,
            file: PathBuf::from("project"),
            name: if part.name.is_empty() { "Unnamed".into() } else { part.name.clone() },
            parent: part.parent.clone(),
            is_whole: true,
            filament_id: part.filament_id.clone(),
            config: part.config.clone(),
            notes: Vec::new(),
            of_vendor: None,
        };
        // What was not changed is as it is here now.
        if !part.declared.is_empty() && self.maker.has_parent(part.kind, &part.parent) {
            raw.config
                .retain(|id, _| !id.is_setting() || INSTALLED.contains(&id) || part.declared.contains(&id));
        }
        let wish = Wish { places, is_new: true, is_forced: true };
        let (made, notes) = self.maker.make(&[raw], 0, wish).map_err(OpenError::Preset)?;
        let key = made.key().clone();
        let origin = Origin::Project(key.clone());
        Ok(Recognized { key, origin, notes, is_complete: true, is_official: false })
    }

    /// The settings of the project itself.
    fn project(&self, composition: &Composition, count: usize) -> DynamicConfig {
        let mut project = DynamicConfig::new();
        if let Some(base) = self.base_of(Kind::Filament) {
            let colors = base.project.get(keys::PROJECT_FILAMENT_COLORS);
            if let Some(colors) = colors {
                project.set(keys::PROJECT_FILAMENT_COLORS, colors);
            }
        }
        for (id, value) in self.config.iter().filter(|(id, _)| PROJECT.contains(id)) {
            // Lists for each filament, nozzle or pair of them cannot be used with another length.
            let is_mixed = id.is_grouped_with(keys::MIXED_FILAMENT_ENABLED);
            let known = composition.config.value(id).and_then(Value::list_len);
            if is_mixed || FREE.contains(&id) || value.list_len() == known {
                _ = project.set_value(id, value.clone());
            }
        }
        if let Some(colors) = project.get(keys::PROJECT_FILAMENT_COLORS) {
            let color =
                |color: &Arc<str>| if color.is_empty() { DEFAULT_COLOR.into() } else { color.clone() };
            project.set(keys::PROJECT_FILAMENT_COLORS, colors.iter().map(color).collect());
        }
        if project.ids().any(|id| id.is_grouped_with(keys::MIXED_FILAMENT_ENABLED)) {
            resize_mixed_filaments(&mut project, count, count);
        }
        project
    }

    /// Vendors change their G-code and limits all the time, so most projects of others differ from the presets that they name.
    /// Where a project does not declare a change, the preset here is what it means, but only where it matters for safety:
    /// harmless values stay as they are.
    ///
    /// If the diameter of the nozzle follows, so do the widths and heights of lines, which were made for another one.
    ///
    /// `meant` has what [`elsewhere`](Self::elsewhere) says of each part.
    fn follow(
        &mut self,
        setup: &mut Setup,
        composition: &Composition,
        parts: &[(&Part, &Recognized)],
        meant: &[Option<DynamicConfig>],
    ) -> Result<(), OpenError> {
        let strangers = [self.maker.home().clone()];
        let risks = self.maker.libraries.setup_risks(setup, &strangers).map_err(ComposeError::from)?;
        let has_other_nozzle = self.followed.iter().any(|one| one.id == keys::NOZZLE_DIAMETER.id);
        for ((part, found), meant) in parts.iter().zip(meant) {
            if !matches!(found.origin, Origin::Known(_)) {
                continue;
            }
            let (own, edits) = match part.place {
                Place::Filament(slot) => (&composition.filaments[slot], &mut setup.filaments[slot].edits),
                Place::Process => (&composition.process, &mut setup.process.edits),
                _ => (&composition.printer, &mut setup.printer.edits),
            };
            let risky = risks.found.iter().filter(|risk| risk.place == part.place);
            let mut ids: Vec<OptionId> = risky
                .filter_map(|risk| match &risk.danger {
                    Danger::Setting { id, .. } => Some(*id),
                    Danger::Scripts { .. } => Some(keys::OUTPUT_POST_PROCESSING_SCRIPTS.id),
                    _ => None,
                })
                .collect();
            if has_other_nozzle && part.kind == Kind::Process {
                ids.extend(edits.ids().filter(|id| id.def().is_nozzle_sized));
            }
            ids.retain(|id| !part.declared.contains(id));
            let is_meant = |id: OptionId| {
                let meant = meant.as_ref().and_then(|meant| meant.value(id));
                meant.zip(edits.value(id)).is_some_and(|(meant, saved)| meant.is_close(saved))
            };
            ids.retain(|id| !is_meant(*id));
            for id in ids {
                let Some(saved) = edits.remove(id) else { continue };
                let here = own.settings.value(id).cloned().unwrap_or_else(|| id.default_value().clone());
                self.followed.push(Followed { place: part.place.clone(), id, saved, here });
            }
        }
        Ok(())
    }

    /// What a preset of Orca has, if the project uses it where another one took its place in our library: with another
    /// nozzle or in another printer than it is for. Its values are as good as those of the preset that is there.
    fn elsewhere(
        &self,
        part: &Part,
        found: &Recognized,
        own: &rslicer_presets::Part,
    ) -> Option<DynamicConfig> {
        if part.kind == Kind::Printer || !found.is_official {
            return None;
        }
        let known = Names::get().find(part.kind, &part.name).filter(|known| known.key() == found.key)?;
        let facts = known.nearest(&self.maker.libraries, &own.facts())?;
        Some(lists(&own.chain, part.kind, &facts))
    }

    /// The settings of each filament.
    ///
    // Orca: PresetBundle.cpp::load_config_file_config, FilamentDevValueSplitter
    fn split_filaments(&self, parts: &[Part], facts: &Facts) -> Result<Vec<DynamicConfig>, OpenError> {
        let count = parts.len();
        // Files from before there were variants have one slot for each filament, and none of the tables.
        let variants = self.config.get_or_default(keys::BOOKKEEPING_FILAMENT_VARIANTS);
        let slots = if variants.len() < count { count } else { variants.len() };
        let owners = self.config.get(keys::BOOKKEEPING_FILAMENT_INDICES).filter(|list| list.len() >= count);
        let owners = owners.unwrap_or_else(|| (1..=count as i32).collect());
        if slots != owners.len() {
            return Err(OpenError::Variants { filaments: count, found: slots });
        }
        let counts = self.config.get_or_default(keys::BOOKKEEPING_DRYING_VALUE_COUNT);
        let libraries = &self.maker.libraries;
        let presets: Vec<Option<DynamicConfig>> = (parts.iter())
            .map(|part| {
                let named = |name: &str| self.maker.find(Kind::Filament, name);
                let found = named(&part.name).or_else(|| named(&part.parent))?;
                Some(libraries.chain(Kind::Filament, &found.key).ok()?.resolve(facts))
            })
            .collect();
        let mut out = vec![DynamicConfig::new(); count];
        for (id, value) in self.own(Kind::Filament).iter() {
            let is_drying = inherit::is_drying(id);
            let len = value.list_len();
            let ranges = len.filter(|_| is_drying).and_then(|len| {
                let prefix = format!("{}:", id.orca_name()?);
                let stated = counts.iter().find_map(|entry| entry.strip_prefix(&prefix));
                let stated = stated.and_then(|list| list.split(',').map(|n| n.trim().parse().ok()).collect());
                let in_preset = |index: usize| presets[index].as_ref()?.value(id)?.list_len();
                ranges(len, count, stated, |index| in_preset(index).unwrap_or(0))
            });
            for (index, own) in out.iter_mut().enumerate() {
                let part = match (len, &ranges, Table::of(id)) {
                    (None, ..) => value.clone(),
                    (_, Some(ranges), _) => value.select(ranges[index].clone()),
                    (Some(1..), None, Some((Table::Filament, stride))) => {
                        let mine = (0..slots).filter(|slot| owners[*slot] == index as i32 + 1);
                        value.select(mine.flat_map(|slot| slot * stride..(slot + 1) * stride))
                    }
                    (Some(1..), ..) => value.select([index]),
                    (Some(0), ..) => continue,
                };
                own.set_value(id, part).expect("the type stays the same");
            }
        }
        for own in &mut out {
            own.remove(keys::BOOKKEEPING_FILAMENT_INDICES);
            if variants.len() < count {
                own.remove(keys::BOOKKEEPING_FILAMENT_VARIANTS);
            }
        }
        Ok(out)
    }
}

/// A preset of the user that stands in for one that the project does not have.
fn kept(key: &PresetKey) -> Recognized {
    let key = key.clone();
    Recognized { key, origin: Origin::Kept, notes: Vec::new(), is_complete: false, is_official: false }
}

/// What a project changes about a preset that is here, and what is only another version of the preset.
fn edits_of(
    part: &Part,
    found: &Recognized,
    own: &rslicer_presets::Part,
    elsewhere: Option<&DynamicConfig>,
    is_mounted_only: bool,
) -> (DynamicConfig, DynamicConfig) {
    let mut config = part.config.clone();
    if found.origin == Origin::Kept {
        // Lists for each nozzle cannot be used with another number of them.
        config.retain(|id, value| {
            own.settings.value(id).is_none_or(|here| here.list_len() == value.list_len())
        });
    }
    let facts: Vec<Facts> = own.facts();
    let sheet = Sheet::whole(part.kind, [config], &usual_spots(part.kind, &facts));
    // The project has a plate already, so that the usual one of the printer makes no difference. Orca knows it for models only.
    let is_plate = |id: OptionId| id == keys::BED_DEFAULT_TYPE.id && !part.declared.contains(&id);
    let is_other = |id: OptionId| {
        let meant = elsewhere.and_then(|meant| meant.value(id));
        meant.is_some_and(|meant| own.settings.value(id).is_none_or(|here| !here.is_close(meant)))
    };
    let is_declared = |id: OptionId| {
        !found.is_official || part.declared.is_empty() || part.declared.contains(&id) || is_other(id)
    };
    let mut edits = sheet.edits(own, is_mounted_only, |id| !PROJECT.contains(&id) && !is_plate(id));
    // Projects have the settings as they are printed, where some follow from others: a vase has one wall.
    let mut settled = own.settings.clone();
    settled.apply_only(&edits, [keys::SPIRAL_VASE_ENABLED.id].into_iter().filter(|id| is_declared(*id)));
    normalize(&mut settled);
    edits.retain(|id, value| {
        id == keys::SPIRAL_VASE_ENABLED.id || settled.value(id).is_none_or(|settled| !settled.is_close(value))
    });
    let mut others = edits.clone();
    others.retain(|id, _| !is_declared(id));
    edits.retain(|id, _| is_declared(id));
    (edits, others)
}

/// Which presets a configuration says nothing about. Most settings may be missing, but one that every project has must be there,
/// or the name of the preset.
pub fn missing(config: &DynamicConfig) -> Vec<Kind> {
    let has = |kind: Kind| match kind {
        Kind::Printer => {
            config.contains(keys::BED_PRINTABLE_AREA)
                || !config.get_or_default(keys::BOOKKEEPING_PRINTER_PRESET).is_empty()
        }
        Kind::Process => {
            config.contains(keys::LAYER_HEIGHT)
                || !config.get_or_default(keys::BOOKKEEPING_PROCESS_PRESET).is_empty()
        }
        Kind::Filament => filament_count(config) > 0,
    };
    Kind::ALL.into_iter().filter(|kind| !has(*kind)).collect()
}

fn filament_count(config: &DynamicConfig) -> usize {
    let length = |id| config.value(id).and_then(Value::list_len).unwrap_or(0);
    match length(keys::PROJECT_FILAMENT_COLORS.id) {
        0 => length(keys::BOOKKEEPING_FILAMENT_PRESETS.id).max(length(keys::MATERIAL_TYPE.id)),
        colors => colors,
    }
}

/// Where each filament's part of a list of any length lies: as the project says, or else by the lengths in the
/// presets. Filaments without one share the rest evenly.
fn ranges(
    len: usize,
    count: usize,
    stated: Option<Vec<usize>>,
    in_preset: impl Fn(usize) -> usize,
) -> Option<Vec<std::ops::Range<usize>>> {
    let fits = |counts: &Vec<usize>| {
        counts.len() == count && counts.iter().try_fold(0usize, |sum, n| sum.checked_add(*n)) == Some(len)
    };
    let guess = |known: Vec<usize>| {
        let unknown = known.iter().filter(|n| **n == 0).count();
        let rest = len.checked_sub(known.iter().sum())?;
        if unknown == 0 {
            return Some(known);
        }
        let share = rest / unknown;
        (share > 0).then(|| known.into_iter().map(|n| if n == 0 { share } else { n }).collect())
    };
    let counts = stated.filter(|counts| fits(counts) && !counts.contains(&0));
    let counts = counts.or_else(|| guess((0..count).map(in_preset).collect()).filter(fits));
    let counts = counts.or_else(|| guess(vec![0; count]).filter(fits))?;
    let mut end = 0;
    let ranges = counts.into_iter().map(|n| {
        end += n;
        end - n..end
    });
    Some(ranges.collect())
}

/// Some filaments once had one preset for several nozzles, which now have their own.
///
// Orca: PresetBundle.cpp::filament_preset_convert
fn split_preset(printer: &str, filament: &str) -> Option<&'static str> {
    Some(match (printer, filament) {
        ("Bambu Lab H2D 0.6 nozzle", "Bambu PLA Basic @BBL H2D") => "Bambu PLA Basic @BBL H2D 0.6 nozzle",
        ("Bambu Lab H2D 0.6 nozzle", "Bambu PLA Matte @BBL H2D") => "Bambu PLA Matte @BBL H2D 0.6 nozzle",
        ("Bambu Lab H2D 0.6 nozzle", "Bambu ABS @BBL H2D") => "Bambu ABS @BBL H2D 0.6 nozzle",
        ("Bambu Lab H2D 0.8 nozzle", "Bambu PETG HF @BBL H2D 0.6 nozzle") => {
            "Bambu PETG HF @BBL H2D 0.8 nozzle"
        }
        ("Bambu Lab H2D 0.8 nozzle", "Bambu ASA @BBL H2D 0.6 nozzle") => "Bambu ASA @BBL H2D 0.8 nozzle",
        _ => return None,
    })
}

impl Opened {
    /// The ids of the libraries that are not to be trusted, as [`trust`](rslicer_presets::trust) wants them.
    pub fn strangers(&self) -> Vec<LibraryId> {
        self.library.iter().map(|library| library.id().clone()).collect()
    }
}

/// Presets from JSON files on the command line.
#[derive(Clone, Debug, Default)]
pub struct Files {
    /// To be added to the libraries. `None` if the files are all presets that are here already.
    pub library: Option<Arc<Library>>,
    /// One for each path, in the same order.
    pub presets: Vec<FromFile>,
    /// For [`describe_stated`](crate::describe::describe_stated).
    pub stated: Vec<Stated>,
}

/// What a file of Orca says itself about a preset of a vendor. Our library can have the same preset under another name, or for
/// more printers.
#[derive(Clone, Debug)]
pub struct Stated {
    pub(crate) kind: Kind,
    /// What the preset is here.
    pub(crate) key: PresetKey,
    pub(crate) name: String,
    pub(crate) config: Arc<DynamicConfig>,
}

#[derive(Clone, Debug)]
pub struct FromFile {
    pub path: PathBuf,
    pub kind: Kind,
    pub name: String,
    pub key: PresetKey,
    /// For printers: the nozzle that the file is for.
    pub installed: Installed,
    pub notes: Vec<Note>,
}

#[derive(Debug, thiserror::Error)]
pub enum FilesError {
    #[error("{}: {}", .0.file.display(), .0.why)]
    LeftOut(LeftOut),
    #[error(transparent)]
    Library(#[from] LibraryError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Reads preset files of OrcaSlicer or Bambu Studio that are given by path. Those in a tree of vendor profiles, whose `from` is
/// `system`, are resolved with the files around them, exactly as those programs do it.
///
// Orca: OrcaSlicer.cpp::CLI::run
pub fn load_files(libraries: &Libraries, paths: &[&Path]) -> Result<Files, FilesError> {
    let left_out = |path: &Path, why: Why| FilesError::LeftOut(LeftOut { file: path.to_owned(), why });
    let read = |path: &&Path| {
        let text = std::fs::read(path).map_err(|error| left_out(path, Why::Unreadable(error.to_string())))?;
        Raw::parse(path, &String::from_utf8_lossy(&text)).map_err(|why| left_out(path, why))
    };
    let all: Vec<Raw> = paths.iter().map(read).collect::<Result<_, _>>()?;
    let mut maker = Maker::new(libraries);
    let mut found: Vec<Option<FromFile>> = vec![None; all.len()];
    // What the others are used with, if a printer is among them.
    let mut places = Vec::new();
    for kind in ORDER {
        for (index, raw) in all.iter().enumerate().filter(|(_, raw)| raw.kind == kind) {
            let wish = Wish { places: &places, ..Wish::default() };
            let (made, notes) = maker.make(&all, index, wish).map_err(|why| left_out(&raw.file, why))?;
            let key = made.key().clone();
            let installed = match made {
                Made::Known(_, installed) => installed,
                Made::New(_) => Installed::default(),
            };
            let name = clean_name(&raw.name);
            found[index] = Some(FromFile { path: raw.file.clone(), kind, name, key, installed, notes });
        }
        maker.publish()?;
        let printer =
            found.iter().flatten().find(|one| one.kind == Kind::Printer).filter(|_| kind == Kind::Printer);
        if let Some(printer) = printer {
            let in_use = PrinterInUse { installed: printer.installed.clone(), ..printer.key.clone().into() };
            let failed = |error: rslicer_presets::ChainError| {
                left_out(&printer.path, Why::Unusable(error.to_string()))
            };
            places = maker.in_use(&in_use).map_err(failed)?;
        }
    }
    let home = maker.home().clone();
    let library = maker.finish()?;
    let mut presets: Vec<FromFile> = found.into_iter().flatten().collect();
    if let Some(library) = &library {
        for one in presets.iter_mut().filter(|one| one.key.library == home) {
            one.key.library = library.id().clone();
        }
    }
    let stated = presets.iter().zip(&all).filter_map(|(one, raw)| {
        let (kind, key, name) = (one.kind, one.key.clone(), one.name.clone());
        Some(Stated { kind, key, name, config: raw.of_vendor.clone()? })
    });
    let stated = stated.collect();
    Ok(Files { library, presets, stated })
}
