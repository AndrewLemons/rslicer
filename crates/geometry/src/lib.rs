//! Points, polygons and the algorithms on them.
//!
//! # Types
//!
//! | Owned | Borrowed | Meaning |
//! | --- | --- | --- |
//! | [`Polyline`] | [`Path`] | open chain of points |
//! | [`Polygon`] | [`Ring`] | closed chain; the last point connects to the first and is not repeated |
//! | [`ExPolygon`] | [`ExPolygonRef`] | counter-clockwise contour with clockwise holes |
//! | [`MultiPolygon`] | iterator of [`ExPolygonRef`] | many of the above in one flat buffer |
//!
//! Write algorithms against the borrowed forms: they accept owned values and slices of flat storage alike. Rings and paths
//! dereference to `[Point]`, and [`PointsExt`] adds moving, rotating, scaling and bounds to any point slice.
//!
//! # Areas
//!
//! [`AreaOps`] gives every area type booleans, offsets, simplification and path clipping: `walls.difference(&holes)`,
//! `island.offset(-0.4 * UNITS_PER_MM)`. Results are [`MultiPolygon`]s.
//!
//! Units and exactness are described in `rslicer_primitives`, which this crate re-exports.

mod aabb;
mod arc;
mod area_index;
mod bridge;
mod bvh;
mod elephant_foot;
mod expansion;
mod expolygon;
mod hull;
mod iso;
mod kdtree;
mod medial_axis;
mod moments;
mod mst;
mod order;
mod parabola;
mod path;
mod point_grid;
mod points;
mod rect_index;
mod region;
mod ring;
mod ring_index;
mod segment;
mod segment_tree;
mod simplify;
mod smooth;
mod spline;
mod split;
mod thick_path;
mod transform3;
mod triangle_tree;
mod triangulate;
mod variable_offset;

pub use aabb::Aabb;
pub use arc::{Arc, ArcFit, FittedRun, fit_arcs};
pub use area_index::AreaIndex;
pub use bridge::{BridgeDetector, BridgeDirection, bridging_direction, bridging_direction_over};
pub use elephant_foot::compensate_elephant_foot;
pub use expansion::{
    Expansion, ExpansionSteps, WaveSeed, expand, expand_by_source, expand_merged, merge_expansions,
    propagate, wave_seeds,
};
pub use expolygon::{ExPolygon, ExPolygonRef, MultiPolygon};
pub use hull::{OrientedRect, convex_hull, min_area_rect};
pub use iso::{Contours, iso_contours};
pub use kdtree::{KdTree, PointPool};
pub use medial_axis::medial_axis;
pub use moments::Moments;
pub use mst::minimum_spanning_tree;
pub use order::{PathEnds, Step, order_paths, order_points};
pub use parabola::discretize_parabola;
pub use path::{Path, Polyline};
pub use point_grid::PointGrid;
pub use points::PointsExt;
pub use rect_index::RectIndex;
pub use region::{Area, AreaOps, MITER, ROUND, Workspace, loops_outside_in, merge_all, stroke};
pub use ring::{Location, Polygon, Ring};
pub use ring_index::RingIndex;
pub use rslicer_clipper::{BooleanOp, Cap, Cut, FillRule, Join, Keep, PathClipper, Piece, Pieces};
pub use rslicer_primitives::*;
pub use segment::Segment;
pub use segment_tree::{Crossing, NearestSegment, SegmentTree};
pub use simplify::{simplify_path, simplify_path_into};
pub use smooth::fill_narrow_corners;
pub use spline::CubicSpline;
pub use split::{carry, split_line, value_at};
pub use thick_path::ThickPolyline;
pub use transform3::{Decomposed, TransformExt, euler_angles, rotation_from_euler};
pub use triangle_tree::{Mesh, NearestTriangle, RayHit, TriangleTree};
pub use triangulate::triangulate;
pub use variable_offset::variable_offset;

/// Distances below 0.1 µm count as zero. (Orca: `EPSILON`.)
pub const EPSILON_MM: f64 = 1e-4;
/// [`EPSILON_MM`] in units. (Orca: `SCALED_EPSILON`.)
pub const EPSILON: Coord = 10;
