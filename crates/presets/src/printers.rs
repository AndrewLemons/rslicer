//! The printers that the user owns: presets of the user's library that say what is installed.

use rslicer_config::{Lookup, MAX_FILAMENTS, keys};

use crate::PresetFile;
use crate::facts::{Facts, contains_diameter};
use crate::index::usual_path;
use crate::libraries::{ChainError, Found, Libraries};
use crate::names::{Kind, LibraryId, PresetId, PresetKey};
use crate::options::{NOZZLE_FLOWS, NOZZLE_MATERIALS};
use crate::own::{Draft, OwnError, OwnLibrary, Saved};
use crate::preset::{Installed, Preset, PrinterSection, Section};
use crate::setup::PrinterInUse;

/// Something cannot be installed in a printer.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum InstallError {
    #[error("the printer takes no nozzle of {found} mm, only {}", .known.iter().map(ToString::to_string).collect::<Vec<_>>().join(", "))]
    Nozzle { found: f64, known: Vec<f64> },
    #[error("the printer has no `{found}` nozzles, only {}", .known.join(", "))]
    Flow { found: String, known: Vec<String> },
    #[error("`{0}` is no material of nozzles that this version knows")]
    Material(String),
    #[error("{found} nozzles are given for {tools} tools; it must be one for each, or one for all")]
    Count { found: usize, tools: usize },
}

/// One of the user's printers.
#[derive(Clone, Debug)]
pub struct MyPrinter {
    pub key: PresetKey,
    pub name: String,
    /// What the application keeps the address and the secrets of the printer under, which are no part of presets. It stays the
    /// same when the name or the id of the printer change. Forget them when the printer is deleted: a new one can get the id.
    pub connection: PresetId,
    /// Why the printer cannot be used if what it extends is not here.
    pub details: Result<PrinterDetails, ChainError>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PrinterDetails {
    /// The model with its name: the nearest preset of another library, if there is one.
    pub model: Option<(PresetKey, String)>,
    /// `[printer]` and `[installed]` with all that is inherited.
    pub section: PrinterSection,
    /// The library that has the picture, and its path there.
    pub image: Option<(LibraryId, String)>,
    /// For each tool.
    pub facts: Vec<Facts>,
}

impl Libraries {
    /// The user's printers by name.
    pub fn my_printers(&self) -> Vec<MyPrinter> {
        let home = OwnLibrary::id();
        let own = self.all(Kind::Printer).filter(|one| *one.library.id() == home && !one.entry().is_abstract);
        let mut printers: Vec<_> = own.filter_map(|found| self.my_printer(found)).collect();
        printers.sort_by_cached_key(|printer| printer.name.to_lowercase());
        printers
    }

    /// `None` if it does not say what is installed: then it is a model that the user made.
    fn my_printer(&self, found: Found) -> Option<MyPrinter> {
        let details = self.printer_details(found);
        let section = match (&details, &found.entry().section) {
            (Ok(details), _) => &details.section,
            (_, Section::Printer(section)) => section,
            _ => return None,
        };
        if section.installed == Installed::default() {
            return None;
        }
        let entry = found.entry();
        let connection = entry.formerly.first().unwrap_or(&entry.id).clone();
        Some(MyPrinter { key: found.key(), name: entry.name.to_string(), connection, details })
    }

    fn printer_details(&self, found: Found) -> Result<PrinterDetails, ChainError> {
        let line = self.ancestry(found)?;
        let model = line.iter().find(|one| *one.library.id() != OwnLibrary::id());
        let image = line.iter().find_map(|one| match &one.entry().section {
            Section::Printer(section) => Some((one.library.id().clone(), section.image.clone()?)),
            _ => None,
        });
        let facts = self.facts_in_use(&found.key().into())?;
        let section = self.printer(found, facts.first().unwrap_or(&Facts::default()))?;
        let model = model.map(|model| (model.key(), model.entry().name.to_string()));
        Ok(PrinterDetails { model, section, image, facts })
    }

    /// The facts for each tool of a printer, with what is installed in it now.
    pub fn facts_in_use(&self, printer: &PrinterInUse) -> Result<Vec<Facts>, ChainError> {
        let first = self.facts(&printer.preset, None)?;
        let Some(found) = self.find(Kind::Printer, &printer.preset) else { return Ok(vec![first]) };
        let section = self.printer(found, &first)?;
        let installed = &printer.installed;
        let tools = section.tools.unwrap_or(1).clamp(1, MAX_FILAMENTS as u32);
        let each = (1..=tools).map(|tool| {
            fn at<T: Clone>(list: &[T], index: usize) -> Option<T> {
                list.get(index).or(list.first()).cloned()
            }
            let index = tool as usize - 1;
            let mut facts = self.facts(&printer.preset, (tools > 1).then_some(tool))?;
            facts.nozzle = at(&installed.nozzle, index).or(facts.nozzle);
            facts.nozzle_flow = at(&installed.nozzle_flow, index).or(facts.nozzle_flow);
            facts.nozzle_material = at(&installed.nozzle_material, index).or(facts.nozzle_material);
            // The tags may depend on them.
            facts.tags = self.printer(found, &facts)?.tags.unwrap_or_default();
            Ok(facts)
        });
        each.collect()
    }

