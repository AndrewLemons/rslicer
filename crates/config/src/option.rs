//! The table of all options, compiled from `options/*.toml` by the build script.

use std::fmt;
use std::marker::PhantomData;
use std::sync::OnceLock;

use crate::harm::{Harm, Heats};
use crate::keys;
use crate::steps::Steps;
use crate::text;
use crate::unread::Unread;
use crate::value::{EnumInfo, Setting, Value};

/// An option. Ids are ordered like the [paths](OptionDef::path) of the options, but their numbers change between builds:
/// store names, not ids.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct OptionId(u16);

impl OptionId {
    pub(crate) const fn new(index: u16) -> Self {
        Self(index)
    }

    /// The option that has this name in OrcaSlicer: in its files, in G-code that other programs read, and in templates that
    /// people have written for it.
    pub fn from_orca_name(name: &str) -> Option<Self> {
        ORCA_NAMES.binary_search_by(|(other, _)| (*other).cmp(name)).ok().map(|i| ORCA_NAMES[i].1)
    }

    /// The option with this [path](OptionDef::path).
    pub fn from_path(path: &str) -> Option<Self> {
        OPTIONS.binary_search_by(|def| def.path.cmp(path)).ok().map(|i| Self(i as u16))
    }

    /// The setting with a name such as `retraction.length`. If filaments can override it, this is the option of the
    /// printer or process; see [`from_name_in`](Self::from_name_in). Options that are not [settings](Role::Setting) have
    /// no name to be found by.
    pub fn from_name(name: &str) -> Option<Self> {
        NAMES.binary_search_by(|(other, _)| (*other).cmp(name)).ok().map(|i| NAMES[i].1)
    }

    /// The option that a preset of this kind stores under a name.
    ///
    /// A filament that sets `retraction.length` replaces the printer's value, for which there is an option of its own.
    /// `None` if presets of this kind do not store the setting; [`from_name`](Self::from_name) tells whether there is
    /// one.
    pub fn from_name_in(kind: PresetKind, name: &str) -> Option<Self> {
        let id = Self::from_name(name)?;
        let own = id.def().overridden_by.filter(|_| kind == PresetKind::Filament).unwrap_or(id);
        own.is_in(kind).then_some(own)
    }

    /// Whether presets of this kind store the option, as a setting with a name.
    pub fn is_in(self, kind: PresetKind) -> bool {
        self.is_setting() && self.def().presets.contains(kind.presets())
    }

    /// Whether some settings have names that begin with this and a dot.
    pub fn is_group(name: &str) -> bool {
        let inside = |other: &str| other.strip_prefix(name).is_some_and(|rest| rest.starts_with('.'));
        let first = NAMES.partition_point(|(other, _)| *other < name);
        NAMES[first..].iter().take_while(|(other, _)| other.starts_with(name)).any(|(other, _)| inside(other))
    }

    pub fn is_setting(self) -> bool {
        self.def().role == Role::Setting
    }

    /// The name in our own files, the interface and G-code templates.
    pub fn name(self) -> &'static str {
        self.def().name
    }

    pub fn def(self) -> &'static OptionDef {
        &OPTIONS[self.0 as usize]
    }

    /// The name in OrcaSlicer, or `None` for what it does not have.
    pub fn orca_name(self) -> Option<&'static str> {
        self.def().orca
    }

    /// A name that no other option has. That of an override says so: `filament.retraction.length`.
    pub fn path(self) -> &'static str {
        self.def().path
    }

    pub fn default_value(self) -> &'static Value {
        static DEFAULTS: OnceLock<Box<[Value]>> = OnceLock::new();
        let defaults = DEFAULTS.get_or_init(|| OPTIONS.iter().map(OptionDef::parse_default).collect());
        &defaults[self.0 as usize]
    }

    /// Whether this is a password, a key or whatever else lets others use a printer. It must never leave this computer.
    pub fn is_secret(self) -> bool {
        const SECRETS: [OptionId; 5] = [
            keys::CONNECTION_API_KEY.id,
            keys::CONNECTION_CA_FILE.id,
            keys::CONNECTION_USER.id,
            keys::CONNECTION_PASSWORD.id,
            keys::CONNECTION_SERIAL_NUMBER.id,
        ];
        SECRETS.contains(&self)
    }

    /// Whether this tells how to reach a printer over the network, secrets included. Projects, G-code, shared presets and
    /// scripts must not contain it, and what such files of others say about it does not count.
    // Orca: Preset.cpp::Preset::load_external_config
    pub fn is_connection(self) -> bool {
        const ADDRESSES: [OptionId; 3] =
            [keys::CONNECTION_ADDRESS.id, keys::CONNECTION_WEB_INTERFACE.id, keys::CONNECTION_PORT.id];
        self.is_secret() || ADDRESSES.contains(&self)
    }

    /// Whether both belong to the same group, as all settings below `drying` do.
    pub fn is_grouped_with(self, other: impl Into<Self>) -> bool {
        self.def().group == other.into().def().group
    }

    pub fn all() -> impl Iterator<Item = Self> {
        (0..OPTIONS.len() as u16).map(Self)
    }
}

