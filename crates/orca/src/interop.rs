//! What OrcaSlicer and Bambu Studio call the presets of the official library: `library/interop/orca.toml`.
//!
//! One of our presets stands for many of Orca's, which has one for each printer or nozzle. So a name of theirs is a preset of
//! ours with the facts under which it is that one, and the other way round a preset has a name for each set of facts.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write;
use std::sync::{Arc, OnceLock};

use rslicer_presets::{
    Conditions, Facts, Installed, Kind, Libraries, LibraryId, PresetId, PresetKey, Reference,
};
use toml_edit::{DocumentMut, Item, TableLike, Value};

/// The tables by kind.
const KINDS: [(Kind, &str); 3] =
    [(Kind::Printer, "printer"), (Kind::Filament, "filament"), (Kind::Process, "process")];

/// The names, read once when somebody asks. Only opening and saving for other programs needs them.
#[derive(Debug, Default)]
pub struct Names {
    /// By kind and name.
    presets: Vec<Known>,
    /// Earlier names, sorted, with the positions of the presets.
    former: Vec<(Kind, Box<str>, u32)>,
    /// Positions in `presets` by kind and id.
    by_id: Vec<u32>,
    bases: BTreeMap<(Kind, String), PresetId>,
    models: BTreeMap<String, PresetId>,
    filament_ids: BTreeMap<String, Vec<PresetId>>,
}

/// A preset of Orca or Bambu Studio.
#[derive(Clone, Debug, PartialEq)]
pub struct Known {
    pub kind: Kind,
    /// The current name; it may have been found by an earlier one.
    pub name: Box<str>,
    /// The preset of the official library that it became.
    pub id: PresetId,
    /// Where it is that one. One of the tables is enough, and none at all is everywhere.
    pub facts: Arc<[Conditions]>,
    /// `setting_id`, for presets that the cloud of Bambu Lab knows.
    pub setting_id: Option<Box<str>>,
}

impl Known {
    pub fn key(&self) -> PresetKey {
        official(&self.id)
    }

    pub fn holds(&self, facts: &Facts) -> bool {
        self.facts.is_empty() || self.facts.iter().any(|one| one.hold(facts, &home()))
    }

    /// The facts closest to these with which it is this preset. `None` if it is with one of these already.
    pub(crate) fn nearest(&self, libraries: &Libraries, facts: &[Facts]) -> Option<Vec<Facts>> {
        if facts.iter().any(|facts| self.holds(facts)) {
            return None;
        }
        let is_here = |table: &&Conditions| {
            let printer = Conditions { printer: table.printer.clone(), ..Conditions::default() };
            facts.iter().any(|facts| printer.hold(facts, &home()))
        };
        let here = self.facts.iter().find(is_here);
        let table = here.or(self.facts.first())?;
        let mut other = None;
        if here.is_none() {
            let installed = Installed {
                nozzle: table.nozzle.first().copied().into_iter().collect(),
                ..Installed::default()
            };
            let printer = table.printer.first()?;
            other = Some(libraries.facts_with(&official(&printer.id), &installed, None).ok()?);
        }
        let near = |facts: &Facts| {
            let mut near = other.clone().unwrap_or_else(|| facts.clone());
            near.nozzle = table.nozzle.first().copied().or(near.nozzle);
            for (fact, list) in [
                (&mut near.nozzle_flow, &table.nozzle_flow),
                (&mut near.nozzle_material, &table.nozzle_material),
                (&mut near.extruder, &table.extruder),
            ] {
                if fact.as_ref().is_none_or(|fact| !list.contains(fact)) {
                    *fact = list.first().cloned().or(fact.take());
                }
            }
            near
        };
        Some(facts.iter().map(near).collect())
    }
}

