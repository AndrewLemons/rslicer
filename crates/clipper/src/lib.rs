//! Polygon booleans, offsetting and polyline clipping on the 10 nm integer grid.
//!
//! Three tools, each a reusable object that keeps its scratch memory between calls:
//!
//! * [`Clipper::boolean`]: union, intersection, difference and xor of rings, under any [`FillRule`];
//! * [`Clipper::offset`] and [`Clipper::stroke`]: growing, shrinking and thickening;
//! * [`PathClipper`]: cuts open or closed *lines* by a region, reporting where on the source line each piece begins and ends.
//!
//! # Data
//!
//! A *ring* is a closed polygon given as `&[Point]`, without repeating the first point. Inputs are anything that iterates
//! over rings, so callers never build an intermediate container. Results go into flat buffers the caller may reuse:
//!
//! * [`Rings`]: points plus ring ends, for when nesting does not matter;
//! * [`Regions`]: the same, grouped into outer boundaries with their holes. Islands inside a hole are regions of their own.
//!
//! Outer rings come out counter-clockwise (y up), holes clockwise.
//!
//! # Guarantees
//!
//! * No input panics or yields invalid output: rings may self-intersect, overlap, repeat points or be degenerate.
//!   Coordinates beyond ±[`MAX_COORD`](rslicer_primitives::MAX_COORD) are clamped to it.
//! * Output rings have at least three vertices, no collinear ones, and neither cross nor overlap each other or themselves.
//!   They may touch at single points.
//! * New vertices are rounded to the grid, so boundaries may move by about a unit.
//! * The same input gives the same output, down to vertex order.
//!
//! ```
//! use rslicer_clipper::{BooleanOp, Clipper, FillRule, Regions};
//! use rslicer_primitives::Point;
//!
//! let square = |x, y, s| [Point::new(x, y), Point::new(x + s, y), Point::new(x + s, y + s), Point::new(x, y + s)];
//! let (plate, cutout) = (square(0, 0, 100), square(20, 20, 50));
//!
//! let mut clipper = Clipper::new();
//! let mut result = Regions::default();
//! clipper.boolean(BooleanOp::Difference, FillRule::NonZero, [&plate[..]], [&cutout[..]], &mut result);
//!
//! let region = result.iter().next().unwrap();
//! assert_eq!(region.outer().len(), 4);
//! assert_eq!(region.holes().count(), 1);
//! ```

mod boolean;
mod grid;
mod offset;
mod outline;
mod path_clip;
mod rings;

pub use boolean::{BooleanOp, Clipper, FillRule, KEEP_POINTS, Output};
pub use offset::{Cap, Join};
pub use path_clip::{Cut, Keep, PathClipper, Piece, Pieces};
pub use rings::{Region, Regions, Rings};
