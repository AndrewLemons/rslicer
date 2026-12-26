//! Choosing, changing and keeping presets.

use rslicer_config::enums::{BedType, GcodeFlavor};
use rslicer_config::{ConfigEnum, EnumValue, Lookup, MAX_FILAMENTS, OptionId, color, keys};
use rslicer_device::HostKind;
use rslicer_presets::{
    Adapted, Choice, Conditions, CopyAs, Dependents, Export, Facts, Installed, Libraries, MyPrinter, Offers,
    OwnError, OwnLibrary, PresetKey, PrinterInUse, PrinterSection, Reference, Saved, Setup, Slot,
};

use super::*;
use crate::state::guide::dials::{self, Dial};
use crate::state::guide::quality::quality_name;
use crate::state::models::{BAMBU, Model, nozzles_in_words};
use crate::state::origins::{self, Origin};
use crate::state::prefs::{Damage, LastUsed, parse_key};
use crate::state::project::{first_color, gather_changes};
use crate::state::resolved::{filament_name, is_foreign};
use crate::state::units::layer_height;

/// Where versions before the libraries kept presets, in files of OrcaSlicer.
const OLD_PRESETS: &str = "presets";

#[derive(Default)]
pub(super) struct Cached {
    /// What the offers are for: printer and quality, the version of the libraries, and what came with the project.
    of: Option<(PrinterInUse, PresetKey, u64, Option<Arc<rslicer_presets::Library>>)>,
    offers: Arc<Offers>,
}

/// A preset for people: `Standard · 0.20 mm`, or `PLA Basic`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Named {
    /// Of a filament without its maker, for where there is little room. See [`Self::text`].
    pub name: String,
    /// Of filaments.
    pub brand: String,
    pub material: String,
    /// Of processes, in mm.
    pub layer_height: Option<f64>,
}

impl Named {
    pub fn text(&self) -> String {
        match self.layer_height {
            Some(height) => format!("{} · {}", self.name, layer_height(height)),
            None => filament_name(&self.brand, &self.name),
        }
    }
}

/// For which printers a new preset is listed.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Offered {
    /// The one in use.
    Printer,
    /// All of its model.
    #[default]
    Model,
    Anywhere,
}

/// Another nozzle in a printer. The words are those of presets.
#[derive(Clone, PartialEq, Debug)]
pub enum NozzleChange {
    /// In mm.
    Size(f64),
    Flow(String),
    Material(String),
}

/// `P1S · 0.4 mm`, without what the name says already.
pub fn printer_detail(printer: &MyPrinter) -> String {
    let Ok(details) = &printer.details else { return "Cannot be used now".into() };
    let nozzles = nozzles_in_words(&details.facts);
    let model =
        details.model.as_ref().map(|(_, name)| name).filter(|name| !printer.name.contains(name.as_str()));
    [model.cloned().unwrap_or_default(), nozzles]
        .into_iter()
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

/// One for all tools if they have the same.
fn once<T: PartialEq>(mut list: Vec<T>) -> Vec<T> {
    if list.iter().all(|one| *one == list[0]) {
        list.truncate(1);
    }
    list
}

/// Refers to a preset in a file of the user.
fn reference(key: PresetKey) -> Reference {
    if key.library == OwnLibrary::id() { key.id.into() } else { key.into() }
}

fn kind_is_offered(scope: Scope) -> bool {
    scope != Scope::Printer
}

/// What users call a kind of build plate.
pub fn plate_label(plate: BedType) -> &'static str {
    let choices = keys::BED_TYPE.id.def().choices.iter();
    choices.clone().find(|c| c.value == plate.name()).map_or(plate.name(), |c| c.label)
}

/// An empty project with what was used last.
pub(super) fn fresh(libraries: &Libraries, prefs: &Prefs) -> Document {
    match parse_key(&prefs.printer) {
        Some(printer) => begin_with(libraries, prefs, printer),
        None => Document::default(),
    }
}

/// An empty project for a printer, with what was last used with it. Without the printer, it has no presets.
fn begin_with(libraries: &Libraries, prefs: &Prefs, printer: PresetKey) -> Document {
    let mut document = Document::default();
    let used = prefs.last_used.get(&printer.to_string()).cloned().unwrap_or_default();
    let Ok(mut setup) = libraries.start(printer.clone().into()).inspect_err(|error| {
        tracing::warn!(%error, %printer, "the printer that was used last cannot be used");
    }) else {
        return document;
    };
    let known = |kind, text: &str| parse_key(text).filter(|key| libraries.find(kind, key).is_some());
    if let Some(process) = known(Kind::Process, &used.process) {
        setup.process = process.into();
    }
    let filaments = used.filaments.iter().take(MAX_FILAMENTS).enumerate();
    let filaments = filaments.map(|(slot, (filament, _))| match known(Kind::Filament, filament) {
        Some(filament) => filament.into(),
        None => setup.filaments[slot.min(setup.filaments.len() - 1)].clone(),
    });
    let filaments: Vec<Choice> = filaments.collect();
    if !filaments.is_empty() {
        setup.filaments = filaments;
    }
    // What was used may not be offered any more.
    let printer = setup.printer.clone();
    if let Err(error) = libraries.adapt(&mut setup, printer) {
        tracing::warn!(%error, "what was used last cannot be used");
    }
    if let Some(plate) = used.plate.as_deref().and_then(BedType::from_name) {
        setup.project.set(keys::BED_TYPE, plate);
    }
    let count = setup.filaments.len();
    document.set_setup(setup);
    let resolved = Resolved::new(&document, libraries);
    for slot in 0..count {
        let last =
            used.filaments.get(slot).map(|(_, color)| color.as_str()).filter(|color| !color.is_empty());
        let color = match last {
            Some(last) => color::parse_color(last),
            None => first_color(slot, resolved.part(Scope::Filament, slot)),
        };
        project::set_color(&mut document, slot, color);
    }
    document
}

/// The choice of a setup that belongs to a tab of the panel.
fn choice_mut(setup: &mut Setup, scope: Scope, slot: usize) -> Option<&mut Choice> {
    match scope {
        Scope::Print => Some(&mut setup.process),
        Scope::Filament => setup.filaments.get_mut(slot),
        Scope::Printer => None,
    }
}

/// Points everything that uses a preset to another one.
fn replace_key(setup: &mut Setup, kind: Kind, old: &PresetKey, new: &PresetKey) {
    match kind {
        Kind::Printer if setup.printer.preset == *old => setup.printer.preset = new.clone(),
        Kind::Process if setup.process.preset == *old => setup.process.preset = new.clone(),
        Kind::Filament => {
            let same = setup.filaments.iter_mut().filter(|filament| filament.preset == *old);
            same.for_each(|filament| filament.preset = new.clone());
        }
        _ => {}
    }
}

fn joined(names: &[String]) -> Option<String> {
    Some(match names {
        [] => return None,
        [one] => format!("“{one}”"),
        [one, two] => format!("“{one}” and “{two}”"),
        [one, two, rest @ ..] => format!("“{one}”, “{two}” and {} more", rest.len()),
    })
}

impl Workspace {
    // ---- Reading ----

    /// What the presets of the project come to, with their unsaved changes.
    pub fn presets(&self) -> &Arc<Resolved> {
        &self.resolved
    }

    /// The presets in use and their unsaved changes. `None` until the user has said which printer they have.
    pub fn setup(&self) -> Option<&Setup> {
        self.document().setup.as_deref()
    }

