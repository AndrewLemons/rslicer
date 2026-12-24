//! Voronoi diagrams of points and segments, the base of the medial axis and of variable-width walls.
//!
//! [`Builder::build`] takes points and segments and returns a [`Diagram`], a half-edge structure that names everything by
//! index. Segments may share ends and may repeat, and may have zero length; they must not cross, overlap or touch each other
//! or a point anywhere else.
//!
//! ```
//! use rslicer_primitives::Point;
//! use rslicer_voronoi::{Builder, Source};
//!
//! let p = [Point::new(0, 0), Point::new(4000, 0), Point::new(4000, 2000), Point::new(0, 2000)];
//! let diagram = Builder::new().build([], (0..4).map(|i| [p[i], p[(i + 1) % 4]]))?;
//!
//! // The skeleton of the rectangle: bounded edges between two segments.
//! let skeleton = diagram
//!     .undirected_edges()
//!     .filter(|&e| matches!((diagram.edge_source(e), diagram.edge_source(e.twin())), (Source::Segment(_), Source::Segment(_))))
//!     .filter_map(|e| diagram.ends(e));
//! assert_eq!(skeleton.count(), 5);
//! # Ok::<(), rslicer_voronoi::Error>(())
//! ```
//!
//! # Guarantees
//!
//! - Decisions that `f64` cannot make are made with integers, so valid input gives a correct structure however degenerate it
//!   is: collinear, cocircular, almost parallel, repeated.
//! - Vertices are accurate to about 10⁻⁵ units, and far outside the input to about 10⁻¹³ of their distance.
//! - Where segments meet, there is a vertex with exactly the coordinates of the shared end. The exception is an end between
//!   just two segments that continue each other in a straight line: its cell is a line without width, and no vertex marks it.
//!   Merge collinear segments first if you need [`Diagram::segment_side`].
//! - Vertices that coincide within that accuracy are merged. More than three edges can meet in a vertex.
//! - The result is checked before it is returned, in linear time. Segments that cross give [`Error::Unsound`].
//! - The same input gives the same diagram, ids included. The order of the input matters only for [`Source`].

mod beach;
mod check;
mod circle;
mod diagram;
mod exact;
mod search;
mod site;
mod sweep;

pub use diagram::{CellId, Diagram, EdgeId, Source, VertexId};

use rslicer_primitives::{MAX_COORD, Point};
use site::SiteRecord;

/// The most sites a diagram can have. Each point counts as one, each segment as three.
pub const MAX_SITES: usize = 1 << 29;

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// A coordinate beyond ±[`MAX_COORD`].
    #[error("point ({}, {}) is outside the supported range", .0.x, .0.y)]
    OutOfRange(Point),
    #[error("more than {MAX_SITES} sites")]
    TooManySites,
    /// There is no Voronoi diagram of the input, because segments cross, overlap or touch other than at their ends.
    #[error("segments cross or overlap")]
    Unsound,
}

/// Builds diagrams. Keep it to build several: it reuses its working memory.
#[derive(Debug, Default)]
pub struct Builder {
    sites: Vec<SiteRecord>,
    sweep: sweep::Sweep,
}

impl Builder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Computes the diagram of `points` and `segments`. [`Source`] numbers both in the order given here.
    ///
    /// # Errors
    ///
    /// See [`Error`]. The builder stays usable.
    pub fn build(
        &mut self,
        points: impl IntoIterator<Item = Point>,
        segments: impl IntoIterator<Item = [Point; 2]>,
    ) -> Result<Diagram, Error> {
        self.collect(points, segments)?;
        let sites = &self.sites;
        let mut assembler = diagram::Assembler::new(sites);
        self.sweep.run(sites, &mut assembler);
        let diagram = assembler.finish();
        if check::is_sound(&diagram, sites) { Ok(diagram) } else { Err(Error::Unsound) }
    }

    fn collect(
        &mut self,
        points: impl IntoIterator<Item = Point>,
        segments: impl IntoIterator<Item = [Point; 2]>,
    ) -> Result<(), Error> {
        let sites = &mut self.sites;
        sites.clear();
        let mut add = |start: Point, end: Point, source: Source| {
            if sites.len() == MAX_SITES {
                return Err(Error::TooManySites);
            }
            sites.push(SiteRecord { start, end, source: source.pack() });
            Ok(())
        };
        let checked = |p: Point| {
            let valid = -MAX_COORD..=MAX_COORD;
            if valid.contains(&p.x) && valid.contains(&p.y) { Ok(p) } else { Err(Error::OutOfRange(p)) }
        };
        for (i, p) in points.into_iter().enumerate() {
            let p = checked(p)?;
            add(p, p, Source::Point(i))?;
        }
        for (i, [a, b]) in segments.into_iter().enumerate() {
            let (a, b) = (checked(a)?, checked(b)?);
            add(a, a, Source::SegmentStart(i))?;
            add(b, b, Source::SegmentEnd(i))?;
            if a != b {
                // `Point::min` works by component; the sweep needs the order of points.
                let (start, end) = if a < b { (a, b) } else { (b, a) };
                add(start, end, Source::Segment(i))?;
            }
        }
        sites.sort_unstable_by(SiteRecord::sweep_order);
        sites.dedup_by(|a, b| a.same_geometry(b));
        Ok(())
    }
}
