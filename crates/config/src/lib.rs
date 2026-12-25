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
pub use option::{Choice, Editor, Key, Kind, Mode, OptionDef, OptionId, Per, Presets, Scope};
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