    /// What can be chosen now.
    pub fn offers(&mut self) -> Arc<Offers> {
        let Some(setup) = &self.document().setup else { return Arc::default() };
        let guest = &self.document().library;
        let is_same = self.offers.of.as_ref().is_some_and(|(printer, process, version, library)| {
            let is_same_guest = match (library, guest) {
                (Some(old), Some(new)) => Arc::ptr_eq(old, new),
                (old, new) => old.is_none() && new.is_none(),
            };
            *version == self.shelf.version()
                && is_same_guest
                && *process == setup.process.preset
                && *printer == setup.printer
        });
        if !is_same {
            let of =
                (setup.printer.clone(), setup.process.preset.clone(), self.shelf.version(), guest.clone());
            let favorites = self.shelf.favorites.as_ref();
            let offers = self
                .resolved
                .libraries
                .offers_for(&setup.printer, Some(&setup.process.preset), favorites)
                .inspect_err(|error| tracing::warn!(%error, "nothing can be offered for the printer"));
            let mut offers = offers.unwrap_or_default();
            let nozzle = self.number(Scope::Printer, 0, keys::NOZZLE_DIAMETER);
            for offer in offers.processes.iter_mut().filter(|offer| !offer.is_own) {
                offer.name = quality_name(&offer.name, offer.layer_height, nozzle);
            }
            self.offers = Cached { of: Some(of), offers: offers.into() };
        }
        self.offers.offers.clone()
    }

    /// The user has not said which printer they have.
    pub fn needs_printer(&self) -> bool {
        self.setup().is_none()
    }

    pub fn my_printers(&self) -> Vec<MyPrinter> {
        self.shelf.libraries.my_printers()
    }

    /// The printer in use, as its preset is. A printer that a file brought is replaced by what it builds on here.
    pub(super) fn trusted_printer(&self) -> Option<PresetKey> {
        let libraries = &self.resolved.libraries;
        let found = libraries.find(Kind::Printer, &self.setup()?.printer.preset)?;
        let mut line = libraries.ancestry(found).ok()?.into_iter();
        line.find(|one| !one.library.id().is_project() && !one.entry().is_abstract).map(|one| one.key())
    }

    /// What G-code calls the model of the printer in use: `Bambu Lab P1S`. Empty if nothing is known about it.
    pub fn printer_model(&self) -> String {
        let model = |key: PresetKey| {
            Some(self.model_of(&key).unwrap_or_else(|| self.resolved.name_of(Kind::Printer, &key)))
        };
        self.trusted_printer().and_then(model).unwrap_or_default()
    }

    /// What people call the model of the printer in use, without its maker: `P1S`.
    pub fn model_label(&self) -> String {
        self.maker_and_model().1
    }

    /// `Bambu Lab` and `P1S`. Empty if nothing is known about it.
    pub fn maker_and_model(&self) -> (String, String) {
        let libraries = &self.resolved.libraries;
        let found = self.key(Scope::Printer, 0).and_then(|key| libraries.find(Kind::Printer, key));
        let line = found.and_then(|found| libraries.ancestry(found).ok()).unwrap_or_default();
        let models = self.shelf.models();
        let model = line.iter().find_map(|one| models.get(&one.key()));
        model.map(|model| (model.maker.clone(), model.name.clone())).unwrap_or_default()
    }

    /// Everything that says what a setting is, what counts first.
    pub fn origins(&self, target: &Target, id: OptionId) -> Vec<Origin> {
        let mut origins = origins::origins(&self.resolved, id, target.scope(), target.slot(), self.nozzle);
        let document = self.document();
        // What objects say for themselves goes before all presets.
        let mut add = |what: &str, value: Option<&rslicer_config::Value>| {
            if let Some(value) = value {
                let value = catalogue::read(id.def(), value, Default::default());
                origins.insert(0, Origin { what: what.into(), when: String::new(), value, file: None });
            }
        };
        match target {
            Target::Objects(ids) => {
                let what = if ids.len() == 1 { "This object" } else { "These objects" };
                add(what, ids.first().and_then(|one| document.object(*one)?.settings.value(id)));
            }
            Target::Part(part) => {
                if let Some((object, part)) = document.part(*part) {
                    add("Its object", object.settings.value(id));
                    add("This part", part.settings.value(id));
                }
            }
            Target::Range(object, index) => {
                if let Some(object) = document.object(*object) {
                    add("The object", object.settings.value(id));
                    add(
                        "This height range",
                        object.height_ranges.get(*index).and_then(|one| one.settings.value(id)),
                    );
                }
            }
            _ => {}
        }
        origins
    }

    /// Where the file of a preset is, for those that are files on this computer.
    pub fn file_of(&self, kind: Kind, key: &PresetKey) -> Option<PathBuf> {
        let found = self.shelf.libraries.find(kind, key)?;
        Some(found.library.folder()?.join(found.library.file_name(found.entry())))
    }

    /// What G-code calls the model that a printer builds on.
    pub(super) fn model_of(&self, printer: &PresetKey) -> Option<String> {
        let libraries = &self.resolved.libraries;
        let line = libraries.ancestry(libraries.find(Kind::Printer, printer)?).ok()?;
        let models = self.shelf.models();
        line.iter().find_map(|one| models.get(&one.key())).map(|model| model.called.clone())
    }

    /// What the printer is and what it can have installed.
    pub fn printer_section(&self) -> Option<&PrinterSection> {
        Some(&self.resolved.composition.as_ref()?.section)
    }

    /// How the printer in use is most likely reached.
    pub fn usual_connection(&self) -> HostKind {
        let Some(composition) = &self.resolved.composition else { return HostKind::BambuLan };
        let hint = composition.section.host_type.as_deref().map(HostKind::from_profile);
        let is_klipper = || composition.config.get_or_default(keys::GCODE_FLAVOR) == GcodeFlavor::Klipper;
        match hint {
            // Orca has one word for OctoPrint and for Klipper with an imitation of it, whose own interface can do more.
            Some(Ok(HostKind::OctoPrint)) if is_klipper() => HostKind::Moonraker,
            Some(Ok(kind)) => kind,
            _ if composition.section.maker.as_deref() == Some(BAMBU) => HostKind::BambuLan,
            _ => HostKind::Moonraker,
        }
    }

    /// What is installed in each tool of the printer in use.
    pub fn installed(&self) -> Vec<Facts> {
        let facts = self.setup().map(|setup| self.resolved.libraries.facts_in_use(&setup.printer));
        facts.and_then(Result::ok).unwrap_or_default()
    }

    /// The names of the filaments of the project, by slot.
    pub fn filament_names(&self) -> Vec<String> {
        (0..self.document().filament_count()).map(|slot| self.resolved.filament_name(slot)).collect()
    }

    pub fn key(&self, scope: Scope, slot: usize) -> Option<&PresetKey> {
        let setup = self.setup()?;
        match scope {
            Scope::Print => Some(&setup.process.preset),
            Scope::Filament => setup.filaments.get(slot).map(|filament| &filament.preset),
            Scope::Printer => Some(&setup.printer.preset),
        }
    }

    pub fn preset_name(&self, scope: Scope, slot: usize) -> String {
        let Some(key) = self.key(scope, slot) else { return String::new() };
        let name = self.resolved.name_of(scope.kind(), key);
        if scope != Scope::Print || key.library == OwnLibrary::id() {
            return name;
        }
        let height = self.resolved.saved(scope, slot).and_then(|saved| saved.get(keys::LAYER_HEIGHT));
        quality_name(&name, height, self.number(Scope::Printer, 0, keys::NOZZLE_DIAMETER))
    }

