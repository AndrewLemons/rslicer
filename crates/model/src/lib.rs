//! The project document: the one description of a project that the application, the command line and the engine share.
//!
//! A [`Document`] is a tree of immutable, shared nodes. Cloning one copies a few pointers, and changing a clone copies only
//! the nodes on the way to the change. Undo steps, the snapshot being sliced and the scene on screen are therefore just
//! clones, meshes exist once, and [`Changes::between`] finds out what differs by comparing pointers.
//!
//! ```text
//! Document ─┬─ Setup      chosen printer, process and filaments, unsaved edits, settings of the project itself
//!           ├─ Library    presets that came with the project and that this computer does not have
//!           ├─ Plate      name, lock, own settings, insertions at heights
//!           ├─ Object ─┬─ Part      mesh, transform, kind, settings, painting
//!           │          └─ Instance  plate, transform
//!           └─ Info       metadata, presets in the form of other programs, other files of the project
//! ```
//!
//! - Every node has an id that is never used twice, so a selection or a cache entry can only refer to what it was made for.
//! - Coordinates are millimetres in `f64`, meshes `f32`. An instance is placed relative to the front left corner of its
//!   plate: neither moving plates nor another bed size touches objects.
//! - Filaments are counted from zero in this crate's functions. Settings keep the numbers of the files, which count from one
//!   and use zero for "not set".
//! - Quick edits are methods of [`Document`]. What can take long is a function from an [`Object`] to new objects (see
//!   [`edit`]), so that it can run in the background and be committed with [`Document::replace_object`].
//! - [`History`] is the undo stack.

mod bed;
mod changes;
mod clearance;
mod document;
pub mod edit;
mod history;
mod id;
mod info;
mod object;
mod paint;
mod plate;
mod profiles;
mod setup;
mod shared;
mod solid;
mod trial;
mod usage;

pub use bed::{BuildVolume, Outline, Placement};
pub use changes::{Changes, ObjectChanges};
pub use clearance::{Clash, CopyOutline, Reach, SequentialClearance, clashes, overlaps, sequence_clashes};
pub use document::Document;
pub use history::{History, Snapshot};
pub use id::{InstanceId, ObjectId, PartId, PlateId};
pub use info::{Attachment, EmbeddedPreset, Info, PresetKind};
pub use object::{
    BrimEar, CutGroup, CutRole, Emboss, EmbossShape, HeightRange, Instance, Knot, Object, Origin, Painting,
    Part, PartConnector, PartKind, SeamModifier, SvgFile, TextStyle, TextureDisplacement, Unit,
};
pub use plate::{Plate, PlateGrid, Thumbnails};
pub use profiles::{Profile, Profiles};
pub use rslicer_presets::Setup;
pub use setup::Color;
pub use shared::{List, Node, Shared};
pub use solid::SharedMesh;
pub use trial::{Calibration, Trial};
