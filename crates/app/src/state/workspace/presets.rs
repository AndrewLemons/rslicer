//! Choosing, changing and keeping presets.

use std::collections::BTreeSet;

use rslicer_config::MAX_FILAMENTS;
use rslicer_config::enums::BedType;
use rslicer_config::{ConfigEnum, Lookup, OptionId, keys};
use rslicer_presets::{
    BundleError, Enabled, Entry, Kind, Model, OrcaSettings, Origin, PackError, Preset, Replaced, SaveAs,
    Slot, StoreError, SystemPreset, Version,
};

use super::carrying::{Left, carry_over};
use super::*;
use crate::state::prefs::{Damage, LastUsed};

/// The name of that step.
pub(super) const SAVE: &str = "Save preset";

/// What a step of the project's history did to the user's presets, which are not part of the project. Saving one is not
/// among them: other projects use it too, so undoing that only takes this project off it.
pub(super) enum LibraryStep {
    Changed { before: Version, after: Version },
    Renamed { kind: Kind, old: String, new: String },
}

/// A preset to choose from a list.
#[derive(Clone, PartialEq, Debug)]
pub struct Offer {
    pub name: String,
    /// The name without what all in the list have in common.
    pub label: String,
    pub detail: String,
    /// Offers of a group are next to each other.
    pub group: String,
    /// The user made it, so it can be renamed and deleted.
    pub own: bool,
}

/// What goes with the printer.
#[derive(Default, PartialEq, Debug)]
pub struct Offers {
    pub printers: Vec<Offer>,
    pub processes: Vec<Offer>,
    pub filaments: Vec<Offer>,
}

#[derive(Default)]
pub(super) struct Cached {
    /// The printer and process the offers are for.
    of: Option<[Arc<Preset>; 2]>,
    offers: Arc<Offers>,
}

/// A preset could not be stored or read.
#[derive(Debug, thiserror::Error)]
pub enum PresetError {
    #[error(transparent)]
    Library(#[from] PackError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Bundle(#[from] BundleError),
    #[error("Could not read {}: {source}", path.display())]
    Read { path: PathBuf, source: std::io::Error },
    #[error("There is no preset called “{0}”")]
    Unknown(String),
}

fn usual_plate(presets: &rslicer_presets::Selection) -> Option<BedType> {
    let mut presets = presets.clone();
    presets.use_default_bed();
    presets.project.get(keys::CURR_BED_TYPE)
}

/// What users call a kind of build plate.
pub fn plate_label(plate: BedType) -> &'static str {
    let choices = keys::CURR_BED_TYPE.id.def().choices.iter();
    choices.clone().find(|c| c.value == plate.name()).map_or(plate.name(), |c| c.label)
}

/// An empty project with what was used last.
pub(super) fn fresh(catalog: &Catalog, prefs: &Prefs) -> Result<Project, EngineError> {
    let unreadable = |e: PackError| EngineError::Other(format!("The preset library is damaged: {e}"));
    let used = prefs.last_used.get(&prefs.printer).cloned().unwrap_or_default();
    let mut project = DynamicConfig::default();
    project.set(keys::FILAMENT_COLOUR, used.filaments.iter().map(|(_, c)| Arc::from(c.as_str())).collect());
    let plate = used.plate.as_deref().and_then(BedType::from_name);
    let on_plate = |mut project: Project| {
        project.presets.use_default_bed();
        if let Some(plate) = plate {
            project.presets.project.set(keys::CURR_BED_TYPE, plate);
        }
        project.sync();
        project
    };
    let last = rslicer_presets::LastUsed {
        printer: prefs.printer.clone(),
        process: used.process,
        filaments: used.filaments.into_iter().map(|(name, _)| name).collect(),
        project,
    };
    if !last.filaments.is_empty()
        && let Some(selection) = catalog.restore(&last).map_err(unreadable)?
    {
        return Ok(on_plate(Project::new(selection)));
    }
    let printer = match catalog.find(Kind::Printer, &last.printer) {
        Some(entry) => entry.preset().map_err(unreadable)?,
        None => Arc::new(Preset::default(Kind::Printer)),
    };
    let mut project = Project::new(catalog.start(printer).map_err(unreadable)?);
    let color = crate::state::project::first_color(0, &project.presets.filaments[0].preset);
    project.set_color(0, color);
    Ok(on_plate(project))
}

