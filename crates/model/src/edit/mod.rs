//! Operations on objects.
//!
//! Those in [`place`] are quick and are methods of [`Document`](crate::Document) or work on transforms. The others compute
//! new objects from an old one without touching the document, so they can run in the background; put the results in its
//! place with [`Document::replace_object`](crate::Document::replace_object). Copies stay where they were unless the
//! operation is about moving them.

mod boolean;
mod convert;
mod cut;
mod place;
mod split;

pub use boolean::{boolean, carve, merge_parts};
pub use convert::{Repairs, bake, guess_unit, repair, replace_mesh, rescale_unit, simplify};
pub use cut::{Cut, PlacedConnector, SideOptions, cut};
pub use place::{about, faces, place_on_face, scaled_to};
pub use split::{assemble, separate, split_part, split_to_objects};

use rslicer_mesh::MeshError;

use crate::PartId;

/// Why an operation gave no result.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum EditError {
    #[error(transparent)]
    Mesh(#[from] MeshError),
    #[error("the object has no part {0:?}")]
    NoSuchPart(PartId),
    #[error("there is nothing to combine")]
    NothingToCombine,
    #[error("nothing would be left")]
    NothingLeft,
    #[error("the plane does not cross the object")]
    Missed,
}
