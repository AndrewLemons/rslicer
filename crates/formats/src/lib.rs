//! File formats: 3MF, STL, OBJ, AMF, PLY, glTF, Draco, SVG and STEP.
//!
//! [`read`] opens a file of any [`Format`]. Projects have much more to them than models, and are in [`threemf`]; everything
//! else becomes a [`Scene`] of objects that are not on a plate yet. [`write_stl`], [`write_stl_text`], [`write_obj`] and
//! [`write_drc`] write meshes.
//!
//! [`Scene::palette`] finds filaments for models with colours or images.
//!
//! Files are not trusted. Nothing is allocated because a file says that it is needed, archives cannot unpack to much more
//! than their size suggests, and other files that a model refers to are only read from its own folder.

mod amf;
mod archive;
mod drc;
mod error;
mod files;
mod gltf;
mod names;
mod number;
mod obj;
mod open;
mod packer;
mod palette;
mod ply;
mod polygon;
pub mod presets;
mod scene;
mod step;
mod stl;
mod svg;
mod text;
pub mod threemf;
mod weld;
mod xml;

pub use archive::Unpacker;
pub use drc::write_drc;
pub use error::{FormatError, Result};
pub use obj::write_obj;
pub use open::{Contents, Format, Options, read, read_scene};
pub use palette::{Palette, change_filaments};
pub use scene::{Body, Group, Looks, Material, Problem, ProblemKind, Scene, Surface};
pub use step::StepOptions;
pub use stl::{write_stl, write_stl_text};
