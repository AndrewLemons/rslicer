//! What a preset file says, in memory.

use std::collections::BTreeMap;
use std::fmt;

use rslicer_config::file_value::ValueError;
use rslicer_config::{OptionId, Value};
use serde::{Deserialize, Serialize};

use crate::facts::Conditions;
use crate::names::{IdError, Kind, LibraryId, PresetId, Reference};

/// Everything a preset file says.
///
/// Presets hold what their own file states. [`Chain`](crate::Chain) combines them with what they extend.
#[derive(Clone, Debug, PartialEq)]
pub struct Preset {
    pub schema: u32,
    pub id: PresetId,
    pub name: String,
    pub extends: Option<Reference>,
    /// A base that is never offered for printing.
    pub is_abstract: bool,
    pub description: String,
    /// Earlier ids of this preset.
    pub formerly: Vec<PresetId>,
    /// The preset this one stands in for wherever both are offered.
    pub replaces: Option<Reference>,
    /// `[for]` or `[[for]]`: where this is offered. One of the tables is enough, and none at all is
    /// everywhere. `None` if it is offered where the parent is.
    pub offered_for: Option<Vec<Conditions>>,
    /// The table named after the kind.
    pub section: Section,
    /// `[settings]`: what holds everywhere, in the order of the file.
    pub settings: Vec<Stated>,
    /// The `[[when]]` tables, in the order of the file.
    pub when: Vec<When>,
    /// What of the file could not be used. It is ignored, and kept when the file is edited.
    pub problems: Vec<Problem>,
}

/// A setting as stated in a file.
#[derive(Clone, Debug, PartialEq)]
pub struct Stated {
    pub id: OptionId,
    pub value: Value,
    /// Counted from 1; 0 if this was not read from a file.
    pub line: u32,
}

/// A `[[when]]` table: settings for some printers only.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct When {
    pub conditions: Conditions,
    /// `[when.printer]`: fields of a printer that differ.
    pub printer: Option<Box<PrinterSection>>,
    pub settings: Vec<Stated>,
    pub line: u32,
}

/// A place for settings in a preset.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Scope {
    /// `[settings]`
    Always,
    /// The `[[when]]` table of this index.
    When(usize),
}

/// What describes a thing but is not a setting.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Section {
    Printer(Box<PrinterSection>),
    Filament(FilamentSection),
    Process,
}

/// `[printer]` and `[installed]`. Fields that are absent are those of the parent.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PrinterSection {
    /// The maker's name as people write it, such as `Bambu Lab`.
    pub maker: Option<String>,
    /// What G-code and templates call the model, if that is not the maker with the name of the preset.
    pub model: Option<String>,
    /// Diameters that can be installed, in mm.
    pub nozzles: Vec<f64>,
    pub default_nozzle: Option<f64>,
    /// What the nozzles are made of that it comes with: one for all tools, or one for each. `[when.printer]` says where it
    /// depends on the diameter.
    pub default_nozzle_material: Vec<String>,
    pub nozzle_flows: Vec<String>,
    /// How many tools it has; one if nothing says otherwise.
    pub tools: Option<u32>,
    pub tags: Option<Vec<String>>,
    /// Path of a picture in the library.
    pub image: Option<String>,
    pub bed: Bed,
    /// Path of a model in the library, to show how much room the print head takes.
    pub hotend_model: Option<String>,
    pub default: Selection,
    /// Filaments to offer when the printer is added.
    pub starter_filaments: Option<Vec<Reference>>,
    /// Printers whose G-code this one can also print.
    pub runs_gcode_of: Option<Vec<Reference>>,
    pub unsupported_plates: Option<Vec<String>>,
    /// What the printer calls itself on the network, by maker or protocol.
    pub codes: BTreeMap<String, String>,
    /// How such a printer is usually reached, to begin with when one is added: one of [`HOST_TYPES`](crate::HOST_TYPES).
    /// Its address is no part of a preset.
    pub host_type: Option<String>,
    pub installed: Installed,
}

/// Paths in the library.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Bed {
    pub model: Option<String>,
    pub texture: Option<String>,
}

/// What to begin with on a printer.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Selection {
    pub process: Option<Reference>,
    pub filaments: Option<Vec<Reference>>,
}

/// `[installed]`: what one of the user's printers is fitted with. Printers with several tools list one for each.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Installed {
    pub nozzle: Vec<f64>,
    pub nozzle_flow: Vec<String>,
    pub nozzle_material: Vec<String>,
}

/// `[filament]`
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FilamentSection {
    /// What a spool's tag or a spool changer reports, by maker.
    pub codes: BTreeMap<String, String>,
}

impl Section {
    pub fn empty(kind: Kind) -> Self {
        match kind {
            Kind::Printer => Self::Printer(Box::default()),
            Kind::Filament => Self::Filament(FilamentSection::default()),
            Kind::Process => Self::Process,
        }
    }

    pub fn kind(&self) -> Kind {
        match self {
            Self::Printer(_) => Kind::Printer,
            Self::Filament(_) => Kind::Filament,
            Self::Process => Kind::Process,
        }
    }
}