/// See [`Names::name_of`].
#[derive(Clone, Copy, Debug)]
pub struct Named<'a> {
    pub preset: &'a Known,
    /// Whether it is this very preset for this very printer, and not one that it extends or that is only similar.
    pub is_exact: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum NamesError {
    #[error(transparent)]
    Toml(#[from] toml_edit::TomlError),
    #[error("`{0}` is not as expected")]
    Shape(String),
}

fn home() -> LibraryId {
    LibraryId::new(LibraryId::OFFICIAL).expect("it is a valid id")
}

pub(crate) fn official(id: &PresetId) -> PresetKey {
    PresetKey { library: home(), id: id.clone() }
}

impl Names {
    /// The names for the official library that the program was built with.
    pub fn get() -> &'static Self {
        static NAMES: OnceLock<Names> = OnceLock::new();
        NAMES.get_or_init(|| {
            let names = Self::read(&rslicer_library::orca_names());
            names.unwrap_or_else(|error| {
                // A test reads it; without it, projects of others only have presets of their own.
                tracing::error!("the names of OrcaSlicer's presets cannot be read: {error}");
                Self::default()
            })
        })
    }

    /// Reads the file. Nothing in it spans several lines, so that each table can be read alone: all of them together would take
    /// twenty times the memory of the text.
    pub fn read(text: &str) -> Result<Self, NamesError> {
        let mut names = Self::default();
        let mut former = Vec::new();
        let mut tables = Tables::new();
        let mut rest = text;
        while !rest.is_empty() {
            let end = rest.find("\n[").map_or(rest.len(), |end| end + 1);
            names.read_table(&rest[..end], &mut former, &mut tables)?;
            rest = &rest[end..];
        }
        names.presets.sort_by(|a, b| (a.kind, &a.name).cmp(&(b.kind, &b.name)));
        names.presets.shrink_to_fit();
        let presets = &names.presets;
        names.by_id = (0..presets.len() as u32).collect();
        names.by_id.sort_by(|a, b| {
            let id = |index: &u32| (presets[*index as usize].kind, &presets[*index as usize].id);
            (id(a), a).cmp(&(id(b), b))
        });
        let position = |(kind, old, new): (Kind, Box<str>, Box<str>)| {
            Some((kind, old, names.position(kind, &new)? as u32))
        };
        let mut former: Vec<_> = former.into_iter().filter_map(position).collect();
        former.sort_unstable();
        names.former = former;
        Ok(names)
    }

    /// Reads a table with its head. `former` gets the kind, an earlier name and the current one.
    fn read_table(
        &mut self,
        text: &str,
        former: &mut Vec<(Kind, Box<str>, Box<str>)>,
        tables: &mut Tables,
    ) -> Result<(), NamesError> {
        let document: DocumentMut = text.parse()?;
        for (head, content) in document.iter() {
            let content = shape(head, content.as_table_like())?;
            if let Some((kind, _)) = KINDS.iter().find(|(_, name)| *name == head) {
                for (id, entries) in content.iter() {
                    let id = read_id(id)?;
                    for (name, entry) in shape(head, entries.as_table_like())?.iter() {
                        let entry = shape(name, entry.as_table_like())?;
                        let old = list(entry, "formerly", |value| value.as_str().map(Box::from))?;
                        former.extend(old.into_iter().map(|old| (*kind, old, name.into())));
                        self.presets.push(read_preset(*kind, &id, name, entry, tables)?);
                    }
                }
                continue;
            }
            for (name, value) in content.iter() {
                let ids = || list(content, name, |id| id.as_str()?.parse().ok());
                let id = || shape(name, ids()?.into_iter().next());
                match head {
                    "models" => _ = self.models.insert(name.to_owned(), id()?),
                    "filament_ids" => _ = self.filament_ids.insert(name.to_owned(), ids()?),
                    "bases" => {
                        let kind = KINDS.iter().find(|(_, kind)| *kind == name);
                        let (kind, _) = *shape(name, kind)?;
                        for (old, id) in shape(name, value.as_table_like())?.iter() {
                            self.bases.insert((kind, old.to_owned()), read_id(shape(old, id.as_str())?)?);
                        }
                    }
                    _ => return Err(NamesError::Shape(head.to_owned())),
                }
            }
        }
        Ok(())
    }

    fn position(&self, kind: Kind, name: &str) -> Option<usize> {
        self.presets.binary_search_by(|one| (one.kind, &*one.name).cmp(&(kind, name))).ok()
    }

    /// Finds a preset by its name now, or one that it had before.
    pub fn find(&self, kind: Kind, name: &str) -> Option<&Known> {
        let former = || {
            let index = self.former.partition_point(|(k, old, _)| (*k, &**old) < (kind, name));
            let (k, old, position) = self.former.get(index)?;
            ((*k, &**old) == (kind, name)).then_some(*position as usize)
        };
        self.presets.get(self.position(kind, name).or_else(former)?)
    }

    /// The preset of ours that comes closest to one that Orca only uses for others to inherit from.
    pub fn base(&self, kind: Kind, name: &str) -> Option<PresetKey> {
        self.bases.get(&(kind, name.to_owned())).map(official)
    }

    /// The printer for a `printer_model`.
    pub fn model(&self, name: &str) -> Option<PresetKey> {
        self.models.get(name).map(official)
    }

    /// All that Orca calls a preset of the official library.
    pub fn names(&self, kind: Kind, id: &PresetId) -> impl Iterator<Item = &Known> + use<'_> {
        let preset = |index: &u32| &self.presets[*index as usize];
        let is_before = |index: &u32| (preset(index).kind, &preset(index).id) < (kind, id);
        let start = self.by_id.partition_point(is_before);
        let id = id.clone();
        self.by_id[start..].iter().map(preset).take_while(move |one| one.kind == kind && one.id == id)
    }

    /// The ids of filaments in projects (`filament_ids`) that the presets of the library have.
    pub fn filament_ids(&self) -> impl Iterator<Item = (&str, &[PresetId])> {
        self.filament_ids.iter().map(|(orca, ids)| (&**orca, &**ids))
    }

    /// What a preset is called for a printer. Those of other libraries go by the nearest official one that they extend, which
    /// `is_exact` tells apart. `None` if there is none.
    pub fn name_of(
        &self,
        libraries: &Libraries,
        kind: Kind,
        key: &PresetKey,
        facts: &Facts,
    ) -> Option<Named<'_>> {
        let found = libraries.find(kind, key)?;
        let line = libraries.ancestry(found).ok()?;
        line.iter().enumerate().filter(|(_, one)| one.library.id().as_str() == LibraryId::OFFICIAL).find_map(
            |(index, one)| {
                let all: Vec<&Known> = self.names(kind, &one.entry().id).collect();
                if let Some(preset) = all.iter().find(|preset| preset.holds(facts)) {
                    return Some(Named { preset, is_exact: index == 0 });
                }
                // Orca has none for this nozzle. One for the same printer is closer than any other.
                let is_same_printer = |preset: &&&Known| {
                    let is_it = |table: &Conditions| {
                        let table = Conditions { printer: table.printer.clone(), ..Conditions::default() };
                        table.hold(facts, &home())
                    };
                    preset.facts.iter().any(is_it)
                };
                let preset = all.iter().find(is_same_printer).or(all.first())?;
                Some(Named { preset, is_exact: false })
            },
        )
    }
}