    /// The name of a preset in its pieces.
    pub fn named(&self, scope: Scope, slot: usize) -> Named {
        let Some(part) = self.resolved.part(scope, slot) else {
            return Named { name: self.preset_name(scope, slot), ..Named::default() };
        };
        let name = self.preset_name(scope, slot);
        let first = |key| {
            part.settings.get(key).and_then(|list: rslicer_config::List<Arc<str>>| list.first().cloned())
        };
        match scope {
            Scope::Filament => {
                let is_own = part.preset.library == OwnLibrary::id();
                let found = self.resolved.libraries.find(Kind::Filament, &part.preset);
                Named {
                    name: found.map_or(name, |found| found.entry().name.to_string()),
                    // What users named themselves is called just that.
                    brand: first(keys::MATERIAL_VENDOR).filter(|_| !is_own).unwrap_or_default().to_string(),
                    material: first(keys::MATERIAL_TYPE).unwrap_or_default().to_string(),
                    layer_height: None,
                }
            }
            Scope::Print => {
                // Of the preset, also while the user prints with another one.
                let saved = self.presets().saved(scope, slot);
                let layer_height = saved.and_then(|saved| saved.get(keys::LAYER_HEIGHT));
                Named { name, layer_height, ..Named::default() }
            }
            Scope::Printer => Named { name, ..Named::default() },
        }
    }

    /// How many settings differ from the preset.
    pub fn change_count(&self, scope: Scope, slot: usize) -> usize {
        let target = match scope {
            Scope::Print => Target::Print,
            Scope::Filament => Target::Filament(slot),
            Scope::Printer => Target::Printer,
        };
        let setup = self.setup();
        setup.and_then(|setup| settings_list::edits(setup, &target)).map_or(0, DynamicConfig::len)
    }

    // ---- Choosing ----

    fn set_setup(&mut self, label: &str, setup: Setup) {
        self.edit(label, None, |document| document.set_setup(setup));
        self.remember();
    }

    /// Notes for the lists that a preset was chosen.
    fn used(&mut self, kind: Kind, key: &PresetKey) {
        if is_foreign(key) {
            return;
        }
        self.marks.push((kind, key.clone(), None));
        self.write_marks();
    }

    /// Shows a preset among the first, or not any more.
    pub fn mark_favorite(&mut self, kind: Kind, key: &PresetKey, is_marked: bool) {
        if self.shelf.favorites.is_none() {
            return self.fail("The list of favorites cannot be read, so it is left as it is.");
        }
        self.marks.push((kind, key.clone(), Some(is_marked)));
        self.write_marks();
    }

    /// Notes on a worker what was marked and used, because disks take milliseconds to keep it.
    fn write_marks(&mut self) {
        if self.marks.is_empty() || self.jobs.get(JobKey::Favorites).is_some() {
            return;
        }
        let marks = std::mem::take(&mut self.marks);
        let Some(mut favorites) = self.shelf.favorites.clone() else { return };
        let libraries = self.shelf.libraries.clone();
        self.jobs.start(JobKey::Favorites, "Noting favorites", move |_| {
            let mut failures = Vec::new();
            for (kind, key, is_marked) in marks {
                let result = match is_marked {
                    Some(is_marked) => favorites.mark(&libraries, kind, &key, is_marked),
                    None => favorites.used(&libraries, kind, &key),
                };
                match result {
                    Err(error) if is_marked.is_some() => failures.push(error.to_string()),
                    Err(error) => tracing::warn!(%error, "could not note what was used last"),
                    Ok(()) => {}
                }
            }
            Done::Marked(Box::new(favorites), failures)
        });
    }

    pub(super) fn marked(&mut self, favorites: Favorites, failures: Vec<String>) {
        self.shelf.favorites = Some(favorites);
        self.offers = Cached::default();
        failures.into_iter().for_each(|failure| self.fail(failure));
        self.write_marks();
    }

    pub fn choose_printer(&mut self, printer: &PresetKey) {
        let is_known = self.resolved.libraries.find(Kind::Printer, printer).is_some();
        if !is_known {
            return self.fail("This printer is not here any more.");
        }
        self.switch_printer("Change printer", printer.clone().into(), true);
    }

    /// Goes on with another printer, or another nozzle in it.
    fn switch_printer(&mut self, label: &str, printer: PrinterInUse, is_other: bool) -> bool {
        let was_empty = self.needs_printer();
        if is_other && (was_empty || self.document().objects.is_empty()) {
            // Nothing depends on the old presets, so what suits the printer best is better than what is most similar.
            let dropped: usize = self.setup().map_or(0, |setup| {
                let others = setup.filaments.iter().chain([&setup.process]);
                setup.printer.edits.len() + others.map(|choice| choice.edits.len()).sum::<usize>()
            });
            let new = begin_with(&self.resolved.libraries, &self.prefs, printer.preset);
            let Some(setup) = new.setup.as_deref().cloned() else {
                self.fail("This printer cannot be used, because presets that it builds on are not here.");
                return false;
            };
            self.set_setup(label, setup);
            if dropped > 0 {
                let text =
                    format!("Your {} for the old printer did not come along", counted(dropped, "change"));
                self.note(NoteKind::Info, text, Some(NoteAction::Undo));
            }
        } else {
            let Some(old) = self.setup().cloned() else { return false };
            let mut setup = old.clone();
            let adapted = match self.resolved.libraries.adapt(&mut setup, printer) {
                Ok(adapted) => adapted,
                Err(error) => {
                    self.fail(error.to_string());
                    return false;
                }
            };
            if is_other {
                // What was changed about one printer means nothing for another.
                setup.project.retain(|id, _| !id.is_in(Kind::Printer));
                self.drop_wrong_plate(&mut setup);
            }
            let left = if is_other { old.printer.edits.len() } else { 0 };
            self.set_setup(label, setup);
            self.tell_adapted(&adapted, left);
        }
        if is_other {
            self.prefer_printer();
            self.requests.push(Request::Frame(self.plate_bounds(self.plate)));
        }
        true
    }

    /// A build plate that the user picked stays if the printer takes it.
    fn drop_wrong_plate(&self, setup: &mut Setup) {
        let Some(plate) = setup.project.get(keys::BED_TYPE) else { return };
        let libraries = &self.resolved.libraries;
        let facts = libraries.facts(&setup.printer.preset, None).unwrap_or_default();
        let found = libraries.find(Kind::Printer, &setup.printer.preset);
        let section = found.and_then(|found| libraries.printer(found, &facts).ok()).unwrap_or_default();
        if !takes_plate(&section, plate) {
            setup.project.remove(keys::BED_TYPE);
        }
    }

    /// Says what became of the presets on another printer. `left` is how many changes of the old one stayed behind.
    fn tell_adapted(&mut self, adapted: &Adapted, left: usize) {
        let is_one = self.document().filament_count() < 2;
        let what: Vec<String> = adapted
            .replaced
            .iter()
            .map(|one| match one.slot {
                Slot::Filament(_) if is_one => "filament".to_owned(),
                Slot::Filament(i) => format!("filament {}", i + 1),
                _ => "quality".to_owned(),
            })
            .collect();
        if left > 0 {
            let text = format!("Your {} for the old printer did not come along", counted(left, "change"));
            self.note(NoteKind::Info, text, Some(NoteAction::Undo));
        } else if !what.is_empty() {
            let text = format!("Switched {} to match the printer", listed(&what));
            self.note(NoteKind::Info, text, Some(NoteAction::Undo));
        }
        let title =
            |id: OptionId| self.catalogue.find(id).map_or(id.name(), |setting| &setting.title).to_owned();
        let mut dropped: Vec<_> = adapted.dropped.iter().map(|one| title(one.id)).collect();
        dropped.sort();
        dropped.dedup();
        if let Some(what) = joined(&dropped) {
            let text = format!("Your change to {what} does not go with this, so it is left out");
            self.note(NoteKind::Info, text, Some(NoteAction::Undo));
        }
    }

