//! Every setting of the slicer: what it means, what values it takes, and how it is read, written and combined.
//!
//! # The option table
//!
//! `options/**/*.toml` defines each option once: type, default, limits, texts for the interface, the presets that store
//! it, and the slicing [`Step`]s that read it. The build script compiles the files into
//!
//! * [`OptionDef`]s, for code that handles options generically (interface, files, command line);
//! * [`keys`], constants that pair an option with the Rust type of its value;
//! * [`RegionConfig`], [`ObjectConfig`] and [`PrintConfig`], plain structs for the slicing engine.
//!
//! Options have two names. `retraction.length`, the [name](OptionDef::name), is ours: files, the interface, the command line
//! and templates use it. `retraction_length`, the [key](OptionDef::key), is Orca's: it stays valid in templates and is what
//! code that reads or writes Orca's files uses. The constants in [`keys`] and the fields of the typed configs still follow
//! the key. Choices also have two spellings, see [`EnumInfo`].
//!
//! ```
//! use rslicer_config::{OptionId, PresetKind, keys};
//!
//! // Filaments can override the retraction of the printer. There are two options, but one name.
//! assert_eq!(OptionId::from_name("retraction.length"), Some(keys::RETRACTION_LENGTH.id));
//! let for_filament = OptionId::from_name_in(PresetKind::Filament, "retraction.length").unwrap();
//! assert_eq!(for_filament.key(), "filament_retraction_length");
//! assert_eq!(for_filament.def().overrides, Some(keys::RETRACTION_LENGTH.id));
//! // Other presets have no place for it.
//! assert_eq!(OptionId::from_name_in(PresetKind::Process, "retraction.length"), None);
//! ```
//!
//! Data files keep the definitions readable and editable without Rust, and generated code compiles faster than a macro
//! over 800 options would.
//!
//! # Three ways to hold settings
//!
//! | | |
//! |-|-|
//! | [`DynamicConfig`] | sparse and generic: presets, overrides, files, the interface |
//! | [`Layers`] | a view of several configs where the first that has an option wins, for inheritance |
//! | [`RegionConfig`] and friends | typed and complete: what the engine reads |
//!
//! ```
//! use rslicer_config::{DynamicConfig, Lookup, RegionConfig, Settings, Step, keys};
//!
//! let mut overrides = DynamicConfig::new();
//! overrides.set(keys::WALL_LOOPS, 4);
//! overrides.set_text(keys::SPARSE_INFILL_DENSITY.id, "20%").unwrap();
//!
//! let old = RegionConfig::default();
//! let new = RegionConfig::from_lookup(&overrides);
//! assert_eq!(new.walls.wall_loops, 4);
//! assert!(new.changed_steps(&old).contains(Step::Walls));
//! assert!(!new.changed_steps(&old).contains(Step::Slice));
//! ```
//!
//! # From files to slicing
//!
//! 1. [`ConfigFile::from_json`], [`files::from_gcode`] and [`CommandLine::parse`] read settings, migrate those of older
//!    versions ([`legacy`]) and report what they could not use.
//! 2. [`variants`] matches settings that differ between nozzles and filaments to the extruders of a printer.
//! 3. [`normalize`](mod@normalize) settles what follows from other settings, and [`validate`](mod@validate) finds what
//!    cannot be printed.
//! 4. [`Settings::from_lookup`] makes the typed configs, and [`Settings::steps_to_run`] compares them with the last ones.
//! 5. [`template`] fills in custom G-code, file names and conditions.
//!
//! # Our own files
//!
//! Presets are TOML files with typed values under our names, see `docs/PRESETS.md`. `rslicer-presets` reads them with
//!
//! * [`OptionId::from_name_in`], the option that a kind of preset stores under a name, and [`PresetKind::settings`], all of them;
//! * [`file_value`], which turns TOML into [`Value`]s and back, and [`OptionDef::holds`], which tells one value from lists;
//! * [`schema`], the version of the format, and the migrations of older files.
//!
//! [`queries`], [`exclusions`] and [`mixed`] answer questions that involve several options.

/// The most filaments, and the most nozzles, of a printer or a project.
// Orca: libslic3r.h::MAXIMUM_EXTRUDER_NUMBER
pub const MAX_FILAMENTS: usize = 64;

pub mod cli;
pub mod color;
pub mod custom_gcode;
mod dynamic;
pub mod enums;
pub mod exclusions;
pub mod file_value;
pub mod files;
mod harm;
pub mod legacy;
mod limits;
mod load;
pub mod mixed;
pub mod names;
pub mod normalize;
mod option;
pub mod queries;
pub mod schema;
mod settings;
mod steps;
pub mod template;
pub mod text;
mod thumbnails;
mod unread;
pub mod validate;
mod value;
pub mod variants;

pub use cli::{CliError, CliGroup, CliOption, CommandLine};
pub use custom_gcode::{CustomGcode, CustomGcodeItem, CustomGcodeKind, ToolMode};
pub use dynamic::{Defaults, DynamicConfig, Layers, Lookup, SetError};
pub use files::{ConfigFile, FileError, Metadata};
pub use harm::Harm;
pub use load::{LoadReport, Loader, Problem};
pub use option::{
    Choice, Editor, Form, Key, Kind, Mode, OptionDef, OptionId, Per, PresetKind, Presets, Role, Scope,
};
pub use schema::SCHEMA;
pub use settings::{Derived, Field, Group, Groups, Settings};
pub use steps::{Step, Steps};
pub use template::{Condition, Env, Session, Template, TemplateCache, TemplateError, Variables, Vars};
pub use thumbnails::{Thumbnail, ThumbnailError, format_thumbnails, parse_thumbnails};
pub use unread::Unread;
pub use value::{
    ConfigEnum, DVec2, Element, EnumInfo, EnumValue, FloatOrPercent, List, Percent, Setting, Source, Value,
};

/// A typed constant for every option.
pub mod keys {
    use crate::option::Key;

    include!(concat!(env!("OUT_DIR"), "/keys.rs"));
}

include!(concat!(env!("OUT_DIR"), "/configs.rs"));
