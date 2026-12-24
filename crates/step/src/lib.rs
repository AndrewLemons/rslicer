//! Reads STEP files (ISO 10303-21 with AP203, AP214 or AP242) and turns their solids into triangle meshes.
#![forbid(unsafe_code)]
// `!(x > 0.0)` is there to refuse what is not a number as well.
#![allow(clippy::neg_cmp_op_on_partial_ord)]

mod body;
mod brep;
mod budget;
mod curve;
mod decode;
mod divide;
mod error;
mod fill;
mod layout;
mod limits;
mod looks;
mod model;
mod nurbs;
mod p21;
mod surface;
mod tessellated;
mod tree;

pub use divide::Quality;
pub use error::{Problem, StepError, What};
pub use model::{Body, Color, Model, Node, Part, Step};
pub use p21::Id;