/// The first parts of all names, in alphabetical order, with what the settings below them are about.
pub fn groups() -> &'static [(&'static str, &'static str)] {
    GROUPS
}

impl fmt::Debug for OptionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.path())
    }
}

impl fmt::Display for OptionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// An option together with the Rust type of its value. See [`keys`](crate::keys).
pub struct Key<T> {
    pub id: OptionId,
    marker: PhantomData<fn() -> T>,
}

impl<T: Setting> Key<T> {
    pub(crate) const fn new(index: u16) -> Self {
        Self { id: OptionId::new(index), marker: PhantomData }
    }

    /// Reads a value of this option, with unset slots replaced by the default unless `T` can represent them.
    pub fn read(self, value: &Value) -> Option<T> {
        if T::NULLABLE || !value.has_nil() {
            T::from_value(value)
        } else {
            T::from_value(&value.or_from(self.id.default_value()))
        }
    }

    pub fn default_value(self) -> T {
        self.read(self.id.default_value()).expect("generated keys match their option's type")
    }
}

impl<T> Clone for Key<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for Key<T> {}

impl<T> From<Key<T>> for OptionId {
    fn from(key: Key<T>) -> Self {
        key.id
    }
}

/// The type of an option's value, or of the elements of its list.
#[derive(Clone, Copy, Debug)]
pub enum Kind {
    Bool,
    Int,
    Float,
    Percent,
    FloatOrPercent,
    Point,
    String,
    Enum(&'static EnumInfo),
    /// A group of points; only in lists.
    Points,
}

/// How much experience an option asks of the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Mode {
    Simple,
    Advanced,
    Expert,
    Develop,
}

/// What the elements of a list stand for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Per {
    /// One element for each extruder.
    Extruder,
    /// One element for each filament in use.
    Filament,
    /// One for each entry of `bookkeeping.process_variant_extruders`/`bookkeeping.process_variants`.
    ProcessVariant,
    /// One for each entry of `bookkeeping.filament_variants` of each filament.
    FilamentVariant,
    /// One for each entry of `bookkeeping.printer_variant_extruders`/`bookkeeping.printer_variants`.
    ExtruderVariant,
    /// As `ExtruderVariant`, with two elements (normal and silent mode) for each entry.
    MachineMode,
}

/// Which presets store an option.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Presets(pub(crate) u8);

impl Presets {
    pub const PROCESS: Self = Self(1);
    pub const FILAMENT: Self = Self(2);
    pub const PRINTER: Self = Self(4);
    /// Not in a preset; stored in projects or derived from the selected presets.
    pub const PROJECT: Self = Self(8);

    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }
}

/// What a preset describes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PresetKind {
    Printer,
    Filament,
    Process,
}

impl PresetKind {
    pub const ALL: [Self; 3] = [Self::Printer, Self::Filament, Self::Process];

    /// The word in files, on the command line and in the interface.
    pub fn name(self) -> &'static str {
        match self {
            Self::Printer => "printer",
            Self::Filament => "filament",
            Self::Process => "process",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }

    pub const fn presets(self) -> Presets {
        match self {
            Self::Printer => Presets::PRINTER,
            Self::Filament => Presets::FILAMENT,
            Self::Process => Presets::PROCESS,
        }
    }

