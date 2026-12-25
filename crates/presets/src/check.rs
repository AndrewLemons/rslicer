//! Finds what is wrong with preset files and libraries, or could be better.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::path::Path;

use rayon::prelude::*;
use rslicer_config::{OptionId, Value};

use crate::facts::{Conditions, contains_diameter};
use crate::file::PresetFile;
use crate::index::usual_path;
use crate::libraries::{ChainError, Found, Libraries};
use crate::library::{FileProblem, Library, LibraryError, files_below, is_asset_path};
use crate::manifest::MANIFEST;
use crate::names::{Kind, LibraryId, PresetId, PresetKey, Reference, folder as kind_folder};
use crate::options;
use crate::preset::{ProblemKind, Section, Stated};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Severity {
    /// It works, but something in it is of no use.
    Hint,
    /// It works, but probably not as intended.
    Warning,
    /// Something in it cannot be used.
    Error,
}

impl fmt::Display for Severity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Hint => "hint",
            Self::Warning => "warning",
            Self::Error => "error",
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Finding {
    pub file: String,
    /// Counted from 1.
    pub line: u32,
    pub kind: FindingKind,
}

impl Finding {
    pub fn severity(&self) -> Severity {
        self.kind.severity()
    }
}

impl fmt::Display for Finding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}: {}: {}", self.file, self.line, self.severity(), self.kind)
    }
}

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum FindingKind {
    /// The text says all, with file and line.
    #[error("{0}")]
    Unreadable(String),
    #[error("{0}")]
    Problem(ProblemKind),
    #[error("this file belongs at `{expected}`")]
    Misplaced { expected: String },
    #[error("`{id}` is also the id of {other}, which is used instead")]
    DuplicateId { id: PresetId, other: String },
    #[error("`{id}` cannot be a former id: it is that of {other}")]
    FormerIdTaken { id: PresetId, other: String },
    #[error("the name is empty")]
    EmptyName,
    #[error("the file has schema {found}, but its library has {library}")]
    OtherSchema { found: u32, library: u32 },
    #[error("the file has schema {found}, which is newer than what this version knows ({known})")]
    NewerSchema { found: u32, known: u32 },
    #[error("the file has schema {found}; saving it brings it to {known}")]
    OlderSchema { found: u32, known: u32 },
    #[error("`{field}`: there is no {kind} `{to}`")]
    Dangling { field: &'static str, kind: Kind, to: PresetKey },
    #[error("`{field}`: `{to}` is a {found}, not a {kind}")]
    WrongKind { field: &'static str, kind: Kind, found: Kind, to: PresetKey },
    #[error("`{field}`: the library `{library}` is not listed under [dependencies] of {MANIFEST}")]
    Undeclared { field: &'static str, library: LibraryId },
    #[error("`{field}`: the library `{library}` is not here, so this was not checked")]
    LibraryAbsent { field: &'static str, library: LibraryId },
    #[error("`{field}`: `{old}` is called `{new}` now")]
    Renamed { field: &'static str, old: PresetId, new: PresetId },
    #[error("{0}")]
    Cycle(String),
    #[error("`{name}` has this value already without it")]
    Redundant { name: String },
    #[error("this table never matches: its `{fact}` contradicts that of [for]")]
    Contradiction { fact: &'static str },
    #[error("this table matches none of the printers and nozzles that are known")]
    NoPrinter,
    #[error("this table has no settings")]
    EmptyWhen,
    #[error("`{fact}`: this version does not know `{word}`; known are {}", .known.join(", "))]
    UnknownWord { fact: &'static str, word: String, known: Vec<&'static str> },
    #[error("only printer presets can ask for a `mode`")]
    ModeOutsidePrinter,
    #[error("[for] says for which printers a preset is; it means nothing in the preset of a printer")]
    ForInPrinter,
    #[error("the default nozzle of {0} mm is not among `nozzles`")]
    DefaultNozzle(f64),
    #[error("`{field}`: `{to}` is not offered for this printer with its default nozzle")]
    DefaultNotOffered { field: &'static str, to: PresetKey },
    #[error("`{field}`: `{path}` must be a path below `assets/`")]
    BadAssetPath { field: &'static str, path: String },
    #[error("`{field}`: the library has no file `{path}`")]
    MissingAsset { field: &'static str, path: String },
}

impl FindingKind {
    pub fn severity(&self) -> Severity {
        match self {
            Self::Problem(problem) if problem.is_unknown() => Severity::Warning,
            Self::Unreadable(_)
            | Self::Problem(_)
            | Self::DuplicateId { .. }
            | Self::Misplaced { .. }
            | Self::FormerIdTaken { .. }
            | Self::EmptyName
            | Self::OtherSchema { .. }
            | Self::Dangling { .. }
            | Self::WrongKind { .. }
            | Self::Undeclared { .. }
            | Self::Cycle(_)
            | Self::BadAssetPath { .. }
            | Self::MissingAsset { .. } => Severity::Error,
            Self::NewerSchema { .. }
            | Self::LibraryAbsent { .. }
            | Self::Contradiction { .. }
            | Self::NoPrinter
            | Self::UnknownWord { .. }
            | Self::ModeOutsidePrinter
            | Self::ForInPrinter
            | Self::DefaultNozzle(_)
            | Self::DefaultNotOffered { .. } => Severity::Warning,
            Self::OlderSchema { .. } | Self::Renamed { .. } | Self::Redundant { .. } | Self::EmptyWhen => {
                Severity::Hint
            }
        }
    }
}

/// Checks a single file, such as one that was mailed. `home` is the library that its references mean.
pub fn check_file(file: &PresetFile, home: &LibraryId, libraries: &Libraries) -> Vec<Finding> {
    let printers = Printers::new(libraries);
    let mut check = Check { file, home, libraries, printers: &printers, findings: Vec::new() };
    check.run();
    sorted(check.findings)
}

/// Checks a library folder with all its files. `libraries` are the others that it may name.
pub fn check_library(folder: &Path, libraries: &Libraries) -> Result<Vec<Finding>, LibraryError> {
    let library = match Library::open_folder(folder) {
        Err(LibraryError::Manifest(crate::file::FileError::Parse(error))) => {
            let kind = FindingKind::Unreadable(error.reason.to_string());
            return Ok(vec![Finding { file: error.file.to_string(), line: error.line, kind }]);
        }
        other => other?,
    };
    let manifest_file = folder.join(MANIFEST).to_string_lossy().into_owned();
    let mut findings = Vec::new();
    for problem in library.manifest_problems() {
        let kind = FindingKind::Problem(problem.kind.clone());
        findings.push(Finding { file: manifest_file.clone(), line: problem.line, kind });
    }
    let schema = library.manifest().schema;
    if let Some(kind) = schema_finding(schema) {
        findings.push(Finding { file: manifest_file, line: 1, kind });
    }
    findings.extend(library.problems().iter().map(|problem| match problem {
        FileProblem::Unreadable(crate::file::FileError::Parse(error)) => Finding {
            file: error.file.to_string(),
            line: error.line,
            kind: FindingKind::Unreadable(error.reason.to_string()),
        },
        FileProblem::Unreadable(error) => {
            let (crate::file::FileError::Read { path, .. }
            | crate::file::FileError::Write { path, .. }
            | crate::file::FileError::TooLarge { path }) = error
            else {
                unreachable!("handled above")
            };
            let kind = FindingKind::Unreadable(error.to_string());
            Finding { file: path.to_string_lossy().into_owned(), line: 1, kind }
        }
        FileProblem::Duplicate { file, other, id, .. } => {
            let kind = FindingKind::DuplicateId { id: id.clone(), other: other.clone() };
            Finding { file: file.clone(), line: 1, kind }
        }
    }));

    let mut libraries = libraries.clone();
    let home = library.id().clone();
    let mut names = former_ids(&library);
    libraries.insert(library);
    let printers = Printers::new(&libraries);
    let mut files = Vec::new();
    for kind in Kind::ALL {
        files.extend(files_below(folder, kind_folder(kind))?);
    }
    files.retain(|(name, _)| name.ends_with(".toml"));
    let of_files: Vec<Vec<Finding>> = files
        .par_iter()
        .map(|(name, path)| {
            // Those that cannot be read are reported above.
            let Ok(file) = PresetFile::read(path) else { return Vec::new() };
            let mut check = Check {
                file: &file,
                home: &home,
                libraries: &libraries,
                printers: &printers,
                findings: Vec::new(),
            };
            let preset = file.preset();
            let expected = usual_path(preset.kind(), &preset.id);
            if *name != expected {
                check.at("id", FindingKind::Misplaced { expected });
            }
            if preset.schema != schema {
                check.at("schema", FindingKind::OtherSchema { found: preset.schema, library: schema });
            }
            check.run();
            check.findings
        })
        .collect();
    findings.extend(of_files.into_iter().flatten());
    findings.append(&mut names);
    Ok(sorted(findings))
}

fn sorted(mut findings: Vec<Finding>) -> Vec<Finding> {
    findings.sort_by(|a, b| (&a.file, a.line).cmp(&(&b.file, b.line)));
    findings
}

fn schema_finding(found: u32) -> Option<FindingKind> {
    let known = rslicer_config::SCHEMA;
    match found.cmp(&known) {
        std::cmp::Ordering::Less => Some(FindingKind::OlderSchema { found, known }),
        std::cmp::Ordering::Equal => None,
        std::cmp::Ordering::Greater => Some(FindingKind::NewerSchema { found, known }),
    }
}

/// Finds former ids that lead to something else or to several presets.
fn former_ids(library: &Library) -> Vec<Finding> {
    let mut owners: BTreeMap<(Kind, &PresetId), &crate::Entry> =
        library.entries().iter().map(|entry| ((entry.kind(), &entry.id), entry)).collect();
    let mut findings = Vec::new();
    for entry in library.entries() {
        for former in &entry.formerly {
            let owner = owners.entry((entry.kind(), former)).or_insert(entry);
            if !std::ptr::eq(*owner, entry) || *former == entry.id {
                let file = library.file_name(entry);
                let line = PresetFile::read(Path::new(&file)).map_or(1, |file| mark(&file, "formerly"));
                let other = library.file_name(owner);
                findings.push(Finding {
                    file,
                    line,
                    kind: FindingKind::FormerIdTaken { id: former.clone(), other },
                });
            }
        }
    }
    findings
}

/// The line of a field.
fn mark(file: &PresetFile, field: &str) -> u32 {
    file.marks().iter().find(|(name, _)| *name == field).map_or(1, |(_, line)| *line)
}

/// What is known about all printers, to tell whether conditions can hold.
struct Printers(Vec<Candidate>);

struct Candidate {
    names: Vec<PresetKey>,
    nozzles: Vec<f64>,
    flows: Vec<String>,
    tags: Vec<String>,
}

impl Printers {
    fn new(libraries: &Libraries) -> Self {
        let candidate = |found: Found| {
            let Section::Printer(section) = libraries.summary(found).ok()?.section else { return None };
            Some(Candidate {
                names: libraries.names(found).ok()?,
                nozzles: section.nozzles,
                flows: section.nozzle_flows,
                tags: section.tags.unwrap_or_default(),
            })
        };
        Self(libraries.all(Kind::Printer).filter_map(candidate).collect())
    }

    /// Whether a printer fulfils all of these.
    fn have(&self, conditions: &[&Conditions], home: &LibraryId) -> bool {
        self.0.iter().any(|printer| {
            let is_named = |c: &&Conditions| {
                c.printer.is_empty()
                    || c.printer.iter().any(|one| printer.names.iter().any(|key| one.means(home, key)))
            };
            let takes_nozzle = |nozzle: &f64| {
                conditions.iter().all(|c| c.nozzle.is_empty() || contains_diameter(&c.nozzle, *nozzle))
            };
            let takes_flow = |flow: &String| {
                conditions.iter().all(|c| c.nozzle_flow.is_empty() || c.nozzle_flow.contains(flow))
            };
            // Printers that do not say what fits them may take anything.
            conditions.iter().all(is_named)
                && (printer.nozzles.is_empty() || printer.nozzles.iter().any(takes_nozzle))
                && (printer.flows.is_empty() || printer.flows.iter().any(takes_flow))
                && conditions.iter().all(|c| c.tags.iter().all(|tag| printer.tags.contains(tag)))
        })
    }
}

/// The fact that two tables contradict each other in.
fn contradiction(a: &Conditions, b: &Conditions) -> Option<&'static str> {
    fn differ<T: PartialEq>(a: &[T], b: &[T]) -> bool {
        !a.is_empty() && !b.is_empty() && !a.iter().any(|one| b.contains(one))
    }
    let nozzles = !a.nozzle.is_empty()
        && !b.nozzle.is_empty()
        && !a.nozzle.iter().any(|nozzle| contains_diameter(&b.nozzle, *nozzle));
    [
        ("nozzle", nozzles),
        ("nozzle_flow", differ(&a.nozzle_flow, &b.nozzle_flow)),
        ("extruder", differ(&a.extruder, &b.extruder)),
        ("tool", differ(&a.tool, &b.tool)),
        ("mode", differ(&a.mode, &b.mode)),
    ]
    .into_iter()
    .find_map(|(fact, differs)| differs.then_some(fact))
}

struct Check<'a> {
    file: &'a PresetFile,
    home: &'a LibraryId,
    libraries: &'a Libraries,
    printers: &'a Printers,
    findings: Vec<Finding>,
}

impl Check<'_> {
    fn add(&mut self, line: u32, kind: FindingKind) {
        // Values that no file states have no line.
        self.findings.push(Finding { file: self.file.file().into(), line: line.max(1), kind });
    }

    fn at(&mut self, field: &str, kind: FindingKind) {
        self.add(mark(self.file, field), kind);
    }

    fn run(&mut self) {
        let preset = self.file.preset();
        let kind = preset.kind();
        for problem in &preset.problems {
            let mut problem = problem.clone();
            if let ProblemKind::UnknownSetting { name, similar } = &mut problem.kind {
                *similar = options::similar(kind, name);
            }
            self.add(problem.line, FindingKind::Problem(problem.kind));
        }
        if let Some(finding) = schema_finding(preset.schema) {
            self.at("schema", finding);
        }
        if preset.name.trim().is_empty() {
            self.at("name", FindingKind::EmptyName);
        }
        self.parent();
        self.conditions();
        if let Section::Printer(_) = &preset.section {
            self.printer();
        }
    }

    /// Checks a reference and returns what it leads to.
    fn reference(
        &mut self,
        field: &'static str,
        line: u32,
        kind: Kind,
        reference: &Reference,
    ) -> Option<Found<'_>> {
        let to = reference.within(self.home);
        let home = self.libraries.get(self.home);
        if home.is_some_and(|home| !home.manifest().may_name(&to.library)) {
            self.add(line, FindingKind::Undeclared { field, library: to.library.clone() });
        }
        let libraries = self.libraries;
        let Some(library) = libraries.get(&to.library) else {
            self.add(line, FindingKind::LibraryAbsent { field, library: to.library });
            return None;
        };
        if let Some(found) = libraries.find(kind, &to) {
            let new = &found.entry().id;
            if *new != to.id {
                self.add(line, FindingKind::Renamed { field, old: to.id, new: new.clone() });
            }
            return Some(found);
        }
        let other = Kind::ALL.into_iter().find(|kind| library.find(*kind, &to.id).is_some());
        self.add(
            line,
            match other {
                Some(found) => FindingKind::WrongKind { field, kind, found, to },
                None => FindingKind::Dangling { field, kind, to },
            },
        );
        None
    }

    fn parent(&mut self) {
        let preset = self.file.preset();
        let mut before = Known::default();
        if let Some(parent) = &preset.extends {
            let line = mark(self.file, "extends");
            self.reference("extends", line, preset.kind(), parent);
            let own = PresetKey { library: self.home.clone(), id: preset.id.clone() };
            // Mistakes further up are reported for the files that have them.
            match self.libraries.chain(preset.kind(), &parent.within(self.home)) {
                Ok(chain) => {
                    for (_, preset) in chain.presets() {
                        preset.settings.iter().for_each(|stated| _ = before.state(stated, false));
                        let when = preset.when.iter().flat_map(|when| &when.settings);
                        when.for_each(|stated| _ = before.state(stated, true));
                    }
                }
                Err(error @ ChainError::Cycle(_)) => {
                    if matches!(&error, ChainError::Cycle(keys) if keys.contains(&own)) {
                        self.add(line, FindingKind::Cycle(error.to_string()));
                    }
                    return;
                }
                Err(_) => return,
            }
        }
        let own = preset.settings.iter().map(|stated| (stated, false));
        let own =
            own.chain(preset.when.iter().flat_map(|when| when.settings.iter().map(|stated| (stated, true))));
        for (stated, is_conditional) in own {
            if before.state(stated, is_conditional) {
                let name = stated.id.name().into();
                self.add(stated.line, FindingKind::Redundant { name });
            }
        }
    }

    fn conditions(&mut self) {
        let preset = self.file.preset();
        let is_printer = preset.kind() == Kind::Printer;
        let line = mark(self.file, "for");
        let anything = Conditions::default();
        let offered_for = match &preset.offered_for {
            Some(_) if is_printer => {
                self.add(line, FindingKind::ForInPrinter);
                &anything
            }
            Some(conditions) => {
                if self.facts("for.printer", line, conditions)
                    && !self.printers.have(&[conditions], self.home)
                {
                    self.add(line, FindingKind::NoPrinter);
                }
                conditions
            }
            None => &anything,
        };
        // The tables of a printer are for itself and what extends it.
        let own = Conditions { printer: vec![preset.id.clone().into()], ..Conditions::default() };
        let own = if is_printer { &own } else { &anything };
        let own_key = own.printer.first().map(|own| own.within(self.home));
        let is_listed = own_key.is_none_or(|key| self.libraries.find(Kind::Printer, &key).is_some());
        for when in &preset.when {
            if when.settings.is_empty() {
                self.add(when.line, FindingKind::EmptyWhen);
            }
            let can_tell = self.facts("when.printer", when.line, &when.conditions);
            if let Some(fact) = contradiction(offered_for, &when.conditions) {
                self.add(when.line, FindingKind::Contradiction { fact });
            } else if can_tell
                && is_listed
                && !self.printers.have(&[offered_for, own, &when.conditions], self.home)
            {
                self.add(when.line, FindingKind::NoPrinter);
            }
        }
    }

    /// Checks a table by itself, and returns whether enough is known to look for printers it matches.
    fn facts(&mut self, field: &'static str, line: u32, conditions: &Conditions) -> bool {
        let mut can_tell = conditions.not_understood.is_empty() && !self.printers.0.is_empty();
        for printer in &conditions.printer {
            can_tell &= self.reference(field, line, Kind::Printer, printer).is_some();
        }
        let words = [
            ("nozzle_flow", &conditions.nozzle_flow, options::NOZZLE_FLOWS),
            ("extruder", &conditions.extruder, options::EXTRUDERS),
            ("mode", &conditions.mode, &["normal", "quiet"]),
        ];
        for (fact, stated, known) in words {
            for word in stated.iter().filter(|word| !known.contains(&word.as_str())) {
                self.add(line, FindingKind::UnknownWord { fact, word: word.clone(), known: known.to_vec() });
            }
        }
        if !conditions.mode.is_empty() && self.file.preset().kind() != Kind::Printer {
            self.add(line, FindingKind::ModeOutsidePrinter);
        }
        can_tell
    }

    fn printer(&mut self) {
        let preset = self.file.preset();
        let Section::Printer(section) = &preset.section else { return };
        let assets = [
            ("printer.image", &section.image),
            ("printer.bed.model", &section.bed.model),
            ("printer.bed.texture", &section.bed.texture),
        ];
        for (field, path) in assets {
            let Some(path) = path else { continue };
            let folder = self.libraries.get(self.home).and_then(|library| library.folder());
            if !is_asset_path(path) {
                self.at(field, FindingKind::BadAssetPath { field, path: path.clone() });
            } else if folder.is_some_and(|folder| !folder.join(path).is_file()) {
                self.at(field, FindingKind::MissingAsset { field, path: path.clone() });
            }
        }

        let own = PresetKey { library: self.home.clone(), id: preset.id.clone() };
        let inherited =
            self.libraries.find(Kind::Printer, &own).and_then(|own| self.libraries.summary(own).ok());
        let nozzles = match &inherited {
            Some(crate::Summary { section: Section::Printer(all), .. }) => &all.nozzles,
            _ => &section.nozzles,
        };
        if let Some(nozzle) = section.default_nozzle
            && !nozzles.is_empty()
            && !contains_diameter(nozzles, nozzle)
        {
            self.at("printer.default_nozzle", FindingKind::DefaultNozzle(nozzle));
        }

        let facts = self.libraries.facts(&own, None).ok();
        let process =
            section.default.process.iter().map(|one| ("printer.default.process", Kind::Process, one));
        let filaments = section.default.filaments.iter();
        let filaments = filaments.map(|one| ("printer.default.filaments", Kind::Filament, one));
        for (field, kind, reference) in process.chain(filaments) {
            let line = mark(self.file, field);
            let Some(found) = self.reference(field, line, kind, reference) else { continue };
            if facts.as_ref().is_some_and(|facts| !found.is_offered(facts)) {
                let to = found.key();
                self.add(line, FindingKind::DefaultNotOffered { field, to });
            }
        }
    }
}

/// The values that settings have before a statement, as far as they do not depend on the printer.
#[derive(Default)]
struct Known(HashMap<OptionId, (Value, bool)>);

impl Known {
    /// Notes a statement, and returns whether it changes nothing for any printer.
    fn state(&mut self, stated: &Stated, is_conditional: bool) -> bool {
        match self.0.get_mut(&stated.id) {
            Some((known, true)) if *known == stated.value => true,
            Some((_, is_certain)) if is_conditional => {
                *is_certain = false;
                false
            }
            _ => {
                self.0.insert(stated.id, (stated.value.clone(), !is_conditional));
                false
            }
        }
    }
}