fn read_id(id: &str) -> Result<PresetId, NamesError> {
    id.parse().map_err(|_| NamesError::Shape(id.to_owned()))
}

/// Facts by their text. Most presets are for the same printers as many others.
type Tables = HashMap<String, Arc<[Conditions]>>;

fn read_preset(
    kind: Kind,
    id: &PresetId,
    name: &str,
    entry: &dyn TableLike,
    tables: &mut Tables,
) -> Result<Known, NamesError> {
    let mut text = if kind == Kind::Printer { id.to_string() } else { String::new() };
    for (key, value) in entry.iter().filter(|(key, _)| !["formerly", "setting"].contains(key)) {
        _ = write!(text, " {key}={value}");
    }
    let facts = match tables.get(&text) {
        Some(known) => known.clone(),
        None => tables.entry(text).or_insert(read_tables(kind, id, name, entry)?).clone(),
    };
    Ok(Known {
        kind,
        name: name.into(),
        id: id.clone(),
        facts,
        setting_id: entry.get("setting").and_then(Item::as_str).map(Into::into),
    })
}

fn read_tables(
    kind: Kind,
    id: &PresetId,
    name: &str,
    entry: &dyn TableLike,
) -> Result<Arc<[Conditions]>, NamesError> {
    let mut facts = match entry.get("any") {
        Some(any) => {
            let any = shape(name, any.as_array())?.iter();
            any.map(|one| read_facts(shape(name, one.as_inline_table())?)).collect()
        }
        None => read_facts(entry).map(|facts| vec![facts]),
    }?;
    if kind == Kind::Printer {
        facts.iter_mut().for_each(|facts| facts.printer = vec![id.clone().into()]);
    }
    facts.retain(|facts| *facts != Conditions::default());
    Ok(facts.into())
}