impl Offers {
    fn new(catalog: &Catalog, presets: &rslicer_presets::Selection) -> Self {
        let fit = catalog.fit(&presets.printer);
        let library = catalog.library();
        let vendor =
            presets.printer.preset.system(library).map_or(String::new(), |p| squeezed(p.vendor().name()));
        let group = |entry: &Entry, brand: &str| match entry.origin() {
            Origin::User => "Yours".to_owned(),
            Origin::Bundle(id) => id.to_string(),
            Origin::Project => "In this project".to_owned(),
            _ => brand.to_owned(),
        };
        let offer = |entry: Entry, label: &str, detail: String, brand: &str| Offer {
            name: entry.name().to_owned(),
            label: label.to_owned(),
            detail,
            group: group(&entry, brand),
            own: matches!(entry.origin(), Origin::User),
        };
        let mut printers: Vec<_> = catalog
            .presets(Kind::Printer)
            .into_iter()
            .map(|entry| {
                // What a file calls its printer says little.
                let foreign = matches!(entry.origin(), Origin::Project | Origin::File);
                let names = foreign.then(|| entry.preset().ok()).flatten();
                let (name, base) = match names {
                    Some(preset) => risks::names_of_printer(&preset),
                    None => (entry.name().to_owned(), None),
                };
                offer(entry, name.trim_end_matches(" nozzle"), base.unwrap_or_default(), "")
            })
            .collect();
        // The one in use is on the list even if the user took it off or it came with a project.
        let current = &presets.printer.preset;
        if current.origin != Origin::Default && !printers.iter().any(|p| *p.name == *current.name) {
            let (label, base) = risks::names_of_printer(current);
            let label = label.trim_end_matches(" nozzle").to_owned();
            let (name, group) = (current.name.to_string(), String::new());
            printers.push(Offer { name, label, detail: base.unwrap_or_default(), group, own: false });
        }
        let mut processes: Vec<_> = fit
            .processes()
            .into_iter()
            .map(|entry| offer(entry, entry.alias(), String::new(), "Built in"))
            .collect();
        let mut filaments: Vec<_> = fit
            .filaments(Some(&presets.process))
            .into_iter()
            .map(|entry| {
                let brand = match entry {
                    Entry::System(preset) => preset.brand(),
                    Entry::Own(_) => "",
                };
                offer(entry, entry.alias(), entry.material().to_string(), brand)
            })
            .collect();
        // The user's own first, then the maker of the printer, then generic ones, then all others.
        let rank = |offer: &Offer| match offer.group.as_str() {
            "Yours" => 0,
            "In this project" => 1,
            brand if !brand.is_empty() && vendor.starts_with(&squeezed(brand)) => 2,
            "Generic" => 3,
            _ => 4,
        };
        for list in [&mut printers, &mut processes, &mut filaments] {
            list.sort_by(|a, b| {
                (rank(a), &a.group).cmp(&(rank(b), &b.group)).then_with(|| natural(&a.label, &b.label))
            });
        }
        Self { printers, processes, filaments }
    }
}

