//! The fixed-point plane every 2D algorithm works in: units, points, vectors, rectangles, exact predicates.
//!
//! This is the leaf crate below `clipper`, `voronoi` and `geometry`. Everything else should use the re-exports in
//! `rslicer_geometry`.
//!
//! # Units
//!
//! Coordinates are `i32` multiples of 10 nm. Three kinds of numbers appear in signatures, and names tell them apart:
//!
//! * `Coord`, [`Point`], [`Vector`]: exact units;
//! * `f64` lengths and `DVec2` positions in *units*, for example the result of [`Vector::length`];
//! * millimetres, always spelled `mm` in the function name ([`Point::from_mm`], [`mm_to_units`]).
//!
//! # Exactness
//!
//! Conversions clamp to ±[`MAX_COORD`] (±10 m). Inside that range the difference of two points, its squared length, and
//! dot and cross products of two differences are exact in `i64`.

mod disjoint_sets;
mod point;
mod predicates;
mod rect;
mod units;

pub use disjoint_sets::DisjointSets;
pub use glam;
pub use point::{Point, Rotation, Vector};
pub use predicates::{Orientation, cross3, orient, segments_intersect};
pub use rect::Rect;
pub use units::{
    Coord, MAX_COORD, MM_PER_UNIT, UNITS_PER_MM, mm_to_units, mm_to_units_f64, round_to_coord, units_to_mm,
};
