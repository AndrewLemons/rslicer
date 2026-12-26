//! What OrcaSlicer and Bambu Studio want to know about the presets of a project, so that they open it with the right ones.
//!
//! Presets of the official library go by the names that they have there. Others go as presets of the project that inherit from
//! the nearest one that these programs have, with all that differs from it.

use std::sync::Arc;

use rslicer_config::enums::NozzleVolumeType;
use rslicer_config::names::clean_name;
use rslicer_config::{ConfigEnum, ConfigFile, DynamicConfig, List, Lookup, Metadata, OptionId, keys};
use rslicer_presets::{
    ChainError, Composition, Conditions, Facts, Kind, Libraries, LibraryId, Part, PresetId, PresetKey,
    PrinterSection, Section, Setup,
};

use crate::bambu;
use crate::interop::{Known, Names};
use crate::make::folder;
use crate::sheet::{INSTALLED, lists};

/// What files say they were written with. Older ones are converted by Orca when it reads them.
const VERSION: &str = "2.5.4.0";

/// For `threemf::Foreign`.
#[derive(Clone, Debug, Default)]
pub struct Described {
    /// The names of the presets, what they inherit, what differs, and for what printers they are. Together with the settings of
    /// the composition this is a complete configuration of Orca, also for the head of G-code.
    pub options: DynamicConfig,
    /// The presets that Orca does not have, as JSON.
    pub presets: Vec<(Kind, String)>,
}

