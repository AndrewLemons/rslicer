//! Reads STEP files (ISO 10303-21 with AP203, AP214 or AP242) and turns their solids into triangle meshes.
#![forbid(unsafe_code)]

mod curve;
mod decode;
mod error;
mod limits;
mod nurbs;
mod p21;
mod surface;

pub use error::{Problem, StepError, What};
pub use p21::Id;