impl PrinterSection {
    /// Takes what is absent here from `parent`.
    pub(crate) fn inherit(&mut self, parent: &Self) {
        fn list<T: Clone>(own: &mut Vec<T>, parent: &[T]) {
            if own.is_empty() {
                *own = parent.to_vec();
            }
        }
        fn one<T: Clone>(own: &mut Option<T>, parent: &Option<T>) {
            if own.is_none() {
                own.clone_from(parent);
            }
        }
        one(&mut self.maker, &parent.maker);
        one(&mut self.model, &parent.model);
        list(&mut self.nozzles, &parent.nozzles);
        one(&mut self.default_nozzle, &parent.default_nozzle);
        list(&mut self.default_nozzle_material, &parent.default_nozzle_material);
        list(&mut self.nozzle_flows, &parent.nozzle_flows);
        one(&mut self.tags, &parent.tags);
        one(&mut self.image, &parent.image);
        one(&mut self.bed.model, &parent.bed.model);
        one(&mut self.bed.texture, &parent.bed.texture);
        one(&mut self.hotend_model, &parent.hotend_model);
        one(&mut self.host_type, &parent.host_type);
        one(&mut self.default.process, &parent.default.process);
        one(&mut self.default.filaments, &parent.default.filaments);
        one(&mut self.tools, &parent.tools);
        one(&mut self.starter_filaments, &parent.starter_filaments);
        one(&mut self.runs_gcode_of, &parent.runs_gcode_of);
        one(&mut self.unsupported_plates, &parent.unsupported_plates);
        inherit_codes(&mut self.codes, &parent.codes);
        list(&mut self.installed.nozzle, &parent.installed.nozzle);
        list(&mut self.installed.nozzle_flow, &parent.installed.nozzle_flow);
        list(&mut self.installed.nozzle_material, &parent.installed.nozzle_material);
    }

    /// The same with references that name their library, so that they mean the same elsewhere.
    pub(crate) fn qualified(&self, home: &LibraryId) -> Self {
        let mut section = self.clone();
        let lists =
            [&mut section.default.filaments, &mut section.starter_filaments, &mut section.runs_gcode_of];
        let lists = lists.into_iter().flatten().flatten();
        for reference in lists.chain(&mut section.default.process) {
            reference.library.get_or_insert_with(|| home.clone());
        }
        section
    }

    /// Replaces what `other` states.
    pub(crate) fn apply(&mut self, other: Self) {
        let parent = std::mem::replace(self, other);
        self.inherit(&parent);
    }
}

pub(crate) fn inherit_codes(own: &mut BTreeMap<String, String>, parent: &BTreeMap<String, String>) {
    for (maker, code) in parent {
        own.entry(maker.clone()).or_insert_with(|| code.clone());
    }
}

impl Preset {
    /// A preset that says nothing yet.
    pub fn new(kind: Kind, id: PresetId, name: impl Into<String>) -> Self {
        Self {
            schema: rslicer_config::SCHEMA,
            id,
            name: name.into(),
            extends: None,
            is_abstract: false,
            description: String::new(),
            formerly: Vec::new(),
            replaces: None,
            offered_for: None,
            section: Section::empty(kind),
            settings: Vec::new(),
            when: Vec::new(),
            problems: Vec::new(),
        }
    }

    pub fn kind(&self) -> Kind {
        self.section.kind()
    }

    /// The settings of a scope, in the order of the file.
    pub fn stated(&self, scope: Scope) -> &[Stated] {
        match scope {
            Scope::Always => &self.settings,
            Scope::When(index) => self.when.get(index).map_or(&[], |when| &when.settings),
        }
    }
}

/// Something in a file that is not used, and why.
#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    pub line: u32,
    pub kind: ProblemKind,
}

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum ProblemKind {
    #[error("this version does not know the field `{0}`")]
    UnknownField(String),
    #[error("`{field}` must be {expected}, not {found}")]
    BadField { field: String, expected: &'static str, found: String },
    #[error("`{field}`: {error}")]
    BadId { field: String, error: IdError },
    #[error("this version does not know the fact `{0}`, so the table never matches")]
    UnknownFact(String),
    #[error("`{field}` must be {expected}, not {found}, so the table never matches")]
    BadFact { field: &'static str, expected: &'static str, found: String },
    #[error("this version does not know the setting `{name}`{}", suggestion(.similar))]
    UnknownSetting { name: String, similar: Option<String> },
    #[error("`{name}` is a setting of {}, not of a {kind} preset", places(.belongs))]
    WrongKind { name: String, kind: Kind, belongs: Vec<Kind> },
    #[error(transparent)]
    BadValue(#[from] ValueError),
    #[error("`{0}` comes from what is installed in the printer; what is written here is not used")]
    Derived(String),
    #[error("`{0}` tells how to reach a printer, which presets must not contain")]
    Connection(String),
}

impl ProblemKind {
    /// Whether a newer version may understand this, so that it need not be a mistake.
    pub fn is_unknown(&self) -> bool {
        matches!(self, Self::UnknownField(_) | Self::UnknownFact(_) | Self::UnknownSetting { .. })
    }
}

fn suggestion(similar: &Option<String>) -> String {
    similar.as_ref().map(|name| format!("; did you mean `{name}`?")).unwrap_or_default()
}

fn places(kinds: &[Kind]) -> String {
    match kinds {
        [] => "projects".into(),
        kinds => kinds.iter().map(|kind| format!("{kind} presets")).collect::<Vec<_>>().join(" and "),
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.kind)
    }
}