/// A preset as Orca knows it.
struct Identity {
    name: String,
    /// The preset of a vendor that it is, or that it builds on, and the preset of ours that it is part of.
    base: Option<(&'static Known, PresetKey)>,
    /// Whether it is that preset.
    is_known: bool,
}

/// Describes a setup. `composition` is that of the setup with the same libraries, those of the document included.
///
// Orca: PresetBundle.cpp::PresetBundle::full_fff_config
pub fn describe(
    libraries: &Libraries,
    setup: &Setup,
    composition: &Composition,
) -> Result<Described, ChainError> {
    let mut out = Described::default();
    let options = &mut out.options;
    let texts = |list: Vec<String>| list.into_iter().map(Arc::from).collect::<List<Arc<str>>>();
    let parts: Vec<&Part> = [&composition.process]
        .into_iter()
        .chain(&composition.filaments)
        .chain([&composition.printer])
        .collect();
    let (mut names, mut inherits, mut changed) = (Vec::new(), Vec::new(), Vec::new());
    for part in &parts {
        let facts = part.facts();
        let first = part.installed.first().and_then(|slot| facts.get(*slot)).cloned().unwrap_or_default();
        let identity = identity(libraries, part.kind(), &part.preset, &first)?;
        let base = identity.base.as_ref().map(|(known, key)| base_config(part, known, key, &facts));
        // What a preset without a parent has is all its own, so that only changes to it count.
        let usual = base.clone().or_else(|| part.settings_of(&part.preset));
        let differs = usual.map(|usual| differences(&part.settings, &usual)).unwrap_or_default();
        let mut differs: Vec<&str> = differs.iter().map(|id| id.key()).collect();
        if part.kind() == Kind::Printer
            && let Some((known, _)) = &identity.base
            && has_other_nozzle(known, setup, composition)
        {
            differs.push(keys::NOZZLE_DIAMETER.id.key());
        }
        changed.push(differs.join(";"));
        inherits.push(match &identity.base {
            Some((known, _)) if !identity.is_known => known.name.to_string(),
            _ => String::new(),
        });
        if !identity.is_known {
            let json =
                to_json(libraries, part.kind(), &part.preset, &facts, &identity, base.as_ref(), "project")?;
            // Two slots can have the same filament.
            if !out.presets.contains(&(part.kind(), json.clone())) {
                out.presets.push((part.kind(), json));
            }
        }
        names.push(identity.name);
    }

    let printer = names.pop().unwrap_or_default();
    let filaments = names.split_off(1);
    options.set(keys::PRINT_SETTINGS_ID, names.pop().unwrap_or_default().into());
    options.set(keys::PRINTER_SETTINGS_ID, printer.clone().into());
    options.set(keys::FILAMENT_SETTINGS_ID, texts(filaments));
    let id = |part: &Part| filament_id(libraries, &part.preset).unwrap_or_default();
    options.set(keys::FILAMENT_IDS, texts(composition.filaments.iter().map(id).collect()));
    for (key, list) in [(keys::INHERITS_GROUP, inherits), (keys::DIFFERENT_SETTINGS_TO_SYSTEM, changed)] {
        if list.iter().any(|text| !text.is_empty()) {
            options.set(key, texts(list));
        }
    }
    let first = composition.printer.facts().into_iter().next().unwrap_or_default();
    options.apply(&printer_options(libraries, &composition.section, &first));
    let usual = composition.section.nozzle_flows.first();
    if let Some(usual) = usual.and_then(|name| NozzleVolumeType::from_canonical(name)) {
        let tools = composition.section.tools.unwrap_or(1) as usize;
        options.set(keys::DEFAULT_NOZZLE_VOLUME_TYPE, vec![usual; tools].into_iter().collect());
    }
    let process = libraries.find(Kind::Process, &composition.process.preset);
    // Without a printer, only what is for all of them is offered.
    let is_for_all = process.is_none_or(|found| libraries.is_offered(found, &Facts::default()));
    let mut printers = printers_for(libraries, Kind::Process, &composition.process.preset, &first)?;
    if !printers.is_empty() || !is_for_all {
        if !printers.contains(&printer) {
            printers.push(printer);
        }
        options.set(keys::PRINT_COMPATIBLE_PRINTERS, texts(printers));
    }
    Ok(out)
}

/// One preset as a JSON file for OrcaSlicer or Bambu Studio, with the values that it has where the facts hold. `facts` has one
/// for each slot, as from [`Part::facts`](rslicer_presets::Part::facts).
///
// Orca: Preset.cpp::Preset::save
pub fn preset_json(
    libraries: &Libraries,
    kind: Kind,
    key: &PresetKey,
    facts: &[Facts],
) -> Result<String, ChainError> {
    let first = facts.first().cloned().unwrap_or_default();
    let identity = identity(libraries, kind, key, &first)?;
    let base = match &identity.base {
        Some((_, key)) => Some(lists(&libraries.chain(kind, key)?, kind, facts)),
        None => None,
    };
    to_json(libraries, kind, key, facts, &identity, base.as_ref(), "User")
}

/// What Orca calls a preset for the printer that the facts are of.
fn identity(
    libraries: &Libraries,
    kind: Kind,
    key: &PresetKey,
    facts: &Facts,
) -> Result<Identity, ChainError> {
    let names = Names::get();
    let chain = libraries.chain(kind, key)?;
    let named = names.name_of(libraries, kind, key, facts);
    let base = named.map(|named| (named.preset, named.preset.key()));
    let found = libraries.find(kind, key);
    // A printer of the user that only says what is installed is what Orca has a preset for.
    let is_plain = || {
        let own = chain.presets().take_while(|(key, _)| key.library.as_str() != LibraryId::OFFICIAL);
        let presets: Vec<_> = if kind == Kind::Printer { own.collect() } else { Vec::new() };
        let is_plain = |preset: &rslicer_presets::Preset| {
            let has_section = match &preset.section {
                Section::Printer(section) => {
                    **section
                        != PrinterSection {
                            installed: section.installed.clone(),
                            ..PrinterSection::default()
                        }
                }
                _ => true,
            };
            !has_section && preset.settings.is_empty() && preset.when.is_empty()
        };
        !presets.is_empty() && presets.iter().all(|(_, preset)| is_plain(preset))
    };
    let is_known = base.is_some() && (key.library.as_str() == LibraryId::OFFICIAL || is_plain());
    let name = match (&base, is_known) {
        (Some((known, _)), true) => known.name.to_string(),
        _ => {
            let name = found.map(|found| clean_name(&found.entry().name)).unwrap_or_default();
            // Orca would take the preset of its vendor for it. A slash would make it one of a bundle.
            let name = name.replace(['/', '\\'], "-");
            if names.find(kind, &name).is_some() { format!("{name} (own)") } else { name }
        }
    };
    Ok(Identity { name, base, is_known })
}

/// What Orca's preset has for the slots of a part. It can be one for another nozzle, if there is none for the one that is
/// installed.
fn base_config(part: &Part, known: &Known, key: &PresetKey, facts: &[Facts]) -> DynamicConfig {
    let is_there = facts.iter().any(|facts| known.holds(facts));
    let nozzle = known.facts.iter().find_map(|table| table.nozzle.first()).copied().filter(|_| !is_there);
    match (nozzle, part.chain.up_to(key)) {
        (Some(nozzle), Some(chain)) => {
            let facts: Vec<Facts> = facts.iter().map(|facts| facts.clone().with_nozzle(nozzle)).collect();
            lists(&chain, part.kind(), &facts)
        }
        _ => part.settings_of(key).unwrap_or_default(),
    }
}

/// The settings that are not the same. What is installed in a printer is no setting of a preset.
fn differences(own: &DynamicConfig, base: &DynamicConfig) -> Vec<OptionId> {
    let is_other = |(id, value): &(OptionId, &rslicer_config::Value)| {
        !INSTALLED.contains(id) && id.is_setting() && base.value(*id).is_none_or(|base| !base.is_close(value))
    };
    own.iter().filter(is_other).map(|(id, _)| id).collect()
}

fn has_other_nozzle(known: &Known, setup: &Setup, composition: &Composition) -> bool {
    let nozzles = known.facts.iter().flat_map(|table| &table.nozzle).copied().collect::<Vec<_>>();
    let installed = composition.config.get(keys::NOZZLE_DIAMETER).unwrap_or_default();
    let is_known = |one: &f64| nozzles.iter().any(|nozzle| (nozzle - one).abs() < 1e-3);
    !nozzles.is_empty() && !installed.iter().all(is_known) || setup.project.contains(keys::NOZZLE_DIAMETER)
}

fn to_json(
    libraries: &Libraries,
    kind: Kind,
    key: &PresetKey,
    facts: &[Facts],
    identity: &Identity,
    base: Option<&DynamicConfig>,
    from: &str,
) -> Result<String, ChainError> {
    let chain = libraries.chain(kind, key)?;
    let mut config = lists(&chain, kind, facts);
    let first = facts.first().cloned().unwrap_or_default();
    if let Some(base) = base {
        let differs = differences(&config, base);
        config.retain(|id, _| !id.is_setting() || differs.contains(&id));
    }
    let texts = |list: Vec<String>| list.into_iter().map(Arc::from).collect::<List<Arc<str>>>();
    let name = &identity.name;
    let inherits = identity.base.as_ref().map(|(known, _)| &*known.name).unwrap_or_default();
    config.set(keys::INHERITS, inherits.into());
    match kind {
        Kind::Printer => {
            config.set(keys::PRINTER_SETTINGS_ID, name.as_str().into());
            if let Some(found) = libraries.find(kind, key) {
                let section = libraries.printer(found, &first)?;
                config.apply(&printer_options(libraries, &section, &first));
                if let Some(model) = &section.model {
                    config.set(keys::PRINTER_MODEL, model.as_str().into());
                }
            }
            let mut nozzles: Vec<(u32, f64)> = Vec::new();
            for facts in facts {
                let tool = facts.tool.unwrap_or(1);
                if let Some(nozzle) =
                    facts.nozzle.filter(|_| !nozzles.iter().any(|(known, _)| *known == tool))
                {
                    nozzles.push((tool, nozzle));
                }
            }
            if !nozzles.is_empty() {
                config.set(keys::NOZZLE_DIAMETER, nozzles.iter().map(|(_, nozzle)| *nozzle).collect());
            }
        }
        Kind::Process => config.set(keys::PRINT_SETTINGS_ID, name.as_str().into()),
        Kind::Filament => config.set(keys::FILAMENT_SETTINGS_ID, texts(vec![name.clone()])),
    }
    let printers =
        if kind == Kind::Printer { Vec::new() } else { printers_for(libraries, kind, key, &first)? };
    if !printers.is_empty() {
        config.set(keys::COMPATIBLE_PRINTERS, texts(printers));
    }
    let meta = Metadata {
        name: name.clone(),
        version: VERSION.into(),
        from: from.into(),
        kind: Some(folder(kind).into()),
        filament_id: if kind == Kind::Filament { filament_id(libraries, key) } else { None },
        instantiation: Some(true),
        ..Metadata::default()
    };
    Ok(ConfigFile { meta, config }.to_json())
}

/// What Orca has among the settings of a printer, and we in the section of it.
fn printer_options(libraries: &Libraries, section: &PrinterSection, facts: &Facts) -> DynamicConfig {
    let names = Names::get();
    let mut options = DynamicConfig::new();
    if let Some(nozzle) = facts.nozzle {
        // `1.0`, not `1`
        options.set(keys::PRINTER_VARIANT, format!("{nozzle:?}").into());
    }
    let name = |kind: Kind, one: &rslicer_presets::Reference| {
        let key = PresetKey { library: one.library.clone()?, id: one.id.clone() };
        Some(names.name_of(libraries, kind, &key, facts)?.preset.name.to_string())
    };
    if let Some(process) = section.default.process.as_ref().and_then(|one| name(Kind::Process, one)) {
        options.set(keys::DEFAULT_PRINT_PROFILE, process.into());
    }
    let filaments = section.default.filaments.iter().flatten();
    let filaments: List<Arc<str>> =
        filaments.filter_map(|one| Some(name(Kind::Filament, one)?.into())).collect();
    if !filaments.is_empty() {
        options.set(keys::DEFAULT_FILAMENT_PROFILE, filaments);
    }
    // Those have the same nozzle, but are other printers.
    let others = section.runs_gcode_of.iter().flatten();
    let others: List<Arc<str>> = others
        .flat_map(|one| names.names(Kind::Printer, &one.id))
        .filter(|known| {
            known.facts.iter().any(|table| {
                table.nozzle.is_empty() || facts.nozzle.is_some_and(|nozzle| table.nozzle.contains(&nozzle))
            })
        })
        .map(|known| Arc::from(&*known.name))
        .collect();
    if !others.is_empty() {
        options.set(keys::UPWARD_COMPATIBLE_MACHINE, others);
    }
    options
}

/// The names of the printers that a preset is for. Empty if it is for all.
fn printers_for(
    libraries: &Libraries,
    kind: Kind,
    key: &PresetKey,
    facts: &Facts,
) -> Result<Vec<String>, ChainError> {
    let names = Names::get();
    let Some(found) = libraries.find(kind, key) else { return Ok(Vec::new()) };
    let mut tables: Vec<(Conditions, LibraryId)> = Vec::new();
    for one in libraries.ancestry(found)? {
        let home = one.library.id();
        // What Orca's preset is for, which can be less than what became one here.
        let known = Some(home).filter(|home| home.as_str() == LibraryId::OFFICIAL);
        let known = known.and_then(|_| names.name_of(libraries, kind, &one.key(), facts));
        let known =
            known.iter().flat_map(|one| one.preset.facts.iter()).filter(|table| !table.printer.is_empty());
        tables.extend(known.map(|table| (table.clone(), home.clone())));
        if let Some(own) = one.entry().offered_for.as_ref().filter(|_| tables.is_empty()) {
            tables.extend(own.iter().map(|table| (table.clone(), home.clone())));
        }
        if !tables.is_empty() {
            break;
        }
    }
    let mut out: Vec<String> = Vec::new();
    for (table, home) in &tables {
        for printer in &table.printer {
            let key = printer.within(home);
            let mut add = |name: String| {
                if !out.contains(&name) {
                    out.push(name);
                }
            };
            if key.library.as_str() == LibraryId::OFFICIAL {
                let goes = |known: &&Known| {
                    let is_one = |a: &[f64], b: &[f64]| {
                        a.is_empty() || b.is_empty() || a.iter().any(|one| b.contains(one))
                    };
                    known.facts.is_empty() || known.facts.iter().any(|own| is_one(&own.nozzle, &table.nozzle))
                };
                names
                    .names(Kind::Printer, &key.id)
                    .filter(goes)
                    .for_each(|known| add(known.name.to_string()));
            } else if libraries.find(Kind::Printer, &key).is_some() {
                add(identity(libraries, Kind::Printer, &key, &libraries.facts(&key, Some(1))?)?.name);
            }
        }
    }
    Ok(out)
}

/// The id of a filament in projects of Orca: that of the maker, or one that Orca gave it.
fn filament_id(libraries: &Libraries, key: &PresetKey) -> Option<String> {
    let of_maker = bambu::code(libraries, Kind::Filament, key);
    of_maker.or_else(|| {
        let line = libraries.ancestry(libraries.find(Kind::Filament, key)?).ok()?;
        let official = line.iter().find(|one| one.library.id().as_str() == LibraryId::OFFICIAL)?;
        let wanted: &PresetId = &official.entry().id;
        // The first preset of an id is the one that it is for.
        let ids = Names::get().filament_ids();
        let of = |(id, presets): (&str, &[PresetId])| {
            let place = presets.iter().position(|one| one == wanted)?;
            Some((place, id.to_owned()))
        };
        ids.filter_map(of).min().map(|(_, id)| id)
    })
}
