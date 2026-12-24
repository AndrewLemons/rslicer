//! Placing parts on plates, and turning them so that they print well.
//!
//! Everything here works on plain outlines and meshes; callers convert from and to their own objects.
//!
//! * [`arrange`] spreads parts over plates and [`fill_plate`] fills one with copies.
//! * [`orient()`](orient::orient) finds the best side to print a mesh on.
//!
//! # How arranging works
//!
//! For a part in a given rotation, each part already placed blocks a region of positions: the Minkowski sum of one with the
//! mirror image of the other, grown by the distance to keep. For convex shapes that is a merge of two sorted lists of
//! edges, and concave outlines are cut into a few convex pieces. What is left of the plate after taking away these regions
//! is exactly where the part can go, so results are never "almost" valid and parts touch their clearance precisely. Rules
//! such as "no two high parts side by side" are just more regions.
//!
//! The corners of the remaining room are the positions worth looking at. A few strategies with different orders and goals
//! run in parallel, and the result with the most parts on the plate wins, then the most compact one.
//!
//! Orca packs with the same kind of regions, but convex hulls only, and searches their outlines numerically. Pixel grids
//! lose precision or time, and libraries for irregular nesting such as `jagua-rs` only detect collisions, leaving the search to
//! long-running optimizers.

mod arena;
mod arrange;
mod input;
pub mod orient;
mod pack;
mod shape;

pub use arrange::{Cancelled, arrange, fill_plate};
pub use input::*;
pub use rslicer_mesh::Monitor;