/// A name of a maker without what its spellings differ in.
fn squeezed(name: &str) -> String {
    name.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Orders by name, but 0.4 before 0.16 only if it is less.
fn natural(a: &str, b: &str) -> std::cmp::Ordering {
    let number = |s: &str| {
        let end = s.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(s.len());
        s[..end].parse::<f64>().ok()
    };
    match (number(a), number(b)) {
        (Some(x), Some(y)) if x != y => x.total_cmp(&y),
        _ => a.cmp(b),
    }
}

impl Workspace {
    /// The presets that can be chosen now.
    pub fn offers(&mut self) -> Arc<Offers> {
        let presets = self.presets();
        let of = [&presets.printer, &presets.process].map(|choice| choice.preset.clone());
        let known = self
            .offers
            .of
            .as_ref()
            .is_some_and(|known| known.iter().zip(&of).all(|(a, b)| Arc::ptr_eq(a, b)));
        if !known {
            let offers = Arc::new(Offers::new(&self.catalog, presets));
            self.offers = Cached { of: Some(of), offers };
        }
        self.offers.offers.clone()
    }

    /// Every filament that fits, listed or not.
    pub fn all_filaments(&mut self) -> Vec<Offer> {
        let mut limited = self.catalog.enabled.take();
        if let Some(limited) = &limited {
            self.catalog.enabled = Some(Enabled { filaments: BTreeSet::new(), ..limited.clone() });
        }
        let filaments = Offers::new(&self.catalog, self.presets()).filaments;
        self.catalog.enabled = limited.take();
        filaments
    }

    /// The model name of the printer in use.
    pub fn printer_model(&self) -> String {
        risks::model_of(&self.presets().printer)
    }

    fn load_preset(&self, kind: Kind, name: &str) -> Result<Arc<Preset>, PresetError> {
        let entry = self.catalog.find(kind, name).ok_or_else(|| PresetError::Unknown(name.into()))?;
        Ok(entry.preset()?)
    }

    /// The user has not said which printer they have.
    pub fn needs_printer(&self) -> bool {
        self.presets().printer.preset.origin == Origin::Default
    }

    pub fn choose_printer(&mut self, name: &str) {
        if let Err(error) = self.switch_printer(name) {
            self.fail(error.to_string());
        }
    }

    fn switch_printer(&mut self, name: &str) -> Result<(), PresetError> {
        let printer = self.load_preset(Kind::Printer, name)?;
        let was_empty = self.needs_printer();
        let mut presets = self.presets().clone();
        let mut dropped = presets.printer.edits.len();
        let starts_anew = was_empty || self.document().objects.is_empty();
        if starts_anew {
            // Nothing depends on the old presets, so what suits the printer best is better than what is most similar.
            let prefs = Prefs { printer: name.into(), ..self.prefs.clone() };
            if let Ok(project) = fresh(&self.catalog, &prefs) {
                let others = presets.filaments.iter().chain([&presets.process]);
                dropped += others.map(|choice| choice.edits.len()).sum::<usize>();
                presets = project.presets;
            }
        }
        let had_usual_plate = presets.project.get(keys::CURR_BED_TYPE) == usual_plate(&presets);
        presets.set_printer(printer);
        // A plate that the user picked stays.
        if had_usual_plate && !starts_anew {
            presets.use_default_bed();
        }
        let replaced = self.catalog.adapt(&mut presets)?;
        let mut left = Vec::new();
        for Replaced { slot, old } in &replaced {
            left.extend(match slot {
                Slot::Process => carry_over(old, &mut presets.process),
                Slot::Filament(i) => carry_over(old, &mut presets.filaments[*i]),
            });
        }
        self.set_presets("Change printer", presets);
        self.prefer_printer();
        self.requests.push(Request::Frame(self.plate_bounds(self.plate)));
        let what: Vec<String> = replaced
            .iter()
            .map(|r| match r.slot {
                Slot::Process => "quality".to_owned(),
                Slot::Filament(i) if replaced.len() > 2 => format!("filament {}", i + 1),
                Slot::Filament(_) => "filament".to_owned(),
            })
            .collect();
        if dropped > 0 {
            let text = format!("Your {} for the old printer did not come along", counted(dropped, "change"));
            self.note(NoteKind::Info, text, Some(NoteAction::Undo));
        } else if !what.is_empty() && !was_empty && !self.document().objects.is_empty() {
            let text = format!("Switched {} to match the printer", what.join(" and "));
            self.note(NoteKind::Info, text, Some(NoteAction::Undo));
        }
        self.left_behind(&left);
        Ok(())
    }

    /// The build plates that go with the printer, and which one is in use. Empty for printers with a single one.
    // Orca: Plater.cpp::Sidebar::reset_bed_type_combox_choices
    pub fn build_plates(&self) -> (Vec<BedType>, BedType) {
        let printer = &self.presets().printer;
        let current = self.build_plate();
        let library = self.catalog.library();
        let system = printer.preset.system(library);
        let is_bambu = printer.get_or_default(keys::PRINTER_MODEL).starts_with("Bambu Lab");
        if !is_bambu && !printer.get_or_default(keys::SUPPORT_MULTI_BED_TYPES) {
            return (Vec::new(), current);
        }
        let refused = system.and_then(|p| p.model()?.field("not_support_bed_type")).unwrap_or_default();
        let fits = |bed: &BedType| {
            let label = plate_label(*bed);
            *bed != BedType::Default && !refused.split(';').any(|r| r == bed.name() || r == label)
        };
        ((0..).map_while(BedType::from_index).filter(fits).collect(), current)
    }

    /// The build plate that the open plate is printed on: its own, or that of the project.
    pub fn build_plate(&self) -> BedType {
        let own = self.document().plate(self.plate).and_then(|plate| plate.settings.get(keys::CURR_BED_TYPE));
        let own = own.filter(|bed| *bed != BedType::Default);
        own.unwrap_or_else(|| self.presets().project.get_or_default(keys::CURR_BED_TYPE))
    }

    pub fn choose_build_plate(&mut self, bed: BedType) {
        let plate = self.plate;
        self.edit_project("Change build plate", None, |project| {
            project.presets.project.set(keys::CURR_BED_TYPE, bed);
            if project
                .document
                .plate(plate)
                .is_some_and(|plate| plate.settings.contains(keys::CURR_BED_TYPE.id))
                && let Some(plate) = project.document.plates.get_mut(plate)
            {
                // Or it would win.
                plate.settings.remove(keys::CURR_BED_TYPE);
            }
            project.sync();
        });
        self.remember();
    }

    pub fn choose_quality(&mut self, name: &str) {
        let result = self.load_preset(Kind::Process, name).and_then(|preset| {
            let mut presets = self.presets().clone();
            let old = std::mem::replace(&mut presets.process, preset.into());
            let mut left = carry_over(&old, &mut presets.process);
            // Some filaments are made for certain qualities only.
            let replaced = self.catalog.adapt(&mut presets)?;
            for Replaced { slot, old } in &replaced {
                if let Slot::Filament(i) = slot {
                    left.extend(carry_over(old, &mut presets.filaments[*i]));
                }
            }
            self.set_presets("Change quality", presets);
            let name = |slot: &Slot| match slot {
                Slot::Filament(i) => Some(self.presets().filaments[*i].preset.name.to_string()),
                Slot::Process => None,
            };
            let names: Vec<_> = replaced.iter().filter_map(|r| name(&r.slot)).collect();
            if !names.is_empty() {
                let text = format!("Switched to {}, which fits this quality", names.join(" and "));
                self.note(NoteKind::Info, text, Some(NoteAction::Undo));
            }
            self.left_behind(&left);
            Ok(())
        });
        match result {
            Ok(()) => self.kept(Scope::Print, 0),
            Err(error) => self.fail(error.to_string()),
        }
    }

    pub fn choose_filament(&mut self, slot: usize, name: &str) {
        match self.load_preset(Kind::Filament, name) {
            Ok(preset) => {
                let Some(old) = self.presets().filaments.get(slot) else { return };
                let mut filament = preset.into();
                let left = carry_over(old, &mut filament);
                self.edit_project("Change filament", None, |project| project.choose_filament(slot, filament));
                self.remember();
                self.kept(Scope::Filament, slot);
                self.left_behind(&left);
            }
            Err(error) => self.fail(error.to_string()),
        }
    }

    fn set_presets(&mut self, label: &str, presets: rslicer_presets::Selection) {
        self.edit_project(label, None, |project| {
            project.presets = presets;
            project.sync();
        });
        self.remember();
    }

    /// The user has just chosen the printer in use, also if the project comes from a file.
    fn prefer_printer(&mut self) {
        if risks::is_foreign(&self.presets().printer.preset) {
            return;
        }
        self.prefs.printer = self.presets().printer.preset.name.to_string();
        self.remember();
        if self.caution.is_on()
            && let Ok(project) = self.without_foreign(fresh)
        {
            self.caution.mine = Some(project.presets);
        }
    }

    /// Keeps what is chosen as the start of the next project.
    pub(super) fn remember(&mut self) {
        let presets = self.presets();
        if presets.printer.preset.origin == Origin::Default
            || risks::is_foreign(&presets.printer.preset)
            // The printer of a file is not one that the user chose.
            || self.caution.is_on() && *presets.printer.preset.name != *self.prefs.printer
        {
            return;
        }
        let colors = presets.project.get_or_default(keys::FILAMENT_COLOUR);
        // Another project does not have the presets of this one, or has others of the same name.
        let known = |choice: &Choice| {
            risks::trusted_parent(&choice.preset).map(|preset| preset.name.to_string()).unwrap_or_default()
        };
        let filament = |(i, choice): (usize, &Choice)| {
            (known(choice), colors.get(i).map(|c| c.to_string()).unwrap_or_default())
        };
        let printer = presets.printer.preset.name.to_string();
        let used = LastUsed {
            process: known(&presets.process),
            filaments: presets.filaments.iter().enumerate().map(filament).collect(),
            plate: Some(presets.project.get_or_default(keys::CURR_BED_TYPE))
                .filter(|plate| Some(*plate) != usual_plate(presets))
                .map(|plate| plate.name().to_owned()),
        };
        self.prefs.last_used.insert(printer.clone(), used);
        self.prefs.printer = printer;
    }

    /// Says which changes did not fit the new preset, or will not come along to the one after it.
    fn left_behind(&mut self, left: &[(OptionId, Left)]) {
        for reason in [Left::AlreadySo, Left::NoNozzle] {
            let ids = left.iter().filter(|(_, why)| *why == reason).map(|(id, _)| *id);
            let mut names: Vec<&str> =
                ids.map(|id| self.catalogue.find(id).map_or(id.def().key, |s| s.label)).collect();
            names.sort_unstable();
            names.dedup();
            let what = match &names[..] {
                [] => continue,
                [one] => format!("“{one}”"),
                [one, two] => format!("“{one}” and “{two}”"),
                [one, two, rest @ ..] => format!("“{one}”, “{two}” and {} more", rest.len()),
            };
            let text = match reason {
                Left::NoNozzle => {
                    format!(
                        "Your change to {what} was for a nozzle that the new preset does not have values for"
                    )
                }
                Left::AlreadySo => format!(
                    "The new preset already has your value of {what} for one of the nozzles. If you change presets \
                     again, check it there"
                ),
            };
            self.note(NoteKind::Info, text, Some(NoteAction::Undo));
        }
    }

    /// Tells the user that their changes survived a change of preset, and offers to drop them.
    fn kept(&mut self, scope: Scope, slot: usize) {
        let presets = self.presets();
        let choice = if scope == Scope::Print { &presets.process } else { &presets.filaments[slot] };
        let (count, preset) = (choice.edits.len(), choice.preset.name.to_string());
        if count > 0 {
            let text = format!("Kept your {}", counted(count, "changed setting"));
            self.note(NoteKind::Info, text, Some(NoteAction::DiscardChanges(scope, slot, preset)));
        }
    }

    // ---- Settings ----

    /// Changes a setting, or reverts it. Text that is no value of the setting is refused.
    pub fn set_setting(&mut self, target: &Target, key: &str, value: Option<&str>, tag: Option<u64>) {
        let Some(id) = OptionId::from_key(key) else { return };
        let title = self.catalogue.find(id).map_or(key, |s| s.title.as_str()).to_owned();
        let label = match value {
            Some(_) => format!("Change {}", lower_first(&title)),
            None => format!("Revert {}", lower_first(&title)),
        };
        let mut changed = Project::clone(self.project());
        if !settings_list::write(&mut changed, target, id, value, self.variant) {
            return self.fail(format!(
                "“{}” is not a value for {}",
                value.unwrap_or(""),
                lower_first(&title)
            ));
        }
        self.edit_project(&label, tag, |project| {
            *project = changed;
            project.sync();
        });
    }

    /// Reverts everything the target changes.
    pub fn revert_all(&mut self, target: &Target) {
        self.revert_target("Revert settings", target);
        self.note(NoteKind::Info, "Settings reverted", Some(NoteAction::Undo));
    }

    pub(super) fn revert_target(&mut self, label: &str, target: &Target) {
        let listed = |id: OptionId| catalogue::catalogue().find(id).is_none();
        self.edit_project(label, None, |project| {
            let presets = &mut project.presets;
            match target {
                // What the panel does not list, such as the filament, is no setting to the user.
                Target::Objects(ids) => ids.iter().for_each(|id| {
                    if let Some(object) = project.document.object_mut(*id) {
                        object.settings.retain(|id, _| listed(id));
                    }
                }),
                Target::Part(id) => {
                    if let Some(part) = project.document.part_mut(*id) {
                        part.settings.retain(|id, _| listed(id));
                    }
                }
                Target::Range(id, index) => {
                    let object = project.document.object_mut(*id);
                    if let Some(range) = object.and_then(|o| o.height_ranges.get_mut(*index)) {
                        // What makes the range one.
                        range.settings.retain(|id, _| listed(id) || id == keys::LAYER_HEIGHT.id);
                    }
                }
                Target::Print => presets.process.edits = DynamicConfig::default(),
                Target::Printer => presets.printer.edits = DynamicConfig::default(),
                Target::Filament(slot) => {
                    if let Some(filament) = presets.filaments.get_mut(*slot) {
                        filament.edits = DynamicConfig::default();
                    }
                }
            }
            project.sync();
        });
    }

    // ---- Filaments ----

    pub fn add_filament(&mut self) {
        let Some(last) = self.presets().filaments.last().map(|f| f.preset.clone()) else { return };
        if self.presets().filaments.len() >= MAX_FILAMENTS {
            return self.fail(format!("A project can have up to {MAX_FILAMENTS} filaments."));
        }
        self.edit_project("Add filament", None, |project| project.add_filament(last.into()));
        self.remember();
    }

    pub fn remove_filament(&mut self, slot: usize) {
        if self.presets().filaments.len() < 2 {
            return;
        }
        self.edit_project("Remove filament", None, |project| project.remove_filament(slot));
        self.remember();
        self.note(NoteKind::Info, format!("Removed filament {}", slot + 1), Some(NoteAction::Undo));
    }

    /// Uses these filaments instead of the ones in the project: names of presets, and colours.
    pub(super) fn set_filaments(&mut self, filaments: &[(String, Option<[u8; 3]>)]) {
        let filaments = &filaments[..filaments.len().min(MAX_FILAMENTS)];
        let mut presets = Vec::with_capacity(filaments.len());
        for (name, _) in filaments {
            match self.load_preset(Kind::Filament, name) {
                Ok(preset) => presets.push(preset),
                Err(error) => return self.fail(error.to_string()),
            }
        }
        self.edit_project("Take over filaments", None, |project| {
            while project.presets.filaments.len() > presets.len().max(1) {
                project.remove_filament(project.presets.filaments.len() - 1);
            }
            for (slot, (preset, (_, color))) in presets.into_iter().zip(filaments).enumerate() {
                match project.presets.filaments.get_mut(slot) {
                    Some(filament) if filament.preset.name == preset.name => {}
                    Some(filament) => *filament = preset.into(),
                    None => project.add_filament(preset.into()),
                }
                if let Some(color) = color {
                    project.set_color(slot, *color);
                }
            }
            project.sync();
        });
        self.remember();
    }

    pub fn set_color(&mut self, slot: usize, color: [u8; 3], tag: Option<u64>) {
        self.edit_project("Change colour", tag, |project| project.set_color(slot, color));
        self.remember();
    }

    // ---- Keeping presets ----

    fn choice(&self, scope: Scope, slot: usize) -> Option<&Choice> {
        let presets = self.presets();
        match scope {
            Scope::Print => Some(&presets.process),
            Scope::Filament => presets.filaments.get(slot),
            Scope::Printer => Some(&presets.printer),
        }
    }

    pub fn preset_name(&self, scope: Scope, slot: usize) -> String {
        self.choice(scope, slot).map(|c| c.preset.name.to_string()).unwrap_or_default()
    }

    /// Whether the changes can go into the preset itself.
    pub fn can_save_preset(&self, scope: Scope, slot: usize) -> bool {
        self.choice(scope, slot).is_some_and(|c| c.is_modified() && self.catalog.can_save(&c.preset))
    }

    /// Whether the user has a preset of this name, which saving under it would replace.
    pub fn has_own_preset(&self, scope: Scope, name: &str) -> bool {
        self.catalog
            .own(scope.kind())
            .any(|p| *p.preset.name == *name.trim() && p.preset.origin == Origin::User)
    }

    /// Stores the changes in the preset, or with a name in a new one.
    pub fn save_preset(&mut self, scope: Scope, slot: usize, name: Option<&str>) {
        let Some(choice) = self.choice(scope, slot).cloned() else { return };
        let result = match name.map(str::trim) {
            Some(name) => {
                let replace = self.has_own_preset(scope, name);
                self.catalog.save_as(&choice, SaveAs { name, in_project: false, detach: false, replace })
            }
            None => self.catalog.save(&choice),
        };
        let saved = match result {
            Ok(saved) => saved,
            Err(error) => return self.fail(error.to_string()),
        };
        let name = saved.preset.name.clone();
        let mut presets = self.presets().clone();
        match scope {
            Scope::Print => presets.process = saved,
            Scope::Printer => presets.printer = saved,
            Scope::Filament => presets.filaments[slot] = saved,
        }
        self.catalog_changed(&mut presets);
        self.set_presets(SAVE, presets);
        self.note(NoteKind::Success, format!("Saved preset “{name}”"), None);
    }

    /// Lets undo bring back a preset as it was before the last step.
    fn note_versions(&mut self, kind: Kind, name: &str, before: Version) {
        if let Ok(after) = self.catalog.version(kind, name) {
            self.library_steps.insert(self.history.state(), LibraryStep::Changed { before, after });
        }
    }

    /// Takes the user's presets along when a step is undone or redone that changed them. `state` is that after the step.
    pub(super) fn follow_step(&mut self, state: u64, is_undone: bool) {
        let Some(step) = self.library_steps.get(&state) else { return };
        let result = match (step, is_undone) {
            (LibraryStep::Changed { before, after }, true) => self.catalog.switch(after, before),
            (LibraryStep::Changed { before, after }, false) => self.catalog.switch(before, after),
            (LibraryStep::Renamed { kind, old, new }, true) => self.catalog.rename(*kind, new, old).map(drop),
            (LibraryStep::Renamed { kind, old, new }, false) => {
                self.catalog.rename(*kind, old, new).map(drop)
            }
        };
        self.offers = Cached::default();
        self.report_backups();
        if let Err(error) = result {
            self.fail(format!("The stored preset stays as it is: {error}"));
        }
    }

    /// Presets can have been saved since the project was as it is now after a step back or forth. All settings stay as they
    /// were at that time, as changes to the presets of today.
    pub(super) fn meet_presets(&mut self) {
        let mut presets = self.presets().clone();
        let mut is_outdated = false;
        let choices = [&mut presets.printer, &mut presets.process].into_iter().chain(&mut presets.filaments);
        for choice in choices.filter(|choice| choice.preset.origin == Origin::User) {
            let own = self.catalog.own(choice.preset.kind).find(|own| own.preset.name == choice.preset.name);
            let Some(now) = own.map(|own| &own.preset).filter(|now| !Arc::ptr_eq(now, &choice.preset)) else {
                continue;
            };
            is_outdated = true;
            let then = std::mem::replace(choice, Choice::from(now.clone()));
            let all = Choice { edits: then.config(), ..Choice::from(now.clone()) };
            for change in all.unsaved_changes() {
                // Both are versions of the same preset, so they have the same options.
                _ = choice.set(change.id, change.value);
            }
        }
        if is_outdated {
            self.history.amend(|project| {
                project.presets = presets;
                project.sync();
            });
            self.offers = Cached::default();
        }
    }

    fn catalog_changed(&mut self, presets: &mut rslicer_presets::Selection) {
        self.catalog.refresh(presets);
        self.offers = Cached::default();
    }

    /// Applies a change to the stored presets, and what follows to the project.
    fn change_catalog<R>(
        &mut self,
        label: &str,
        change: impl FnOnce(&mut Catalog) -> Result<R, StoreError>,
    ) -> Option<R> {
        let result = change(&mut self.catalog);
        self.report_backups();
        match result {
            Ok(result) => {
                let mut presets = self.presets().clone();
                self.catalog_changed(&mut presets);
                self.set_presets(label, presets);
                Some(result)
            }
            Err(error) => {
                self.fail(error.to_string());
                None
            }
        }
    }

    pub fn delete_preset(&mut self, scope: Scope, name: &str) {
        let before = match self.catalog.version(scope.kind(), name) {
            Ok(before) => before,
            Err(error) => return self.fail(error.to_string()),
        };
        if self.change_catalog("Delete preset", |c| c.delete(scope.kind(), name)).is_some() {
            self.note_versions(scope.kind(), name, before);
            self.note(NoteKind::Info, format!("Deleted preset “{name}”"), Some(NoteAction::Undo));
        }
    }

    pub fn rename_preset(&mut self, scope: Scope, old: &str, new: &str) {
        let new = new.trim();
        if !new.is_empty() && new != old {
            if self.change_catalog("Rename preset", |c| c.rename(scope.kind(), old, new)).is_none() {
                return;
            }
            let step = LibraryStep::Renamed { kind: scope.kind(), old: old.into(), new: new.into() };
            self.library_steps.insert(self.history.state(), step);
            let Ok(renamed) = self.load_preset(scope.kind(), new) else { return };
            self.history.amend(|project| {
                let presets = &mut project.presets;
                let used = match scope {
                    Scope::Print => std::slice::from_mut(&mut presets.process),
                    Scope::Printer => std::slice::from_mut(&mut presets.printer),
                    Scope::Filament => presets.filaments.as_mut_slice(),
                };
                for choice in used.iter_mut().filter(|c| *c.preset.name == *old) {
                    choice.preset = renamed.clone();
                }
                project.sync();
            });
            self.refresh();
            self.offers = Cached::default();
            self.remember();
        }
    }

    /// Makes a preset independent of the one it is based on.
    pub fn detach_preset(&mut self, scope: Scope, name: &str) {
        let before = self.catalog.version(scope.kind(), name);
        if self.change_catalog("Detach preset", |c| c.detach(scope.kind(), name)).is_some() {
            if let Ok(before) = before {
                self.note_versions(scope.kind(), name, before);
            }
            self.note(NoteKind::Success, format!("“{name}” no longer follows another preset"), None);
        }
    }

    pub fn export_preset(&mut self, scope: Scope, slot: usize, path: &Path) {
        let Some(choice) = self.choice(scope, slot) else { return };
        let text = self.catalog.export(&choice.preset);
        match rslicer_presets::write_atomically(path, text.as_bytes()) {
            Ok(()) => {
                let text = format!("Exported {}", file_name(path));
                self.note(NoteKind::Success, text, Some(NoteAction::Reveal(path.into())));
            }
            Err(error) => self.fail(format!("Could not write {error}")),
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

    /// Tells the user which of their presets could not be read. The files stay as they are.
    pub fn report_presets(&mut self, warnings: &[rslicer_presets::Warning]) {
        for warning in warnings {
            tracing::warn!(file = %warning.file.display(), issue = %warning.issue, "a preset is damaged");
        }
        let name = |w: &rslicer_presets::Warning| {
            w.file.file_stem().unwrap_or_default().to_string_lossy().into_owned()
        };
        let (partly, left_out): (Vec<_>, Vec<_>) =
            warnings.iter().partition(|w| matches!(w.issue, rslicer_presets::Issue::Settings(_)));
        if let Some(first) = left_out.first() {
            let names = left_out.iter().map(|w| name(w)).collect::<Vec<_>>().join(", ");
            let text =
                format!("Could not read {}, which stay on disk: {names}", counted(left_out.len(), "preset"));
            self.note(NoteKind::Error, text, Some(NoteAction::Reveal(first.file.clone())));
        }
        if let Some(first) = partly.first() {
            let names = partly.iter().map(|w| name(w)).collect::<Vec<_>>().join(", ");
            let text = format!("Some settings are not known here and are left out, in: {names}");
            self.note(NoteKind::Info, text, Some(NoteAction::Reveal(first.file.clone())));
        }
    }

    /// Tells the user about copies made of preset files that were replaced without being understood completely.
    fn report_backups(&mut self) {
        for backup in self.catalog.take_backups() {
            let text = "The preset file had settings that are not known here, so the old one is kept";
            self.note(NoteKind::Info, text, Some(NoteAction::Reveal(backup)));
        }
    }

    /// Reads a preset file or a bundle. Presets the user has under the same name stay.
    pub fn import_presets(&mut self, path: &Path) {
        match self.catalog.import(path, |_, _| false) {
            Ok(imported) => {
                let from = file_name(path);
                self.imported(&imported, &from);
                self.warn_of_imported(&imported, &from);
            }
            Err(error) => self.fail(error.to_string()),
        }
    }

    /// Files of others can bring presets that harm the printer. An installation is the user's own.
    fn warn_of_imported(&mut self, imported: &rslicer_presets::Imported, from: &str) {
        let unusual = super::risks::of_import(imported);
        if !unusual.is_empty() {
            let text =
                format!("Check {} from {from} before you print with it", counted(unusual.len(), "preset"));
            let details = Details { title: "What is not usual".into(), sections: unusual };
            self.note(NoteKind::Error, text, Some(NoteAction::Explain(details)));
        }
    }

    fn imported(&mut self, imported: &rslicer_presets::Imported, from: &str) {
        for warning in &imported.warnings {
            tracing::warn!(file = %warning.file.display(), issue = %warning.issue, "importing presets");
        }
        let mut presets = self.presets().clone();
        self.catalog_changed(&mut presets);
        let count = counted(imported.presets.len(), "preset");
        match imported.warnings.len() {
            0 => self.note(NoteKind::Success, format!("Imported {count} from {from}"), None),
            left => {
                let first = &imported.warnings[0];
                let text = format!(
                    "Imported {count} from {from}, but not {left}. {}: {}",
                    file_name(&first.file),
                    first.issue
                );
                self.note(NoteKind::Error, text, None);
            }
        }
    }

    /// Takes over the printers and presets of an Orca or Bambu Studio installation. Only on the user's request: the folder
    /// is theirs. Passwords of printers are not read.
    pub fn import_installation(&mut self, folder: &Path) {
        let read = |source| PresetError::Read { path: folder.into(), source };
        let result = OrcaSettings::read(folder)
            .map_err(read)
            .and_then(|settings| Ok((settings, self.catalog.import_installation(folder)?)));
        let (settings, imported) = match result {
            Ok(found) => found,
            Err(error) => return self.fail(error.to_string()),
        };
        let mut enabled = self.prefs.enabled();
        enabled.printers.extend(settings.enabled.printers);
        // No choice of filaments means all of them.
        if !enabled.filaments.is_empty() || self.prefs.printer.is_empty() {
            enabled.filaments.extend(settings.enabled.filaments);
        }
        self.prefs.set_enabled(&enabled);
        self.catalog.enabled = Some(enabled);
        for last in settings.last_used {
            let colors = last.project.get_or_default(keys::FILAMENT_COLOUR);
            let color = |i: usize| colors.get(i).map(|c| c.to_string()).unwrap_or_default();
            let filaments = last.filaments.into_iter().enumerate().map(|(i, name)| (name, color(i)));
            let plate = last.project.get(keys::CURR_BED_TYPE).map(|plate| plate.name().to_owned());
            let used = LastUsed { process: last.process, filaments: filaments.collect(), plate };
            self.prefs.last_used.entry(last.printer).or_insert(used);
        }
        self.imported(&imported, &file_name(folder));
        if self.needs_printer() && self.catalog.find(Kind::Printer, &settings.printer).is_some() {
            self.choose_printer(&settings.printer);
        }
    }

    // ---- The user's printers ----

    /// Puts a printer on the list and uses it.
    pub fn add_printer(&mut self, model: Model<'static>, nozzle: &str) {
        let Some(preset) = model.printers().find(|p| p.variant() == nozzle) else { return };
        match self.enable(preset) {
            Ok(()) => self.choose_printer(preset.name()),
            Err(error) => self.fail(error.to_string()),
        }
    }

    fn enable(&mut self, preset: SystemPreset<'static>) -> Result<(), PackError> {
        self.catalog.enable_printer(preset)?;
        if let Some(enabled) = &self.catalog.enabled {
            self.prefs.set_enabled(enabled);
        }
        self.offers = Cached::default();
        Ok(())
    }

    /// Takes a printer off the list. The one in use stays.
    pub fn remove_printer(&mut self, name: &str) {
        let Some(preset) = self.catalog.library().find(Kind::Printer, name) else { return };
        let Some(model) = preset.model().filter(|_| *self.presets().printer.preset.name != *name) else {
            return;
        };
        self.prefs.printers.retain(|p| p.model != model.name() || p.nozzle != preset.variant());
        self.catalog.enabled = Some(self.prefs.enabled());
        self.offers = Cached::default();
    }

    /// Whether to list a filament.
    pub fn offer_filament(&mut self, name: &str, on: bool) {
        if self.prefs.filaments.is_empty() {
            // All are on offer; leaving one out means naming the others.
            let all: BTreeSet<String> = self.offers().filaments.iter().map(|f| f.name.clone()).collect();
            self.prefs.filaments = all;
        }
        if on {
            self.prefs.filaments.insert(name.into());
        } else {
            self.prefs.filaments.remove(name);
        }
        self.catalog.enabled = Some(self.prefs.enabled());
        self.offers = Cached::default();
    }
}

fn lower_first(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        // "X-Y hole compensation" and "G-code" keep their capital.
        Some(c) if chars.clone().next().is_some_and(char::is_lowercase) => {
            c.to_lowercase().chain(chars).collect()
        }
        _ => text.to_owned(),
    }
}
