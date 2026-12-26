//! All libraries in use, and what their presets are together.

use std::sync::Arc;

use rslicer_config::{EnumValue, Value, keys};

use crate::facts::{Conditions, Facts};
use crate::index::{Entry, Shown};
use crate::library::{Library, LoadError};
use crate::names::{Kind, LibraryId, PresetKey};
use crate::preset::{Installed, Preset, PrinterSection, Section, inherit_codes};
use crate::resolve::Chain;

/// The libraries that presets can come from.
#[derive(Clone, Debug, Default)]
pub struct Libraries {
    list: Vec<Arc<Library>>,
}

/// A preset of one of the libraries.
#[derive(Clone, Copy, Debug)]
pub struct Found<'a> {
    pub library: &'a Library,
    index: usize,
}

/// What lists show of a preset, with what it inherits. All references in it name their library.
#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    pub section: Section,
    pub shown: Shown,
    /// The preset this one stands in for.
    pub replaces: Option<PresetKey>,
}

/// A preset cannot be used because of what it extends.
#[derive(Clone, Debug, thiserror::Error)]
pub enum ChainError {
    #[error("there is no {kind} `{key}`{}", named(.by))]
    Missing { kind: Kind, key: PresetKey, by: Option<PresetKey> },
    #[error("`{key}` is a {found}, not a {kind}{}", named(.by))]
    WrongKind { kind: Kind, found: Kind, key: PresetKey, by: Option<PresetKey> },
    #[error("the library `{library}` is missing{}{}", named(.by), .address.as_ref().map(|s| format!("; it is at {s}")).unwrap_or_default())]
    MissingLibrary { library: LibraryId, by: Option<PresetKey>, address: Option<String> },
    #[error("these presets extend each other in a circle: {}", .0.iter().map(ToString::to_string).collect::<Vec<_>>().join(" -> "))]
    Cycle(Vec<PresetKey>),
    #[error(transparent)]
    Load(#[from] Arc<LoadError>),
}

fn named(by: &Option<PresetKey>) -> String {
    by.as_ref().map(|by| format!(", which `{by}` extends")).unwrap_or_default()
}

impl<'a> Found<'a> {
    /// Whether both are the same preset.
    pub fn is(self, other: Found) -> bool {
        std::ptr::eq(self.library, other.library) && self.index == other.index
    }

    pub fn entry(self) -> &'a Entry {
        &self.library.entries[self.index]
    }

    pub fn key(self) -> PresetKey {
        self.library.key(self.entry())
    }

    pub fn load(self) -> Result<Arc<Preset>, Arc<LoadError>> {
        self.library.load_at(self.index)
    }
}

impl Libraries {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a library, or replaces the one with its id, which is returned.
    pub fn insert(&mut self, library: impl Into<Arc<Library>>) -> Option<Arc<Library>> {
        let library = library.into();
        match self.list.iter_mut().find(|other| other.id() == library.id()) {
            Some(other) => Some(std::mem::replace(other, library)),
            None => {
                self.list.push(library);
                None
            }
        }
    }

    pub fn remove(&mut self, id: &LibraryId) -> Option<Arc<Library>> {
        self.list.iter().position(|library| library.id() == id).map(|index| self.list.remove(index))
    }

    pub fn get(&self, id: &LibraryId) -> Option<&Arc<Library>> {
        self.list.iter().find(|library| library.id() == id)
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = &Arc<Library>> {
        self.list.iter()
    }

    /// Finds a preset by its id, or by one that it had before.
    pub fn find(&self, kind: Kind, key: &PresetKey) -> Option<Found<'_>> {
        let library = self.get(&key.library)?;
        library.position(kind, &key.id).map(|index| Found { library, index })
    }