    /// The build plates that go with the printer, and which one is in use. Empty for printers with a single one.
    // Orca: Plater.cpp::Sidebar::reset_bed_type_combox_choices
    pub fn build_plates(&self) -> (Vec<BedType>, BedType) {
        let current = self.build_plate();
        let Some(section) = self.printer_section() else { return (Vec::new(), current) };
        let is_bambu = section.maker.as_deref() == Some(BAMBU);
        if !is_bambu && !self.config().get_or_default(keys::CAPABILITIES_MULTIPLE_BED_TYPES) {
            return (Vec::new(), current);
        }
        let all = BedType::ALL.iter().copied();
        (all.filter(|plate| *plate != BedType::Default && takes_plate(section, *plate)).collect(), current)
    }

    /// The build plate that the open plate is printed on: its own, or that of the project.
    pub fn build_plate(&self) -> BedType {
        let own = self.document().plate(self.plate).and_then(|plate| plate.settings.get(keys::BED_TYPE));
        let own = own.filter(|bed| *bed != BedType::Default);
        own.unwrap_or_else(|| self.config().get_or_default(keys::BED_TYPE))
    }

    pub fn choose_build_plate(&mut self, bed: BedType) {
        let plate = self.plate;
        let usual = self.usual_plate();
        self.edit("Change build surface", None, |document| {
            match document.project_mut() {
                Some(project) if usual == Some(bed) => _ = project.remove(keys::BED_TYPE),
                Some(project) => project.set(keys::BED_TYPE, bed),
                None => {}
            }
            if document.plate(plate).is_some_and(|plate| plate.settings.contains(keys::BED_TYPE.id))
                && let Some(plate) = document.plates.get_mut(plate)
            {
                // Or it would win.
                plate.settings.remove(keys::BED_TYPE);
            }
        });
        self.remember();
    }

    /// The build plate that the printer comes with.
    fn usual_plate(&self) -> Option<BedType> {
        let mut setup = self.setup()?.clone();
        setup.project.remove(keys::BED_TYPE);
        self.resolved.libraries.compose(&setup).ok()?.config.get(keys::BED_TYPE)
    }

    pub fn choose_quality(&mut self, process: &PresetKey) {
        let Some(mut setup) = self.setup().cloned() else { return };
        setup.process.preset = process.clone();
        let printer = setup.printer.clone();
        // Some filaments are made for certain qualities only.
        let adapted = match self.resolved.libraries.adapt(&mut setup, printer) {
            Ok(adapted) => adapted,
            Err(error) => return self.fail(error.to_string()),
        };
        self.drop_empty_changes(&mut setup);
        let names = adapted.replaced.iter().filter_map(|one| match one.slot {
            Slot::Filament(_) => Some(self.resolved.name_of(Kind::Filament, &one.new)),
            _ => None,
        });
        let names: Vec<String> = names.collect();
        self.set_setup("Change quality", setup);
        self.used(Kind::Process, process);
        if !names.is_empty() {
            let text = format!("Switched to {}, which fits this quality", names.join(" and "));
            self.note(NoteKind::Info, text, Some(NoteAction::Undo));
        }
        self.kept(Scope::Print, 0);
    }

    pub fn choose_filament(&mut self, slot: usize, filament: &PresetKey) {
        let Some(mut setup) = self.setup().cloned() else { return };
        let Some(choice) = setup.filaments.get_mut(slot) else { return };
        choice.preset = filament.clone();
        self.drop_empty_changes(&mut setup);
        self.set_setup("Change filament", setup);
        self.used(Kind::Filament, filament);
        self.kept(Scope::Filament, slot);
    }

    /// Changes that a new preset has already are none.
    fn drop_empty_changes(&self, setup: &mut Setup) {
        let Ok(composition) = self.resolved.libraries.compose(setup) else { return };
        let drop = |choice: &mut Choice, part: &rslicer_presets::Part| {
            let Some(saved) = part.settings_of(&part.preset).filter(|_| !choice.edits.is_empty()) else {
                return;
            };
            choice.edits.retain(|id, _| match (part.settings.value(id), saved.value(id)) {
                (Some(new), Some(old)) => !new.is_close(old),
                _ => true,
            });
        };
        drop(&mut setup.process, &composition.process);
        setup.filaments.iter_mut().zip(&composition.filaments).for_each(|(choice, part)| drop(choice, part));
    }

    /// The user has just chosen the printer in use, also if the project comes from a file.
    fn prefer_printer(&mut self) {
        let Some(printer) = self.key(Scope::Printer, 0).filter(|key| !is_foreign(key)).cloned() else {
            return;
        };
        self.prefs.printer = printer.to_string();
        self.remember();
        self.used(Kind::Printer, &printer);
        if self.caution.is_on() {
            self.caution.mine = fresh(&self.shelf.libraries, &self.prefs).setup.as_deref().cloned();
        }
    }

    /// Keeps what is chosen as the start of the next project.
    pub(super) fn remember(&mut self) {
        let Some(setup) = self.setup() else { return };
        let printer = &setup.printer.preset;
        // The printer of a file is not one that the user chose.
        if is_foreign(printer) || self.caution.is_on() && printer.to_string() != self.prefs.printer {
            return;
        }
        let printer = printer.to_string();
        // Another project does not have the presets of this one.
        let known = |kind, key: &PresetKey| {
            let libraries = &self.resolved.libraries;
            let line = libraries
                .find(kind, key)
                .and_then(|found| libraries.ancestry(found).ok())
                .unwrap_or_default();
            let mut line = line.iter();
            let known = line.find(|one| !one.library.id().is_project() && !one.entry().is_abstract);
            known.map(|one| one.key().to_string()).unwrap_or_default()
        };
        let colors = self.document().project().get_or_default(keys::PROJECT_FILAMENT_COLORS);
        let filament = |(slot, choice): (usize, &Choice)| {
            let color = colors.get(slot).map(ToString::to_string).unwrap_or_default();
            (known(Kind::Filament, &choice.preset), color)
        };
        let used = LastUsed {
            process: known(Kind::Process, &setup.process.preset),
            filaments: setup.filaments.iter().enumerate().map(filament).collect(),
            plate: setup.project.get(keys::BED_TYPE).map(|plate| plate.name().to_owned()),
        };
        self.prefs.last_used.insert(printer.clone(), used);
        self.prefs.printer = printer;
    }

    /// Tells the user that their changes survived a change of preset, and offers to drop them.
    fn kept(&mut self, scope: Scope, slot: usize) {
        let count = self.change_count(scope, slot);
        if let Some(preset) = self.key(scope, slot).cloned().filter(|_| count > 0) {
            let text = format!("Kept your {}", counted(count, "changed setting"));
            self.note(NoteKind::Info, text, Some(NoteAction::DiscardChanges(scope, slot, preset)));
        }
    }

    // ---- Settings ----

    /// Changes a setting by its name, or reverts it.
    pub fn set_setting(&mut self, target: &Target, name: &str, value: Option<&str>, tag: Option<u64>) {
        let id = OptionId::from_name_in(target.scope().kind(), name).or_else(|| OptionId::from_name(name));
        match id {
            Some(id) => self.set_option(target, id, value, tag),
            None => tracing::warn!(name, "there is no such setting"),
        }
    }

    /// Changes a setting, or reverts it. Text that is no value of the setting is refused.
    pub fn set_option(&mut self, target: &Target, id: OptionId, value: Option<&str>, tag: Option<u64>) {
        let title = self.catalogue.find(id).map_or(id.name(), |s| s.title.as_str()).to_owned();
        let label = match value {
            Some(_) => format!("Change {}", lower_first(&title)),
            None => format!("Revert {}", lower_first(&title)),
        };
        let mut changed = Document::clone(self.document());
        if !settings_list::write(&mut changed, &self.resolved, target, id, value, self.nozzle) {
            return self.fail(format!(
                "“{}” is not a value for {}",
                value.unwrap_or(""),
                lower_first(&title)
            ));
        }
        self.edit(&label, tag, |document| *document = changed);
    }

