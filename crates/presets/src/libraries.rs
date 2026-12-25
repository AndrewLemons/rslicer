//! All libraries in use, and what their presets are together.

use std::sync::Arc;

use rslicer_config::{EnumValue, Value, keys};

use crate::facts::Facts;
use crate::index::{Entry, Shown};
use crate::library::{Library, LoadError};
use crate::names::{Kind, LibraryId, PresetKey};
use crate::preset::{Preset, Section, inherit_codes};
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

/// What lists show of a preset, with what it inherits.
#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    pub section: Section,
    pub shown: Shown,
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

    /// The presets to offer for a printer.
    pub fn offered<'a>(&'a self, kind: Kind, facts: &'a Facts) -> impl Iterator<Item = Found<'a>> {
        self.all(kind).filter(|found| found.is_offered(facts))
    }

    /// The presets that contain all words of a text in their name, id, brand or material, in any case.
    pub fn search<'a>(&'a self, kind: Kind, text: &str) -> impl Iterator<Item = Found<'a>> {
        let words: Vec<String> = text.split_whitespace().map(str::to_lowercase).collect();
        self.all(kind).filter(move |found| {
            let entry = found.entry();
            if entry.is_abstract {
                return false;
            }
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
        let mut summary = Summary { section: entry.section.clone(), shown: entry.shown.clone() };
        for parent in &line[1..] {
            let parent = parent.entry();
            summary.shown.inherit(&parent.shown);
            match (&mut summary.section, &parent.section) {
                (Section::Printer(own), Section::Printer(parent)) => own.inherit(parent),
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
            let is_same = |one: &&Found| std::ptr::eq(one.library, next.library) && one.index == next.index;
            let is_circle = line.iter().any(|one| is_same(&one));
            line.push(next);
            if is_circle {
                return Err(ChainError::Cycle(line.into_iter().map(Found::key).collect()));
            }
            last = next;
        }
        Ok(line)
    }

    fn expect(&self, kind: Kind, key: &PresetKey, by: Option<Found>) -> Result<Found<'_>, ChainError> {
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

    /// Everything that conditions can call a printer: its preset and all that it extends, with their former ids.
    pub(crate) fn names(&self, found: Found) -> Result<Vec<PresetKey>, ChainError> {
        let mut names = Vec::new();
        for found in self.ancestry(found)? {
            names.push(found.key());
            // Conditions may still use a former id, unless it is that of another preset by now.
            let former = found.entry().formerly.iter().filter(|id| {
                let current = found.library.find(Kind::Printer, id);
                current.is_some_and(|current| current.id == found.entry().id)
            });
            names.extend(former.map(|id| PresetKey { library: found.library.id().clone(), id: id.clone() }));
        }
        Ok(names)
    }

    /// What is known about a printer: its preset with all it extends, what is installed, and the type of its extruder.
    ///
    /// `tool` counts from 1 and is for printers with several. Change the nozzle with [`Facts::with_nozzle`] to ask for
    /// another than the installed one.
    pub fn facts(&self, printer: &PresetKey, tool: Option<u32>) -> Result<Facts, ChainError> {
        let found = self.expect(Kind::Printer, printer, None)?;
        let mut facts = Facts { printer: self.names(found)?, tool, ..Facts::default() };
        let index = tool.map_or(0, |tool| tool.saturating_sub(1) as usize);
        if let Section::Printer(printer) = self.summary(found)?.section {
            fn at<T: Clone>(list: &[T], index: usize) -> Option<T> {
                list.get(index).or(list.first()).cloned()
            }
            facts.nozzle = at(&printer.installed.nozzle, index)
                .or(printer.default_nozzle)
                .or(printer.nozzles.first().copied());
            facts.nozzle_flow = at(&printer.installed.nozzle_flow, index)
                .or(printer.nozzle_flows.first().cloned())
                .or(Some("standard".into()));
            facts.tags = printer.tags.unwrap_or_default();
        }
        let settings = self.chain(Kind::Printer, &found.key())?.resolve(&facts);
        facts.extruder =
            extruder_type(rslicer_config::Lookup::value(&settings, keys::EXTRUDER_TYPE.id), index);
        Ok(facts)
    }
}

fn extruder_type(value: Option<&Value>, index: usize) -> Option<String> {
    let Value::Enums(list) = value.unwrap_or(keys::EXTRUDER_TYPE.id.default_value()) else { return None };
    let value: EnumValue = list.get(index).or(list.first()).copied().flatten()?;
    Some(crate::options::word(value).into())
}

impl Found<'_> {
    /// Whether to offer the preset for a printer.
    pub fn is_offered(self, facts: &Facts) -> bool {
        let entry = self.entry();
        !entry.is_abstract
            && entry.offered_for.as_ref().is_none_or(|conditions| conditions.hold(facts, self.library.id()))
    }
}
