//! Where top surfaces take the place of inner walls.

use rslicer_config::FloatOrPercent;
use rslicer_geometry::{Area, AreaIndex, AreaOps, Keep, MultiPolygon, Path, Ring, UNITS_PER_MM};
use rslicer_print::FlowRole;

use crate::context::Context;

/// The parts of an island that nothing covers.
pub struct Top {
    /// Filled up to the outer wall.
    pub fill: MultiPolygon,
    /// Where walls go on.
    pub rest: MultiPolygon,
}

/// `inside` is the center line of the outer wall.
// Orca: PerimeterGenerator.cpp::PerimeterGenerator::split_top_surfaces and top_fill_area
pub fn split_top(cx: &Context<'_>, inside: &MultiPolygon, above: &AreaIndex<&MultiPolygon>) -> Top {
    let half = cx.outer_spacing / 2.0;
    let min_width = (half + crate::context::ROUNDING)
        .max(cx.config.wall.single_on_top_threshold.over(cx.inner_width / UNITS_PER_MM) * UNITS_PER_MM);
    let above = above.near(inside.bounds(), min_width).offset(min_width);
    let bounds = inside.offset(-cx.outer_spacing);
    let mut top = inside.clone();
    if let Some(below) = cx.below {
        // Bridges are left to the walls.
        let margin = UNITS_PER_MM.min(cx.nozzle / 0.4);
        let reach = 1.5 * cx.outer_spacing.max(cx.inner_width) + margin + cx.inner_spacing / 2.0;
        let bridges = inside.difference(&below.near(inside.bounds(), 0.0).snug());
        top = top.difference(&bridges.offset(reach));
    }
    let top = top.difference(&above.snug());
    if top.is_empty() {
        return Top { fill: MultiPolygon::new(), rest: inside.merged() };
    }
    let gap = top.difference(&bounds);
    let inner = inside.difference(&top.offset(0.9 * cx.outer_width + min_width - half));
    let mut rest = inner.clone();
    if cx.gap_fill {
        rest = rest.union(&gap);
    }
    let role = FlowRole::SparseInfill;
    let nozzle = cx.object.tools.nozzle(cx.object.filament(cx.region, FlowRole::OuterWall)).diameter;
    let infill = role.resolve_width(cx.config.line_width.sparse_infill, FloatOrPercent::default(), nozzle);
    let clip = inside.offset(half - infill * UNITS_PER_MM / 2.0);
    let fill = bounds.difference(&inner.snug()).offset(half).intersection(&clip);
    Top { fill, rest }
}

/// How much of a line lies in an area.
pub fn length_in(area: &(impl Area + ?Sized), line: &Path) -> f64 {
    area.clip_paths([line], Keep::Inside).iter().map(|p| p.length()).sum()
}

/// The area a wall covers.
pub fn band(ring: &Ring, width: f64) -> MultiPolygon {
    let mut ring = ring.to_polygon();
    ring.make_ccw();
    ring.offset(width / 2.0).difference(&ring.offset(-width / 2.0))
}