fn read_facts(table: &dyn TableLike) -> Result<Conditions, NamesError> {
    let id = |value: &Value| value.as_str()?.parse::<Reference>().ok();
    let word = |value: &Value| value.as_str().map(str::to_owned);
    Ok(Conditions {
        printer: list(table, "printer", id)?,
        nozzle: list(table, "nozzle", Value::as_float)?,
        nozzle_flow: list(table, "nozzle_flow", word)?,
        nozzle_material: list(table, "nozzle_material", word)?,
        extruder: list(table, "extruder", word)?,
        tool: list(table, "tool", |value| value.as_integer()?.try_into().ok())?,
        mode: list(table, "mode", word)?,
        process: list(table, "process", id)?,
        ..Conditions::default()
    })
}

fn shape<T>(name: &str, value: Option<T>) -> Result<T, NamesError> {
    value.ok_or_else(|| NamesError::Shape(name.to_owned()))
}

/// A list, or a single value in place of a list with one element.
fn list<T>(
    table: &dyn TableLike,
    name: &str,
    read: impl Fn(&Value) -> Option<T>,
) -> Result<Vec<T>, NamesError> {
    match table.get(name).and_then(Item::as_value) {
        None => Ok(Vec::new()),
        Some(Value::Array(list)) => shape(name, list.iter().map(&read).collect()),
        Some(one) => Ok(vec![shape(name, read(one))?]),
    }
}

#[cfg(test)]
mod tests {
    use rslicer_presets::Installed;

    use super::*;

    #[test]
    fn every_name_leads_to_a_preset_of_the_library_and_back() {
        let text = rslicer_library::orca_names();
        let started = std::time::Instant::now();
        let names = Names::read(&text).unwrap();
        println!("{} names in {:?}", names.presets.len(), started.elapsed());
        assert!(names.presets.len() > 10_000 && names.former.len() > 5_000 && names.bases.len() > 1_000);
        let mut libraries = Libraries::new();
        libraries.insert(rslicer_library::official());
        for one in &names.presets {
            assert!(libraries.find(one.kind, &one.key()).is_some(), "{one:?}");
            assert!(names.names(one.kind, &one.id).any(|other| other == one));
        }
        for (kind, old, position) in &names.former {
            let found = names.find(*kind, old).unwrap();
            assert!(found.name == *old || *found == names.presets[*position as usize], "{old}");
        }
        for ((kind, name), id) in &names.bases {
            assert!(libraries.find(*kind, &official(id)).is_some(), "{name}");
        }
        for id in names.models.values() {
            assert!(libraries.find(Kind::Printer, &official(id)).is_some(), "{id}");
        }
        for id in names.filament_ids.values().flatten() {
            assert!(libraries.find(Kind::Filament, &official(id)).is_some(), "{id}");
        }
        // Each printer of Orca is known by its name again.
        for one in names.presets.iter().filter(|one| one.kind == Kind::Printer) {
            let installed = Installed {
                nozzle: one.facts[0].nozzle.clone(),
                nozzle_flow: one.facts[0].nozzle_flow.clone(),
                nozzle_material: one.facts[0].nozzle_material.clone(),
            };
            let facts = libraries.facts_with(&one.key(), &installed, Some(1)).unwrap();
            let named = names.name_of(&libraries, Kind::Printer, &one.key(), &facts).unwrap();
            assert!(named.is_exact && named.preset == one, "{one:?}: {named:?}");
        }
    }

    #[test]
    fn a_name_depends_on_the_printer() {
        let mut libraries = Libraries::new();
        libraries.insert(rslicer_library::official());
        let names = Names::get();
        let pla = names.find(Kind::Filament, "Bambu PLA Basic @BBL X1C").unwrap();
        assert_eq!(pla.id.as_str(), "bambu/pla-basic");
        let name = |printer: &str, nozzle: f64| {
            let printer = official(&printer.parse().unwrap());
            let facts = libraries.facts(&printer, Some(1)).unwrap().with_nozzle(nozzle);
            let named = names.name_of(&libraries, Kind::Filament, &pla.key(), &facts).unwrap();
            (named.preset.name.to_string(), named.is_exact)
        };
        assert_eq!(name("bambu/x1-carbon", 0.4), ("Bambu PLA Basic @BBL X1C".into(), true));
        assert_eq!(name("bambu/a1", 0.4), ("Bambu PLA Basic @BBL A1".into(), true));
        assert!(!name("voron/2.4-350", 0.4).1);
        assert!(names.find(Kind::Process, "no such preset").is_none());
    }

    #[test]
    fn broken_names_are_errors() {
        for text in ["[printer.\"a\"]\nb = 1", "[other]\na = \"b\"", "[models]\na = \"\"", "[models"] {
            assert!(Names::read(text).is_err(), "{text}");
        }
    }
}