    /// Whether all tools of a printer print through the same nozzle, so that one filament is enough. The setting is on unless
    /// something is said, which is only true for printers with one tool.
    pub(crate) fn needs_one_filament(
        &self,
        printer: &PrinterInUse,
        facts: &Facts,
    ) -> Result<bool, ChainError> {
        let key = keys::SINGLE_EXTRUDER_MULTI_MATERIAL;
        let settings = self.chain(Kind::Printer, &printer.preset)?.resolve(facts);
        Ok(printer.edits.get(key).or_else(|| settings.get(key)).unwrap_or(false))
    }
}

impl OwnLibrary {
    /// Adds a printer of a model. Without a name it is called like the model, with a number if there is one already. What
    /// `installed` leaves out is as the model comes.
    pub fn add_printer(
        &self,
        libraries: &mut Libraries,
        model: &PresetKey,
        name: Option<&str>,
        installed: &Installed,
    ) -> Result<Saved, OwnError> {
        self.change(libraries, |draft| {
            // This also finds out whether all that the model extends is there.
            draft.libraries.chain(Kind::Printer, model)?;
            let missing = || ChainError::Missing { kind: Kind::Printer, key: model.clone(), by: None };
            let found = draft.libraries.find(Kind::Printer, model).ok_or_else(missing)?;
            let model_name = found.entry().name.to_string();
            let mut installed = installed.clone();
            if installed.nozzle.is_empty() {
                installed.nozzle.extend(draft.libraries.facts(model, None)?.nozzle);
            }
            check(draft, model, &installed)?;
            let name = match name {
                Some(name) => draft.new_name(Kind::Printer, name, None)?,
                None => draft.free_name(Kind::Printer, &model_name),
            };
            let id = draft.new_id(Kind::Printer, &name)?;
            let mut preset = Preset::new(Kind::Printer, id.clone(), name);
            preset.extends = Some(crate::rework::reference(model.clone(), &Self::id()));
            preset.section = Section::Printer(Box::new(PrinterSection { installed, ..Default::default() }));
            draft.put(usual_path(Kind::Printer, &id), Some(&PresetFile::new(&preset, "")?))?;
            Ok(id)
        })
    }

    /// Notes what is installed in one of the user's printers now.
    pub fn install(
        &self,
        libraries: &mut Libraries,
        printer: &PresetKey,
        installed: &Installed,
    ) -> Result<Saved, OwnError> {
        self.change(libraries, |draft| {
            let (path, mut file) = draft.own(Kind::Printer, printer)?;
            check(draft, printer, installed)?;
            if let Section::Printer(mut section) = file.preset().section.clone() {
                section.installed = installed.clone();
                file.set_section(&Section::Printer(section))?;
            }
            draft.put(path, Some(&file))?;
            Ok(file.preset().id.clone())
        })
    }
}

fn check(draft: &Draft, printer: &PresetKey, installed: &Installed) -> Result<(), OwnError> {
    let libraries = &draft.libraries;
    let facts = libraries.facts(printer, None)?;
    let missing = || ChainError::Missing { kind: Kind::Printer, key: printer.clone(), by: None };
    let found = libraries.find(Kind::Printer, printer).ok_or_else(missing)?;
    Ok(can_install(&libraries.printer(found, &facts)?, installed)?)
}

/// Whether a printer can have this installed.
pub fn can_install(printer: &PrinterSection, installed: &Installed) -> Result<(), InstallError> {
    let tools = printer.tools.unwrap_or(1) as usize;
    let Installed { nozzle, nozzle_flow, nozzle_material } = installed;
    if let Some(found) = [nozzle.len(), nozzle_flow.len(), nozzle_material.len()]
        .into_iter()
        .find(|found| *found > 1 && *found != tools)
    {
        return Err(InstallError::Count { found, tools });
    }
    let known = &printer.nozzles;
    let is_wrong = |one: &&f64| {
        if known.is_empty() { !(one.is_finite() && **one > 0.0) } else { !contains_diameter(known, **one) }
    };
    if let Some(found) = nozzle.iter().find(is_wrong) {
        return Err(InstallError::Nozzle { found: *found, known: known.clone() });
    }
    let known = match printer.nozzle_flows.as_slice() {
        [] => NOZZLE_FLOWS.iter().map(|flow| (*flow).to_owned()).collect(),
        flows => flows.to_vec(),
    };
    if let Some(found) = nozzle_flow.iter().find(|flow| !known.contains(flow)) {
        return Err(InstallError::Flow { found: found.clone(), known });
    }
    match nozzle_material.iter().find(|material| !NOZZLE_MATERIALS.contains(&material.as_str())) {
        Some(material) => Err(InstallError::Material(material.clone())),
        None => Ok(()),
    }
}