    /// Makes a choice of a dial: all settings of its recipe, in one step.
    pub fn turn(&mut self, target: &Target, dial: Dial, choice: usize) {
        let mut changed = Document::clone(self.document());
        if !dials::turn(&mut changed, &self.resolved, target, dial, choice) {
            return self.fail(format!("{} cannot be changed for this printer.", dial.label()));
        }
        let label = format!("{}: {}", dial.label(), dial.choices()[choice.min(2)]);
        self.edit(&label, None, |document| *document = changed);
    }

    /// Puts all settings behind a dial back, in one step.
    pub fn reset_dial(&mut self, dial: Dial) {
        let target = self.print_target();
        let settings: Vec<OptionId> =
            dial.all_settings().iter().map(|i| self.catalogue.settings[*i].id).collect();
        self.reset_settings(&format!("Reset {}", dial.label().to_lowercase()), &target, &settings);
    }

    /// Takes back some of the changes of a target, in one step.
    pub fn reset_settings(&mut self, label: &str, target: &Target, settings: &[OptionId]) {
        let mut changed = Document::clone(self.document());
        for id in settings {
            settings_list::write(&mut changed, &self.resolved, target, *id, None, self.nozzle);
        }
        self.edit(label, None, |document| *document = changed);
    }

    /// Reverts everything the target changes.
    pub fn revert_all(&mut self, target: &Target) {
        self.revert_target("Revert settings", target);
        self.note(NoteKind::Info, "Settings reverted", Some(NoteAction::Undo));
    }

    pub(super) fn revert_target(&mut self, label: &str, target: &Target) {
        self.revert_targets(label, std::slice::from_ref(target));
    }

    /// In one step.
    pub(in crate::state) fn revert_targets(&mut self, label: &str, targets: &[Target]) {
        // What the panel does not list, such as the filament, is no setting to the user.
        let stays = |id: OptionId| catalogue::catalogue().find(id).is_none();
        let revert = |document: &mut Document, target: &Target| match target {
            Target::Objects(ids) => ids.iter().for_each(|id| {
                if let Some(object) = document.object_mut(*id) {
                    object.settings.retain(|id, _| stays(id));
                }
            }),
            Target::Part(id) => {
                if let Some(part) = document.part_mut(*id) {
                    part.settings.retain(|id, _| stays(id));
                }
            }
            Target::Range(id, index) => {
                let object = document.object_mut(*id);
                if let Some(range) = object.and_then(|o| o.height_ranges.get_mut(*index)) {
                    // What makes the range one.
                    range.settings.retain(|id, _| stays(id) || id == keys::LAYER_HEIGHT.id);
                }
            }
            Target::Print | Target::Printer | Target::Filament(_) => {
                let setup = document.setup.as_mut().map(|setup| setup.edit());
                if let Some(edits) = setup.and_then(|setup| settings_list::edits_mut(setup, target)) {
                    *edits = DynamicConfig::default();
                }
            }
        };
        self.edit(label, None, |document| targets.iter().for_each(|target| revert(document, target)));
    }

    // ---- Filaments ----

    pub fn add_filament(&mut self) {
        let Some(last) =
            self.setup().and_then(|setup| setup.filaments.last()).map(|last| last.preset.clone())
        else {
            return;
        };
        let count = self.document().filament_count();
        if count >= MAX_FILAMENTS {
            return self.fail(format!("A project can have up to {MAX_FILAMENTS} filaments."));
        }
        let color = first_color(count, None);
        self.edit("Add filament", None, |document| {
            document.add_choice(last, rslicer_model::Color::rgb(color[0], color[1], color[2]))
        });
        self.remember();
    }

    pub fn remove_filament(&mut self, slot: usize) {
        if self.document().filament_count() < 2 {
            return;
        }
        self.edit("Remove filament", None, |document| document.remove_filament(slot, None));
        self.remember();
        self.note(NoteKind::Info, format!("Removed filament {}", slot + 1), Some(NoteAction::Undo));
    }

    /// Uses these filaments instead of the ones in the project.
    pub(super) fn set_filaments(&mut self, filaments: &[(PresetKey, Option<[u8; 3]>)]) {
        let filaments = &filaments[..filaments.len().min(MAX_FILAMENTS)];
        self.edit("Take over filaments", None, |document| {
            while document.filament_count() > filaments.len().max(1) {
                document.remove_filament(document.filament_count() - 1, None);
            }
            for (slot, (preset, color)) in filaments.iter().enumerate() {
                if slot >= document.filament_count() {
                    let [r, g, b] = first_color(slot, None);
                    document.add_choice(preset.clone(), rslicer_model::Color::rgb(r, g, b));
                } else if let Some(setup) = &mut document.setup
                    && setup.filaments[slot].preset != *preset
                {
                    setup.edit().filaments[slot] = preset.clone().into();
                }
                if let Some(color) = color {
                    project::set_color(document, slot, *color);
                }
            }
        });
        self.remember();
    }

    pub fn set_color(&mut self, slot: usize, color: [u8; 3], tag: Option<u64>) {
        self.edit("Change color", tag, |document| project::set_color(document, slot, color));
        self.remember();
    }

    // ---- Keeping presets ----

    /// Whether the changes can go into the preset itself.
    pub fn can_save_preset(&self, scope: Scope, slot: usize) -> bool {
        self.change_count(scope, slot) > 0
            && self.key(scope, slot).is_some_and(|key| key.library == OwnLibrary::id())
    }

    /// Whether the user has a preset of this name.
    pub fn has_own_preset(&self, kind: Kind, name: &str) -> bool {
        let own = self.shelf.libraries.get(&OwnLibrary::id());
        own.is_some_and(|own| {
            own.of_kind(kind).iter().any(|entry| entry.name.eq_ignore_ascii_case(name.trim()))
        })
    }

    /// Where a new preset is offered.
    fn offered_for(&self, scope: Scope, slot: usize, offered: Offered) -> Option<Vec<Conditions>> {
        let libraries = &self.resolved.libraries;
        let printer = &self.setup()?.printer.preset;
        let part = self.resolved.part(scope, slot)?;
        // What the preset is good for besides its printer still holds, such as the nozzles that a layer height needs.
        let line = libraries.ancestry(libraries.find(scope.kind(), &part.preset)?).ok()?;
        let old = line.iter().find_map(|one| Some((one.library.id(), one.entry().offered_for.as_deref()?)));
        let old = old.and_then(|(home, tables)| {
            let facts = part.facts();
            let facts = facts
                .iter()
                .map(|facts| libraries.with_process(facts.clone(), &self.setup()?.process.preset).ok());
            let facts: Vec<Facts> = facts.flatten().collect();
            tables.iter().find(|table| facts.iter().any(|facts| table.hold(facts, home))).cloned()
        });
        let printer = match offered {
            Offered::Printer => vec![reference(printer.clone())],
            Offered::Model => {
                let printer = libraries.find(Kind::Printer, printer)?;
                let line = libraries.ancestry(printer).ok()?;
                // A printer that the user made from nothing is its own model.
                let is_own = |key: &PresetKey| key.library == OwnLibrary::id() || is_foreign(key);
                let model = line.iter().map(|one| one.key()).find(|key| !is_own(key));
                vec![reference(model.unwrap_or_else(|| printer.key()))]
            }
            Offered::Anywhere => Vec::new(),
        };
        let old = old.unwrap_or_default();
        Some(vec![Conditions { printer, tags: Vec::new(), process: Vec::new(), ..old }])
    }