    /// Every preset of one kind, bases included: by library, then by id.
    pub fn all(&self, kind: Kind) -> impl Iterator<Item = Found<'_>> {
        self.list.iter().flat_map(move |library| {
            let entries = library.entries();
            let start = entries.partition_point(|entry| entry.kind() < kind);
            let end = entries.partition_point(|entry| entry.kind() <= kind);
            (start..end).map(move |index| Found { library, index })
        })
    }

    /// The presets to offer for a printer, without those that others of them stand in for.
    pub fn offered(&self, kind: Kind, facts: &Facts) -> impl Iterator<Item = Found<'_>> {
        let mut found: Vec<_> = self.all(kind).filter(|found| self.is_offered(*found, facts)).collect();
        let replaced: Vec<_> = found.iter().filter_map(|found| self.replaced_by(*found)).collect();
        found.retain(|one| !replaced.iter().any(|other| other.is(*one)));
        found.into_iter()
    }

    /// Whether a preset may be chosen for a printer: where its nearest `[for]` says so.
    ///
    /// This is also true for presets that [`offered`](Self::offered) leaves out because another stands in for them.
    pub fn is_offered(&self, found: Found, facts: &Facts) -> bool {
        !found.entry().is_abstract
            && self.offers(found).is_ok_and(|(offers, home)| {
                offers.is_empty() || offers.iter().any(|conditions| conditions.hold(facts, home))
            })
    }

    /// The nearest `[for]` of a preset and those it extends, with the library that its ids mean.
    pub(crate) fn offers<'a>(
        &'a self,
        found: Found<'a>,
    ) -> Result<(&'a [Conditions], &'a LibraryId), ChainError> {
        if let Some(offers) = &found.entry().offered_for {
            return Ok((offers, found.library.id()));
        }
        let line = self.ancestry(found)?;
        let stated =
            line.iter().find_map(|one| Some((&**one.entry().offered_for.as_ref()?, one.library.id())));
        Ok(stated.unwrap_or((&[], found.library.id())))
    }

    /// The preset that this one stands in for.
    fn replaced_by(&self, found: Found) -> Option<Found<'_>> {
        let other = found.entry().replaces.as_ref()?.within(found.library.id());
        self.find(found.entry().kind(), &other).filter(|other| !other.is(found))
    }

    /// The presets that contain all words of a text in their name, id, brand or material, in any case. With `facts`, only
    /// those [`offered`](Self::offered) for a printer.
    pub fn search(&self, kind: Kind, text: &str, facts: Option<&Facts>) -> impl Iterator<Item = Found<'_>> {
        let words: Vec<String> = text.split_whitespace().map(str::to_lowercase).collect();
        let all: Vec<_> = match facts {
            Some(facts) => self.offered(kind, facts).collect(),
            None => self.all(kind).filter(|found| !found.entry().is_abstract).collect(),
        };
        all.into_iter().filter(move |found| {
            let entry = found.entry();
            let shown = self.summary(*found).map(|summary| summary.shown).unwrap_or_default();
            let parts = [&*entry.name, entry.id.as_str()].into_iter();
            let parts = parts.chain(shown.brand.as_deref()).chain(shown.material.as_deref());
            let all = parts.collect::<Vec<_>>().join("\n").to_lowercase();
            words.iter().all(|word| all.contains(word.as_str()))
        })
    }

    /// What lists show of a preset, with what it inherits.
    pub fn summary(&self, found: Found) -> Result<Summary, ChainError> {
        let line = self.ancestry(found)?;
        let entry = found.entry();
        let mut summary = Summary {
            section: entry.section.clone(),
            shown: entry.shown.clone(),
            replaces: entry.replaces.as_ref().map(|other| other.within(found.library.id())),
        };
        if let Section::Printer(own) = &mut summary.section {
            **own = own.qualified(found.library.id());
        }
        for parent in &line[1..] {
            let entry = parent.entry();
            summary.shown.inherit(&entry.shown);
            match (&mut summary.section, &entry.section) {
                (Section::Printer(own), Section::Printer(section)) => {
                    own.inherit(&section.qualified(parent.library.id()));
                }
                (Section::Filament(own), Section::Filament(parent)) => {
                    inherit_codes(&mut own.codes, &parent.codes);
                }
                _ => {}
            }
        }
        Ok(summary)
    }

    /// A preset and all it extends, itself first.
    pub fn ancestry<'a>(&'a self, found: Found<'a>) -> Result<Vec<Found<'a>>, ChainError> {
        let kind = found.entry().kind();
        let mut line = vec![found];
        let mut last = found;
        while let Some(parent) = &last.entry().extends {
            let next = self.expect(kind, &parent.within(last.library.id()), Some(last))?;
            let is_circle = line.iter().any(|one| one.is(next));
            line.push(next);
            if is_circle {
                return Err(ChainError::Cycle(line.into_iter().map(Found::key).collect()));
            }
            last = next;
        }
        Ok(line)
    }

    pub(crate) fn expect(
        &self,
        kind: Kind,
        key: &PresetKey,
        by: Option<Found>,
    ) -> Result<Found<'_>, ChainError> {
        if let Some(found) = self.find(kind, key) {
            return Ok(found);
        }
        let named = by.map(Found::key);
        let Some(library) = self.get(&key.library) else {
            let dependencies = by.map(|by| &by.library.manifest().dependencies);
            let address = dependencies.and_then(|all| all.get(&key.library)?.source.clone());
            return Err(ChainError::MissingLibrary { library: key.library.clone(), by: named, address });
        };
        let other = Kind::ALL.into_iter().find(|kind| library.position(*kind, &key.id).is_some());
        Err(match other {
            Some(found) => ChainError::WrongKind { kind, found, key: key.clone(), by: named },
            None => ChainError::Missing { kind, key: key.clone(), by: named },
        })
    }

    /// Reads a preset and all it extends, ready to be resolved.
    pub fn chain(&self, kind: Kind, key: &PresetKey) -> Result<Chain, ChainError> {
        let mut line = self.ancestry(self.expect(kind, key, None)?)?;
        line.reverse();
        Chain::load(&line)
    }

    /// Everything that conditions can call a printer or a process: its preset and all that it extends, with their former ids.
    pub(crate) fn names(&self, found: Found) -> Result<Vec<PresetKey>, ChainError> {
        let mut names = Vec::new();
        for found in self.ancestry(found)? {
            names.push(found.key());
            // Conditions may still use a former id, unless it is that of another preset by now.
            let former = found.entry().formerly.iter().filter(|id| {
                let current = found.library.find(found.entry().kind(), id);
                current.is_some_and(|current| current.id == found.entry().id)
            });
            names.extend(former.map(|id| PresetKey { library: found.library.id().clone(), id: id.clone() }));
        }
        Ok(names)
    }

    /// `[printer]` and `[installed]` with what they inherit, and with each `[when.printer]` that matches. All references in it
    /// name their library.
    pub fn printer(&self, found: Found, facts: &Facts) -> Result<PrinterSection, ChainError> {
        let mut section = PrinterSection::default();
        for one in self.ancestry(found)?.into_iter().rev() {
            if let Section::Printer(own) = &one.entry().section {
                section.apply(own.qualified(one.library.id()));
            }
            for (conditions, own) in &one.entry().when {
                if conditions.hold(facts, one.library.id()) {
                    section.apply(own.qualified(one.library.id()));
                }
            }
        }
        Ok(section)
    }

    /// Adds the chosen process to the facts, on which some filaments depend.
    pub fn with_process(&self, facts: Facts, process: &PresetKey) -> Result<Facts, ChainError> {
        Ok(Facts { process: self.names(self.expect(Kind::Process, process, None)?)?, ..facts })
    }

    /// What is known about a printer: its preset with all it extends, what is installed, and the type of its extruder.
    ///
    /// `tool` counts from 1 and is for printers with several. Change the nozzle with [`Facts::with_nozzle`] to ask for
    /// another than the installed one.
    pub fn facts(&self, printer: &PresetKey, tool: Option<u32>) -> Result<Facts, ChainError> {
        self.facts_with(printer, &Installed::default(), tool)
    }

    /// As [`facts`](Self::facts), with other parts than the preset says. Fields that are empty are those of the preset: its
    /// `[installed]`, or what the model comes with, which can depend on the diameter.
    pub fn facts_with(
        &self,
        printer: &PresetKey,
        installed: &Installed,
        tool: Option<u32>,
    ) -> Result<Facts, ChainError> {
        fn at<T: Clone>(own: &[T], preset: &[T], index: usize) -> Option<T> {
            let list = if own.is_empty() { preset } else { own };
            list.get(index).or(list.first()).cloned()
        }
        let found = self.expect(Kind::Printer, printer, None)?;
        let mut facts = Facts { printer: self.names(found)?, tool, ..Facts::default() };
        let index = tool.map_or(0, |tool| tool.saturating_sub(1) as usize);
        let Section::Printer(printer) = self.summary(found)?.section else { return Ok(facts) };
        let preset = &printer.installed;
        facts.nozzle = at(&installed.nozzle, &preset.nozzle, index)
            .or(printer.default_nozzle)
            .or(printer.nozzles.first().copied());
        let flow = at(&installed.nozzle_flow, &preset.nozzle_flow, index);
        let usual = |printer: &PrinterSection| Some(printer.nozzle_flows.first()?.clone());
        let standard = || Some("standard".to_owned());
        facts.nozzle_flow = flow.clone().or_else(|| usual(&printer)).or_else(standard);
        let printer = self.printer(found, &facts)?;
        // Some diameters only come with another flow than the others.
        facts.nozzle_flow = flow.or_else(|| usual(&printer)).or_else(standard);
        // As does what a nozzle is made of.
        facts.nozzle_material = at(&installed.nozzle_material, &preset.nozzle_material, index);
        let printer = if facts.nozzle_material.is_none() {
            let printer = self.printer(found, &facts)?;
            facts.nozzle_material = at(&[], &printer.default_nozzle_material, index);
            printer
        } else {
            self.printer(found, &facts)?
        };
        facts.tags = printer.tags.unwrap_or_default();
        let settings = self.chain(Kind::Printer, &found.key())?.resolve(&facts);
        facts.extruder =
            extruder_type(rslicer_config::Lookup::value(&settings, keys::EXTRUDER_TYPE.id), index);
        Ok(facts)
    }
}

pub(crate) fn extruder_type(value: Option<&Value>, index: usize) -> Option<String> {
    let Value::Enums(list) = value.unwrap_or(keys::EXTRUDER_TYPE.id.default_value()) else { return None };
    let value: EnumValue = list.get(index).or(list.first()).copied().flatten()?;
    Some(crate::options::word(value).into())
}