    /// The settings that presets of this kind store, ordered by name.
    pub fn settings(self) -> impl Iterator<Item = OptionId> {
        NAMES.iter().filter_map(move |(name, _)| OptionId::from_name_in(self, name))
    }
}

impl fmt::Display for PresetKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// What an option is for our own files.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Role {
    /// A setting with a [name](OptionDef::name).
    Setting,
    /// Only for Orca's way to keep presets, or said elsewhere in ours: in the header, in `[for]`, in the section of
    /// the kind, or by how lists are put together.
    Bookkeeping,
    /// How to reach a printer, which is no part of a preset.
    Connection,
}

/// What a text really holds, for options that Orca packs into strings. See [`file_value`](crate::file_value).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Form {
    /// Whatever the type of the option says.
    Plain,
    /// A [`BedType`](crate::enums::BedType), or nothing.
    BedType,
    /// Any number of numbers.
    Numbers,
    /// An element of a table: two numbers.
    Pair,
    /// Lines with three numbers each.
    Triples,
    Outline,
    /// Outlines from one height to another, see [`exclusions`](crate::exclusions).
    Volumes,
    /// See [`Thumbnail`](crate::Thumbnail).
    Thumbnails,
    /// Factors for the lines, the flow in each step of a quarter of a second, and the curve that the steps are from.
    Ramming,
}

impl fmt::Debug for Presets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names = [(1, "process"), (2, "filament"), (4, "printer"), (8, "project")];
        f.debug_set()
            .entries(names.iter().filter(|(bit, _)| self.0 & bit != 0).map(|(_, name)| name))
            .finish()
    }
}

/// Where the slicer reads an option.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Scope {
    /// Per region; can be overridden per object, volume, modifier and height range. In
    /// [`RegionConfig`](crate::RegionConfig).
    Region,
    /// Can be overridden per object. In [`ObjectConfig`](crate::ObjectConfig).
    Object,
    /// Once per print. In [`PrintConfig`](crate::PrintConfig).
    Print,
    /// Never read by the slicer.
    None,
}

/// The widget an option needs when its type does not say it all.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Editor {
    Default,
    /// `choices` are suggestions; other values are allowed.
    IntOrChoice,
    NumberOrChoice,
    TextOrChoice,
    Color,
    /// A list edited as one string.
    SingleLine,
}

/// A value to offer to the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Choice {
    /// Text form of the value, in our spelling. See [`text::parse_value`].
    pub value: &'static str,
    /// Untranslated text to show; the value itself if there is none.
    pub label: &'static str,
}

/// Everything known about an option. Texts are English and serve as translation keys.
#[derive(Debug)]
pub struct OptionDef {
    /// The name in OrcaSlicer. Its files, the settings in G-code and templates that were written for it use it.
    pub orca: Option<&'static str>,
    /// The name in our own files, in the interface and in templates: `group.name`. An option that
    /// [overrides](Self::overrides) another has the same name as that one; otherwise names are unique.
    pub name: &'static str,
    /// The name, after `filament.` for overrides. It is unique, and what the constants and typed configs are named
    /// after.
    pub path: &'static str,
    /// The first part of the path.
    pub group: &'static str,
    pub role: Role,
    /// The option of the printer or the process that this one replaces for a filament.
    pub overrides: Option<OptionId>,
    /// The reverse of `overrides`.
    pub overridden_by: Option<OptionId>,
    /// The option whose value a zero stands for: that of most line widths is the default line width.
    pub zero_is: Option<OptionId>,
    pub form: Form,
    /// Whether the text is a G-code template.
    pub is_gcode: bool,
    /// Whether the text is a [`template`](crate::template), for G-code or something else.
    pub is_template: bool,
    /// See [`Holds::List`](crate::file_value::Holds::List).
    pub(crate) is_whole_list: bool,
    /// Whether this holds names, or words as short as names.
    pub(crate) is_name: bool,
    pub kind: Kind,
    pub is_list: bool,
    /// Whether slots of the list can be `nil`.
    pub nullable: bool,
    pub(crate) default: &'static [&'static str],
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub(crate) own_limits: Option<(f64, f64)>,
    /// For [`Kind::FloatOrPercent`]: absolute values above this are probably meant as percentages.
    pub percent_above: f64,
    /// What percentages refer to.
    pub ratio_over: Option<OptionId>,
    pub label: &'static str,
    /// A label that makes sense away from the option's group; empty if `label` does.
    pub full_label: &'static str,
    pub tooltip: &'static str,
    pub unit: &'static str,
    pub mode: Mode,
    pub choices: &'static [Choice],
    pub editor: Editor,
    pub multiline: bool,
    pub full_width: bool,
    pub readonly: bool,
    /// Preferred height of a multi-line editor in lines.
    pub height: Option<u8>,
    pub presets: Presets,
    pub scope: Scope,
    pub per: Option<Per>,
    /// The steps that read the option directly.
    pub steps: Steps,
    pub(crate) harm: Option<Harm>,
    /// What gets hot from this, for all options that can do [`Harm::Heat`].
    pub heats: Option<Heats>,
    /// Whether the value is chosen for the size of the nozzle, such as the height of a layer.
    pub is_nozzle_sized: bool,
    pub(crate) unread: Option<Unread>,
    /// Whether the option can be set on the command line.
    pub cli: bool,
    /// Other names that OrcaSlicer has for the option on the command line.
    pub aliases: &'static [&'static str],
}