    /// Stores the changes in the preset, or in a new one that follows the present one.
    pub fn save_preset(&mut self, scope: Scope, slot: usize, new: Option<(&str, Offered)>) {
        let offered = new
            .and_then(|(_, offered)| self.offered_for(scope, slot, offered))
            .filter(|_| kind_is_offered(scope));
        let (Some(setup), Some(part)) = (self.setup().cloned(), self.resolved.part(scope, slot)) else {
            return;
        };
        let (key, facts, kind) = (part.preset.clone(), part.facts(), scope.kind());
        let target = match scope {
            Scope::Print => Target::Print,
            Scope::Filament => Target::Filament(slot),
            Scope::Printer => Target::Printer,
        };
        let edits = settings_list::edits(&setup, &target).cloned().unwrap_or_default();
        // The preset may be one that only the project has.
        let copy = if is_foreign(&key) { CopyAs::Standalone } else { CopyAs::Linked };
        let guest = self.document().library.clone().filter(|_| is_foreign(&key));
        let result = self.shelf.change(|own, libraries| match new {
            Some((name, _)) => {
                guest.iter().for_each(|guest| _ = libraries.insert(guest.clone()));
                let saved = match &offered {
                    Some(offered) => {
                        own.save_as_for(libraries, kind, &key, name, copy, &edits, &facts, Some(offered))
                    }
                    None => own.save_as(libraries, kind, &key, name, copy, &edits, &facts),
                };
                guest.iter().for_each(|guest| _ = libraries.remove(guest.id()));
                saved
            }
            None => own.save(libraries, kind, &key, &edits, &facts),
        });
        let Some(saved) = self.told(result) else { return };
        let mut setup = setup;
        match choice_mut(&mut setup, scope, slot) {
            Some(choice) => *choice = saved.key.clone().into(),
            None => {
                setup.printer.preset = saved.key.clone();
                setup.printer.edits = DynamicConfig::default();
                // The size of the nozzle is saved with it.
                setup.printer.installed = Installed::default();
            }
        }
        self.set_setup("Save preset", setup);
        self.library_steps.insert(self.history.state(), vec![saved.change]);
        let name = self.resolved.name_of(kind, &saved.key);
        self.used(kind, &saved.key);
        self.note(NoteKind::Success, format!("Saved preset “{name}”"), Some(NoteAction::Undo));
    }

    /// Tells what went wrong, or which files were kept.
    fn told(&mut self, result: Result<Saved, String>) -> Option<Saved> {
        self.own_changes += 1;
        self.offers = Cached::default();
        match result {
            Ok(saved) => {
                for backup in &saved.backups {
                    let text = "The preset file had settings that are not known here, so the old one is kept";
                    self.note(NoteKind::Info, text, Some(NoteAction::Reveal(backup.clone())));
                }
                Some(saved)
            }
            Err(error) => {
                self.fail(error);
                None
            }
        }
    }

    /// Takes the user's presets along when a step is undone or redone that changed them. `state` is that after the step.
    pub(super) fn follow_step(&mut self, state: u64) {
        let Some(changes) = self.library_steps.remove(&state) else { return };
        self.own_changes += 1;
        self.offers = Cached::default();
        let back = self.shelf.change(|own, libraries| {
            changes.iter().rev().map(|change| own.undo(libraries, change)).collect::<Result<Vec<_>, _>>()
        });
        match back {
            Ok(back) => {
                self.library_steps.insert(state, back);
            }
            Err(error) => self.fail(format!("The stored preset stays as it is: {error}")),
        }
    }

    /// Changes one of the user's presets as a step that can be undone.
    fn change_own(
        &mut self,
        label: &str,
        change: impl FnOnce(&OwnLibrary, &mut Libraries) -> Result<Saved, OwnError>,
        follow: impl FnOnce(&Libraries, &mut Setup, &PresetKey),
    ) -> Option<Saved> {
        let result = self.shelf.change(change);
        let saved = self.told(result)?;
        let libraries = self.document().libraries(&self.shelf.libraries);
        self.edit(label, None, |document| {
            if let Some(setup) = &mut document.setup {
                follow(&libraries, setup.edit(), &saved.key);
            }
        });
        self.library_steps.insert(self.history.state(), vec![saved.change.clone()]);
        self.remember();
        Some(saved)
    }

    /// Deletes one of the user's presets. Where it is in use, what it builds on takes its place, with the values as they are.
    pub fn delete_preset(&mut self, kind: Kind, key: &PresetKey) {
        let name = self.resolved.name_of(kind, key);
        let libraries = self.resolved.libraries.clone();
        let line =
            libraries.find(kind, key).and_then(|found| libraries.ancestry(found).ok()).unwrap_or_default();
        let parent = line
            .get(1..)
            .unwrap_or_default()
            .iter()
            .find(|one| !one.entry().is_abstract)
            .map(|one| one.key());
        let resolved = self.resolved.clone();
        let done = self.change_own(
            "Delete preset",
            |own, libraries| own.delete(libraries, kind, key, Dependents::Keep),
            |libraries, setup, _| {
                let Some(parent) = &parent else { return };
                keep_values(setup, &resolved, kind, key, parent);
                replace_key(setup, kind, key, parent);
                let printer = setup.printer.clone();
                if let Err(error) = libraries.adapt(setup, printer) {
                    tracing::warn!(%error, "a project goes on with a deleted preset");
                }
            },
        );
        if done.is_some() {
            if self.prefs.printer == key.to_string() {
                self.prefs.printer = parent.map(|parent| parent.to_string()).unwrap_or_default();
            }
            self.prefs.last_used.remove(&key.to_string());
            self.note(NoteKind::Info, format!("Deleted “{name}”"), Some(NoteAction::Undo));
        }
    }

    pub fn rename_preset(&mut self, kind: Kind, key: &PresetKey, new: &str) {
        let new = new.trim();
        if !new.is_empty() && new != self.resolved.name_of(kind, key) {
            self.change_own("Rename preset", |own, all| own.rename(all, kind, key, new), |_, _, _| {});
        }
    }

    /// The same with a name that is free: `PLA Basic 2`.
    pub fn copy_preset(&mut self, kind: Kind, key: &PresetKey) -> Option<PresetKey> {
        let name = self.resolved.name_of(kind, key);
        let name = match self.has_own_preset(kind, &name) {
            true => (2..).map(|n| format!("{name} {n}")).find(|name| !self.has_own_preset(kind, name))?,
            false => name,
        };
        self.duplicate_preset(kind, key, &name)
    }

    /// Makes a copy of a preset that the user can change, and returns it.
    pub fn duplicate_preset(&mut self, kind: Kind, key: &PresetKey, name: &str) -> Option<PresetKey> {
        let change = |own: &OwnLibrary, all: &mut Libraries| own.duplicate(all, kind, key, name);
        let saved = self.change_own("Copy preset", change, |_, _, _| {})?;
        let name = self.resolved.name_of(kind, &saved.key);
        self.note(NoteKind::Success, format!("Made “{name}”"), Some(NoteAction::Undo));
        Some(saved.key)
    }

    /// Changes for which printers a preset is listed.
    pub fn offer_preset(&mut self, kind: Kind, key: &PresetKey, offered: Offered) {
        let scope = if kind == Kind::Process { Scope::Print } else { Scope::Filament };
        // The other conditions are those of the preset itself.
        let libraries = &self.resolved.libraries;
        let old = libraries.find(kind, key).and_then(|found| {
            let line = libraries.ancestry(found).ok()?;
            line.iter().find_map(|one| one.entry().offered_for.as_deref()?.first().cloned())
        });
        let Some(new) = self.offered_for(scope, 0, offered) else { return };
        let offers: Vec<Conditions> = new
            .into_iter()
            .map(|new| Conditions {
                printer: new.printer,
                tags: Vec::new(),
                ..old.clone().unwrap_or_default()
            })
            .collect();
        let change = |own: &OwnLibrary, all: &mut Libraries| own.offer_for(all, kind, key, Some(&offers));
        if self.change_own("Offer preset", change, |_, _, _| {}).is_some() {
            let name = self.resolved.name_of(kind, key);
            self.note(NoteKind::Success, format!("Changed where “{name}” is listed"), Some(NoteAction::Undo));
        }
    }

