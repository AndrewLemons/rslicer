//! The result of the conversion: what the files of the new library will say.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use rslicer_config::{ConfigEnum, OptionId, Value};

use crate::kind::Kind;
use crate::profiles::AssetId;

/// The key of a preset within its kind, such as `bambu/pla-basic`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Id(pub String);

impl Id {
    /// The segment before the first `/`.
    pub fn brand(&self) -> &str {
        self.0.split('/').next().unwrap_or(&self.0)
    }
}

impl fmt::Display for Id {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Conditions that must all hold. An empty list holds always; in a list, one value must match.
///
/// Diameters are in micrometres, so that they can be compared.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Facts {
    pub printer: Vec<Id>,
    pub nozzle: Vec<u32>,
    pub nozzle_flow: Vec<Flow>,
    pub extruder: Vec<Extruder>,
    /// Counted from one.
    pub tool: Vec<u8>,
    pub mode: Vec<Mode>,
    /// What the nozzle is made of, in the words of files.
    pub nozzle_material: Vec<&'static str>,
    /// Only for filaments, and only for where they are offered: the processes they are made for.
    pub process: Vec<Id>,
}

impl Facts {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// The number of facts that are tested.
    pub fn len(&self) -> usize {
        let used = [
            !self.printer.is_empty(),
            !self.nozzle.is_empty(),
            !self.nozzle_flow.is_empty(),
            !self.extruder.is_empty(),
            !self.tool.is_empty(),
            !self.mode.is_empty(),
            !self.process.is_empty(),
            !self.nozzle_material.is_empty(),
        ];
        used.into_iter().filter(|used| *used).count()
    }
}

/// The melt zone of a nozzle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Flow {
    Standard,
    High,
    E3dHigh,
    TpuHigh,
    ExtraHigh,
}

impl Flow {
    pub const ALL: [Self; 5] = [Self::Standard, Self::High, Self::E3dHigh, Self::TpuHigh, Self::ExtraHigh];

    pub fn name(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::High => "high",
            Self::E3dHigh => "e3d_high",
            Self::TpuHigh => "tpu_high",
            Self::ExtraHigh => "extra_high",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Extruder {
    DirectDrive,
    Bowden,
}

impl Extruder {
    pub fn name(self) -> &'static str {
        match self {
            Self::DirectDrive => "direct_drive",
            Self::Bowden => "bowden",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Mode {
    Normal,
    Quiet,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Quiet => "quiet",
        }
    }
}

/// Settings, each with its value for a single tool, nozzle and mode: lists of values per tool hold one element.
///
/// The value `nil` in such a list takes back what a parent sets, so that the printer's value applies.
pub type Settings = BTreeMap<OptionId, Value>;

/// A `[[when]]` table.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct When {
    pub facts: Facts,
    pub settings: Settings,
    /// For printers: fields of the `[printer]` section that are different here.
    pub nozzle_flows: Option<Vec<Flow>>,
    pub default: Option<DefaultPresets>,
    pub model: Option<String>,
    pub nozzle_materials: Option<Vec<&'static str>>,
}

/// A preset of the new library.
#[derive(Clone, Debug)]
pub struct NewPreset {
    pub kind: Kind,
    pub id: Id,
    pub name: String,
    pub extends: Option<Id>,
    pub is_abstract: bool,
    pub description: String,
    pub formerly: Vec<Id>,
    /// The preset that this one stands in for where both are offered.
    pub replaces: Option<Id>,
    /// Where the preset is offered: any of these. Empty for everywhere.
    pub offered: Vec<Facts>,
    pub settings: Settings,
    pub when: Vec<When>,
    pub section: Section,
}

/// The table named after the kind.
#[derive(Clone, Debug)]
pub enum Section {
    None,
    Printer(Box<PrinterSection>),
    Filament(FilamentSection),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PrinterSection {
    /// As people write it.
    pub maker: String,
    /// What Orca calls the model, if that is not the maker and the name.
    pub model: Option<String>,
    /// How many tools it has. Each takes a nozzle and a filament of its own.
    pub tools: u8,
    /// Diameters that can be installed, in micrometres.
    pub nozzles: Vec<u32>,
    pub default_nozzle: u32,
    /// For printers whose tools have different nozzles: the diameter in each. `nozzles` then holds that of the first
    /// tool, which stands for all where a setting is not per tool.
    pub tool_nozzles: Vec<u32>,
    /// The first one is mounted when the printer is new.
    pub nozzle_flows: Vec<Flow>,
    pub tags: Vec<String>,
    pub image: Option<AssetId>,
    pub bed: Bed,
    /// What the nozzle that it comes with is made of: one for all tools, or one for each. Empty if Orca does not say.
    pub nozzle_materials: Vec<&'static str>,
    pub hotend: Option<AssetId>,
    /// How such a printer is usually reached.
    pub host: Option<&'static str>,
    pub default: DefaultPresets,
    /// Filaments to put on the list of a new printer.
    pub starter_filaments: Vec<Id>,
    /// Printers whose G-code this one can print, given the same nozzle.
    pub runs_gcode_of: Vec<Id>,
    /// What the printer calls itself on the network, by brand.
    pub codes: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Bed {
    pub model: Option<AssetId>,
    pub texture: Option<AssetId>,
    /// Build plates that do not go with the printer.
    pub unsupported_plates: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DefaultPresets {
    pub process: Option<Id>,
    /// One for all tools, or one for each.
    pub filaments: Vec<Id>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FilamentSection {
    /// What a spool's tag or a changer reports, by brand.
    pub codes: BTreeMap<String, String>,
}

/// What a preset of Orca has become.
#[derive(Clone, Debug, PartialEq)]
pub struct Interop {
    pub kind: Kind,
    /// Its name in Orca.
    pub name: String,
    /// Names it had in earlier versions.
    pub old_names: Vec<String>,
    pub id: Id,
    /// The circumstances in which the new preset is this one of Orca: any of these. Empty for always.
    pub facts: Vec<Facts>,
    /// The id by which printers of Bambu Lab know the settings of a filament.
    pub setting_id: Option<String>,
}

/// The whole library.
#[derive(Clone, Debug)]
pub struct NewLibrary {
    /// By kind and id.
    pub presets: Vec<NewPreset>,
    pub interop: Vec<Interop>,
    /// Names that only presets of Orca itself extend, with the base that takes their place.
    pub bases: BTreeMap<(Kind, String), Id>,
    /// Orca's printer models, for `printer_model` in projects.
    pub models: BTreeMap<String, Id>,
    /// Orca's filament ids, for `filament_ids` in projects. Makers tune filaments of others under the same id.
    pub filament_ids: BTreeMap<String, BTreeSet<Id>>,
}

/// How files write a choice.
pub fn word<E: ConfigEnum>(value: E) -> &'static str {
    value.canonical()
}