impl OptionDef {
    fn parse_default(&self) -> Value {
        let value = match (self.default, self.kind, self.is_list) {
            ([text], Kind::String, false) => Some(Value::Str((*text).into())),
            (items, Kind::String, true) => Some(Value::Strs(items.iter().map(|s| (*s).into()).collect())),
            // Text cannot tell an empty list of numbers from a single zero.
            ([], _, true) => text::parse_value(self, "").map(|v| v.select([])),
            (items, Kind::Points, true) => text::parse_value(self, &items.join("#")),
            (items, _, _) => text::parse_value(self, &items.join(",")),
        };
        value.unwrap_or_else(|| panic!("options/*.toml: bad default for {}: {:?}", self.path, self.default))
    }

    /// The label to show where the option's group is not visible.
    pub fn title(&self) -> &'static str {
        if self.full_label.is_empty() { self.label } else { self.full_label }
    }

    /// The lowest and the highest number that the option takes. Without a limit in its definition, it is one that no one
    /// needs to go beyond.
    pub fn limits(&self) -> (f64, f64) {
        crate::limits::limits(self)
    }

    /// Whether a number is within the option's limits, give or take rounding.
    ///
    /// Orca: Config.cpp::ConfigOptionDef::is_value_valid
    pub fn accepts(&self, v: f64) -> bool {
        const NOISE: f64 = 1e-4;
        let min_noise = if self.min == Some(0.0) { 0.0 } else { NOISE };
        self.min.is_none_or(|min| v >= min - min_noise) && self.max.is_none_or(|max| v <= max + NOISE)
    }

    /// The names of the option on OrcaSlicer's command line, without dashes. Ours also takes [`name`](Self::name).
    pub fn cli_names(&self) -> impl Iterator<Item = String> {
        let names = self.orca.into_iter().chain(self.aliases.iter().copied());
        names.filter(|_| self.cli).map(|name| name.replace('_', "-"))
    }
}

include!(concat!(env!("OUT_DIR"), "/options.rs"));
include!(concat!(env!("OUT_DIR"), "/groups.rs"));

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_is_consistent() {
        assert!(OPTIONS.is_sorted_by(|a, b| a.path < b.path));
        for id in OptionId::all() {
            let def = id.def();
            assert_eq!(OptionId::from_path(def.path), Some(id));
            assert!(def.orca.is_none_or(|name| OptionId::from_orca_name(name) == Some(id)), "{id}");
            let value = id.default_value();
            assert_eq!(value.is_list(), def.is_list, "{id}");
            let text = text::format_value(value);
            if value.list_len() != Some(0) {
                assert_eq!(text::parse_value(def, &text).as_ref(), Some(value), "{id}: {text}");
            }
            assert!(def.choices.iter().all(|choice| text::parse_value(def, choice.value).is_some()), "{id}");
            assert!(def.scope == Scope::None || def.role != Role::Connection, "{id}");
        }
        assert_eq!(OptionId::from_path("no.such_option"), None);
    }
}