    /// Makes a preset independent of the one it is based on.
    pub fn detach_preset(&mut self, kind: Kind, key: &PresetKey) {
        let change = |own: &OwnLibrary, all: &mut Libraries| own.detach(all, kind, key, None);
        if self.change_own("Detach preset", change, |_, _, _| {}).is_some() {
            let name = self.resolved.name_of(kind, key);
            let text = format!("“{name}” no longer follows another preset");
            self.note(NoteKind::Success, text, Some(NoteAction::Undo));
        }
    }

    pub fn export_preset(&mut self, kind: Kind, key: &PresetKey, how: Export, path: &Path) {
        let text = rslicer_presets::export(&self.resolved.libraries, kind, key, how)
            .map_err(|error| error.to_string());
        let write = |text: String| {
            crate::state::disk::write_atomically(path, text.as_bytes()).map_err(|e| e.to_string())
        };
        match text.and_then(write) {
            Ok(()) => {
                let text = format!("Exported {}", file_name(path));
                self.note(NoteKind::Success, text, Some(NoteAction::Reveal(path.into())));
            }
            Err(error) => self.fail(error),
        }
    }

    /// Tells the user what the preferences lost, and where the old file is.
    pub fn report_damage(&mut self, damage: &Damage) {
        let mut lost = damage.lost.iter().take(4).map(String::as_str).collect::<Vec<_>>().join(", ");
        if damage.lost.len() > 4 {
            lost += " and more";
        }
        match &damage.backup {
            Ok(backup) => {
                let text = format!("Some preferences could not be read and were reset: {lost}. The old file is kept.");
                self.note(NoteKind::Error, text, Some(NoteAction::Reveal(backup.clone())));
            }
            Err(error) => self.fail(format!(
                "The preferences could not be read ({lost}) nor copied, so changes to them are not saved: {error}"
            )),
        }
    }

    /// Tells the user what is wrong with the libraries and with files in them. The files stay as they are.
    pub fn report_presets(&mut self) {
        match &self.shelf.problems[..] {
            [] => {}
            [one] => self.note(NoteKind::Error, sentence(one.clone()), None),
            many => {
                let text = format!("{} with your libraries of presets", counted(many.len(), "problem"));
                let sections = vec![("They are left out for now".into(), many.to_vec())];
                let details = Details { title: "Libraries of presets".into(), sections };
                self.note(NoteKind::Error, text, Some(NoteAction::Explain(details)));
            }
        }
        let own = self.shelf.libraries.get(&OwnLibrary::id());
        let damaged: Vec<String> =
            own.iter().flat_map(|own| own.problems()).map(|problem| sentence(problem.to_string())).collect();
        if !damaged.is_empty() {
            let text =
                format!("Could not read {} of yours, which stay on disk", counted(damaged.len(), "preset"));
            let sections = vec![(self.shelf.own_folder().display().to_string(), damaged)];
            let details = Details { title: "Presets that cannot be read".into(), sections };
            self.note(NoteKind::Error, text, Some(NoteAction::Explain(details)));
        }
    }

    /// Reads preset files that somebody sent: ours, or those of OrcaSlicer and Bambu Studio.
    pub fn import_presets(&mut self, path: &Path) {
        self.arrange_libraries(Task::Import { path: path.to_owned(), is_installation: false });
    }

    /// Files of others can bring presets that harm the printer. An installation is the user's own.
    fn warn_of_imported(&mut self, unusual: Vec<(String, Vec<String>)>, count: usize, from: &str) {
        if !unusual.is_empty() {
            let what = if count == 1 { "it".into() } else { counted(unusual.len(), "preset") };
            let text = format!("Check {what} from {from} before you print with it");
            let details = Details { title: "What is not usual".into(), sections: unusual };
            self.note(NoteKind::Error, text, Some(NoteAction::Explain(details)));
        }
    }

    /// Takes over the printers and presets of an Orca or Bambu Studio installation. Only on the user's request: the folder
    /// is theirs. Passwords of printers are not read.
    pub fn import_installation(&mut self, folder: &Path) {
        self.arrange_libraries(Task::Import { path: folder.to_owned(), is_installation: true });
    }

    fn tell_imported(&mut self, imported: Imported) {
        let is_shown = self.show_report(&imported);
        let Imported { from, single, count, left_out, notes, unusual, favorites } = imported;
        if let Some((kind, saved)) = single {
            let name = self.resolved.name_of(kind, &saved.key);
            self.edit("Import preset", None, |_| {});
            self.library_steps.insert(self.history.state(), vec![saved.change]);
            self.note(NoteKind::Success, format!("Imported “{name}”"), Some(NoteAction::Undo));
            if !is_shown {
                self.warn_of_imported(unusual, 1, &from);
            }
            return;
        }
        self.marks.extend(favorites.into_iter().map(|(kind, key)| (kind, key, Some(true))));
        self.write_marks();
        let text = format!("Imported {} from {from}", counted(count, "preset"));
        match (left_out.len(), notes.is_empty()) {
            // All of it is on show already.
            _ if is_shown => {}
            (0, true) => self.note(NoteKind::Success, text, None),
            (0, false) => {
                let details = Details { title: "What is not as it was".into(), sections: notes };
                self.note(NoteKind::Success, text, Some(NoteAction::Explain(details)));
            }
            (n, _) => {
                let mut sections = vec![("Left out".to_owned(), left_out)];
                sections.extend(notes);
                let details = Details { title: format!("Import from {from}"), sections };
                self.note(
                    NoteKind::Error,
                    format!("{text}, but not {n}"),
                    Some(NoteAction::Explain(details)),
                );
            }
        }
        if !is_shown {
            self.warn_of_imported(unusual, count, &from);
        }
        if self.needs_printer()
            && let Some(printer) = self.my_printers().first()
        {
            self.choose_printer(&printer.key);
            self.close_sheet();
        }
    }

    /// Presets that a version before the libraries kept in the data folder are offered once.
    pub fn offer_old_presets(&mut self) {
        let folder = self.shelf.data().join(OLD_PRESETS);
        if std::mem::replace(&mut self.prefs.asked_about_old_presets, true) || !folder.is_dir() {
            return;
        }
        let has_any = ["machine", "process", "filament"].iter().any(|kind| {
            let files = std::fs::read_dir(folder.join(kind)).into_iter().flatten().flatten();
            files.map(|file| file.path()).any(|file| file.extension().is_some_and(|ending| ending == "json"))
        });
        if has_any {
            let text = "Presets that you made with an earlier version can be taken over";
            self.note(NoteKind::Info, text, Some(NoteAction::TakeOver(folder)));
        }
    }

    // ---- The user's printers ----

    /// Notes down a printer that the user has, and uses it. Without a name it is called like the model.
    pub fn add_printer(
        &mut self,
        model: &PresetKey,
        name: Option<&str>,
        installed: &Installed,
    ) -> Option<PresetKey> {
        let change = |own: &OwnLibrary, all: &mut Libraries| own.add_printer(all, model, name, installed);
        let saved = self.change_own("Add printer", change, |_, _, _| {})?;
        self.choose_printer(&saved.key);
        Some(saved.key)
    }

    /// Goes on with one of the user's printers of a model, or adds one.
    pub(super) fn use_model(&mut self, model: &Model) {
        let mine = self.my_printers().into_iter().find(|mine| {
            let details = mine.details.as_ref().ok();
            details.and_then(|details| details.model.as_ref()).is_some_and(|(key, _)| *key == model.key)
        });
        match mine {
            Some(mine) => self.choose_printer(&mine.key),
            None => _ = self.add_printer(&model.key, None, &Installed::default()),
        }
    }

    /// Notes what is installed in the printer in use. The other presets follow.
    pub fn install(&mut self, installed: Installed) {
        let Some(printer) = self.setup().map(|setup| setup.printer.clone()) else { return };
        let is_own = printer.preset.library == OwnLibrary::id();
        let in_use = PrinterInUse { installed: installed.clone(), ..printer.clone() };
        // The offers follow what was in the printer, so this goes first.
        if !self.switch_printer("Change nozzle", in_use, false) || !is_own {
            return;
        }
        let result = self.shelf.change(|own, libraries| own.install(libraries, &printer.preset, &installed));
        if let Some(saved) = self.told(result) {
            self.history.amend(|document| {
                if let Some(setup) = &mut document.setup {
                    setup.edit().printer.installed = printer.installed;
                }
            });
            self.library_steps.insert(self.history.state(), vec![saved.change]);
            self.refresh();
            self.remember();
        }
    }

    /// What would be installed in the printer in use after a change of one nozzle. `None` if that does not exist.
    pub fn with_nozzle(&self, tool: usize, change: &NozzleChange) -> Option<Installed> {
        let printer = &self.setup()?.printer.preset;
        let libraries = &self.resolved.libraries;
        let now = self.installed();
        let mut sizes: Vec<f64> = now.iter().map(|facts| facts.nozzle.unwrap_or(0.4)).collect();
        let mut flows: Vec<String> = now.iter().filter_map(|facts| facts.nozzle_flow.clone()).collect();
        let mut materials = Vec::new();
        match change {
            // Of another size, it is made of what such nozzles usually are.
            NozzleChange::Size(size) => *sizes.get_mut(tool)? = *size,
            NozzleChange::Flow(flow) => flows.get_mut(tool)?.clone_from(flow),
            NozzleChange::Material(material) => {
                materials = now.iter().filter_map(|facts| facts.nozzle_material.clone()).collect();
                materials.resize(now.len(), material.clone());
                materials[tool].clone_from(material);
            }
        }
        let mut installed =
            Installed { nozzle: once(sizes), nozzle_flow: once(flows), nozzle_material: once(materials) };
        let found = libraries.find(Kind::Printer, printer)?;
        let fits = |installed: &Installed| {
            let facts = libraries.facts_with(printer, installed, Some(tool as u32 + 1)).ok()?;
            let section = libraries.printer(found, &facts).ok()?;
            rslicer_presets::can_install(&section, installed).ok()
        };
        if fits(&installed).is_none() {
            // Not every flow exists in every size.
            installed.nozzle_flow.clear();
            fits(&installed)?;
        }
        Some(installed)
    }

    /// Whether the printer in use is one of the user's, which can be named and remembers its nozzle.
    pub fn is_own_printer(&self) -> bool {
        self.key(Scope::Printer, 0).is_some_and(|key| key.library == OwnLibrary::id())
    }

    // ---- Libraries ----

    /// Does something about libraries on a worker, after what is going on there already.
    pub fn arrange_libraries(&mut self, task: Task) {
        self.tasks.push_back(task);
        self.next_task();
    }

    /// Looks for new versions of the libraries that may be updated without asking. Without a network nothing happens.
    pub fn look_for_updates(&mut self) {
        if self.shelf.list.iter().any(|one| one.is_enabled && one.is_automatic && one.source.is_some()) {
            self.arrange_libraries(Task::UpdateAll(true));
        }
    }

    /// What goes on about libraries, or will.
    pub fn library_task(&self) -> Option<&Task> {
        self.task.as_ref().or(self.tasks.front())
    }

    pub(super) fn next_task(&mut self) {
        if self.task.is_some() {
            return;
        }
        let Some(task) = self.tasks.pop_front() else { return };
        self.task = Some(task.clone());
        let (place, known, changes) = (self.shelf.place(), self.shelf.disk().clone(), self.own_changes);
        self.jobs.start(JobKey::Libraries, task.label(), move |_| {
            if matches!(task, Task::Look) && !Shelf::is_outdated(&place, &known) {
                return Done::Libraries(changes, Ok(Told::default()), None);
            }
            let (result, reading) = task.run(&place);
            Done::Libraries(changes, result.map_err(|error| error.to_string()), Some(Box::new(reading)))
        });
    }

    pub(super) fn libraries_done(
        &mut self,
        changes: u64,
        result: Result<Told, String>,
        reading: Option<Reading>,
    ) {
        self.task = None;
        let before: Vec<_> = self.shelf.reviews.iter().map(|review| review.pending.id.clone()).collect();
        if let Some(reading) = reading {
            self.shelf.take(reading);
            if changes != self.own_changes {
                self.shelf.look_at_own();
            }
            self.offers = Cached::default();
            self.refresh();
            self.show_new_review(&before);
        }
        match result {
            Ok(Told { text, reveal, failures, offline, imported }) => {
                self.say_offline(&offline);
                for failure in failures {
                    self.fail(failure);
                }
                if let Some(text) = text {
                    self.note(NoteKind::Success, text, reveal.map(NoteAction::Reveal));
                }
                if let Some(imported) = imported {
                    self.tell_imported(imported);
                }
            }
            Err(error) => self.fail(error),
        }
        self.next_task();
    }

    /// Has a worker look for mistakes in the user's files.
    pub(in crate::state) fn look_for_mistakes(
        &mut self,
        version: u64,
        look: fn(&Path, &Libraries) -> Vec<Mistake>,
    ) {
        if self.jobs.get(JobKey::Mistakes).is_none() {
            let (folder, libraries) = (self.shelf.own_folder(), self.shelf.libraries.clone());
            let label = "Looking through your presets";
            self.jobs
                .start(JobKey::Mistakes, label, move |_| Done::Mistakes(version, look(&folder, &libraries)));
        }
    }

    /// Something else may have changed the presets on disk while another program was in front.
    pub fn look_at_disk(&mut self) {
        if self.task.is_none() && self.tasks.is_empty() {
            self.arrange_libraries(Task::Look);
        }
    }

    /// Makes changes of the presets of what a project sets above all of them.
    pub(super) fn gathered(&self, document: &mut Document) {
        let resolved = Resolved::new(document, &self.shelf.libraries);
        if let (Some(setup), Some(composition)) = (&mut document.setup, &resolved.composition) {
            gather_changes(setup.edit(), composition);
        }
    }
}

/// Notes as changes what a preset says that is to be replaced by another.
fn keep_values(setup: &mut Setup, resolved: &Resolved, kind: Kind, old: &PresetKey, new: &PresetKey) {
    let Some(composition) = &resolved.composition else { return };
    let keep = |edits: &mut DynamicConfig, part: &rslicer_presets::Part| {
        let Some(base) = part.settings_of(new).filter(|_| part.preset == *old) else { return };
        *edits = DynamicConfig::default();
        for (id, value) in part.settings.iter() {
            if base.value(id).is_none_or(|base| !base.is_close(value)) {
                // Both are settings of the same kind, so they have the same type.
                _ = edits.set_value(id, value.clone());
            }
        }
    };
    match kind {
        Kind::Printer => keep(&mut setup.printer.edits, &composition.printer),
        Kind::Process => keep(&mut setup.process.edits, &composition.process),
        Kind::Filament => {
            let slots = setup.filaments.iter_mut().zip(&composition.filaments);
            slots.for_each(|(choice, part)| keep(&mut choice.edits, part));
        }
    }
}

fn takes_plate(section: &PrinterSection, plate: BedType) -> bool {
    let refused = section.unsupported_plates.as_deref().unwrap_or_default();
    !refused.iter().any(|other| *other == EnumValue::new(plate).name())
}
