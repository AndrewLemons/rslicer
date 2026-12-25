//! Walls of constant width at constant distances from the outline.

use rslicer_config::enums::{WallDirection, WallSequence};
use rslicer_geometry::{
    AreaOps, ExPolygonRef, Keep, MITER, MultiPolygon, PathEnds, Pieces, Point, Polygon, Rect, RingIndex,
    SegmentTree, ThickPolyline, UNITS_PER_MM, medial_axis, order_paths,
};
use rslicer_print::{Flow, Stroke};

use crate::context::{Context, OVERLAP_TOLERANCE, ROUNDING, Wall, Walls};
use crate::one_wall::{Top, band, length_in, split_top};
use crate::order;

/// Tolerance for narrow parts, whose walls may overlap by more than [`OVERLAP_TOLERANCE`] allows.
const NARROW_TOLERANCE: f64 = 0.22;

/// Parts longer than this in mm are not taken for narrow.
const NARROW_LENGTH: f64 = 10.0;

struct Loop {
    ring: Polygon,
    bounds: Rect,
    depth: u32,
    contour: bool,
    narrow: bool,
    /// Nothing fits between this hole and the outer wall, not even gap fill. It is printed along with the contour.
    in_thin_wall: bool,
    /// No other wall fits in between.
    in_narrow_wall: bool,
    children: Vec<usize>,
}

/// The loops by depth: contours and holes.
#[derive(Default)]
struct Nest {
    loops: Vec<Loop>,
    contours: Vec<Vec<usize>>,
    holes: Vec<Vec<usize>>,
}

// Orca: PerimeterGenerator.cpp::PerimeterGenerator::process_classic
pub fn walls(cx: &Context<'_>, island: ExPolygonRef<'_>) -> Walls {
    let mut count = cx.wall_count();
    let mut last = island.simplify(cx.resolution);
    let mut out = Walls::default();
    let mut nest = Nest::default();
    let mut thin: Vec<ThickPolyline> = Vec::new();
    let mut gaps: Vec<MultiPolygon> = Vec::new();
    let mut top: Option<Top> = None;
    let mut reduce = false;

    let to_second = if cx.precise() {
        (cx.outer_width + cx.inner_width) / 2.0
    } else {
        (cx.outer_spacing + cx.inner_spacing) / 2.0
    };
    let min_spacing = cx.inner_spacing * (1.0 - OVERLAP_TOLERANCE);
    let min_gap = 0.2 * cx.inner_width.min(cx.outer_width) * (1.0 - OVERLAP_TOLERANCE);
    let fills_gaps = cx.gap_fill && cx.config.infill.sparse_infill_density.0 > 0.0;

    if count > 0 {
        for depth in 0.. {
            let mut narrow = MultiPolygon::new();
            let next = if depth == 0 {
                let mut outer = outer_walls(cx, &last, to_second, &mut narrow, &mut thin);
                if cx.spiral {
                    keep_largest(&mut outer, &mut narrow);
                }
                outer
            } else {
                let distance = if depth == 1 { to_second } else { cx.inner_spacing };
                let next = last.offset_twice(-distance - min_spacing / 2.0, min_spacing / 2.0, MITER);
                if cx.gap_fill {
                    let gap =
                        last.offset(-0.5 * distance).difference(&next.offset(0.5 * distance + ROUNDING));
                    gaps.push(gap);
                }
                next
            };
            if next.is_empty() && narrow.is_empty() {
                count = depth;
                last.clear();
                break;
            }
            if depth >= count {
                break;
            }
            nest.push_level(&next, depth, false);
            nest.push_level(&narrow, depth, true);
            last = next;
            if depth == 0 {
                nest.mark_thin_walls(cx, &last, to_second + min_gap, 2.0 * to_second + min_spacing);
                if let Some(above) = cx.above.filter(|_| count > 1 && cx.one_wall_on_top()) {
                    let mut split = split_top(cx, &last, above);
                    reduce = cx.top_replaces_walls() && !split.fill.is_empty();
                    if !cx.top_replaces_walls() {
                        last = std::mem::take(&mut split.rest);
                    }
                    top = Some(split);
                }
            }
            if depth + 1 == count && !fills_gaps {
                break;
            }
        }
    }

    let mut reclaimed = MultiPolygon::new();
    if let Some(top) = top.as_mut().filter(|_| reduce) {
        let kept;
        (reclaimed, kept) = nest.remove_over(&top.fill, cx);
        for gap in &mut gaps {
            *gap = gap.difference(&top.fill);
        }
        reclaimed = reclaimed.difference(&top.fill);
        top.fill = top.fill.difference(&kept);
    }

    nest.connect();
    let roots = nest.contours.first().map_or(&[][..], Vec::as_slice);
    nest.trace(cx, roots, &thin, &mut out.walls);
    let single_narrow_hole = match *roots {
        [root] => matches!(nest.loops[root].children[..], [hole] if nest.loops[hole].in_narrow_wall),
        _ => false,
    };
    let sequence = cx.config.walls.wall_sequence;
    if sequence == WallSequence::OuterInner || cx.outer_first_for_brim() {
        out.walls.reverse();
    } else if sequence == WallSequence::InnerOuterInner && cx.number > 0 && !single_narrow_hole {
        out.walls.reverse();
        order::outer_first_groups(&mut out.walls);
        order::sandwich(&mut out.walls, true);
    }

    fill_gaps(cx, &gaps, min_gap, &mut last, &mut reclaimed, &mut out);
    leave_infill(cx, count, &last, top.as_ref().map(|t| &t.fill), &reclaimed, &mut out);
    out
}

/// The center lines of outer walls. Those of narrow parts and thin lines go into the other arguments.
fn outer_walls(
    cx: &Context<'_>,
    island: &MultiPolygon,
    to_second: f64,
    narrow: &mut MultiPolygon,
    thin: &mut Vec<ThickPolyline>,
) -> MultiPolygon {
    if cx.config.walls.detect_thin_wall {
        let slack = cx.outer_spacing * (1.0 - OVERLAP_TOLERANCE) / 2.0;
        let walls = island.offset_twice(-cx.outer_width / 2.0 - slack, slack, MITER);
        let min_width = cx.nozzle / 3.0;
        let left = island.difference(&walls.offset(cx.outer_width / 2.0 + ROUNDING)).opened(min_width / 2.0);
        let max_width = cx.outer_width + to_second;
        thin.extend(left.iter().flat_map(|part| medial_axis(part, min_width, max_width)));
        return walls;
    }
    let slack = cx.outer_spacing * (1.0 - NARROW_TOLERANCE) / 2.0;
    let max_area = (cx.outer_width + 2.0 * slack) * NARROW_LENGTH * UNITS_PER_MM;
    let mut walls = MultiPolygon::new();
    for part in island.iter() {
        let is_narrow = part.area() < max_area
            && part.offset_twice(-cx.outer_width / 2.0 - slack, slack, MITER).is_empty();
        if is_narrow {
            narrow.extend(part.offset(-narrow_width(cx) / 2.0).iter());
        } else {
            walls.extend(part.offset(-cx.outer_width / 2.0).iter());
        }
    }
    walls
}

fn narrow_width(cx: &Context<'_>) -> f64 {
    cx.outer_width - 0.5 * NARROW_TOLERANCE * cx.outer_spacing
}

/// The flow for [`Wall::narrow`].
pub fn narrow_flow(cx: &Context<'_>) -> Flow {
    cx.outer.with_width(narrow_width(cx) / UNITS_PER_MM).unwrap_or(cx.outer)
}

/// A spiral is a single line.
// Orca: PerimeterGenerator.cpp::keep_largest_contour_only
fn keep_largest(outer: &mut MultiPolygon, narrow: &mut MultiPolygon) {
    if outer.len() <= 1 && narrow.len() <= 1 {
        return;
    }
    let from = if outer.is_empty() { &mut *narrow } else { &mut *outer };
    let size = |part: &ExPolygonRef<'_>| part.contour().area();
    // The first of equals.
    *from = from.iter().rev().max_by(|a, b| size(a).total_cmp(&size(b))).into_iter().collect();
    if !outer.is_empty() {
        narrow.clear();
    }
}

impl Nest {
    fn push_level(&mut self, areas: &MultiPolygon, depth: u32, narrow: bool) {
        let level = depth as usize;
        if self.contours.len() <= level {
            self.contours.push(Vec::new());
            self.holes.push(Vec::new());
        }
        for area in areas.iter() {
            for (i, ring) in area.rings().enumerate() {
                let contour = i == 0;
                let list = if contour { &mut self.contours } else { &mut self.holes };
                list[level].push(self.loops.len());
                self.loops.push(Loop {
                    ring: ring.to_polygon(),
                    bounds: ring.bounds(),
                    depth,
                    contour,
                    narrow,
                    in_thin_wall: false,
                    in_narrow_wall: false,
                    children: Vec::new(),
                });
            }
        }
    }

    /// `gap` and `wall` are the widths, between the center lines of two outer walls, that gap fill and another wall need.
    fn mark_thin_walls(&mut self, cx: &Context<'_>, outer: &MultiPolygon, gap: f64, wall: f64) {
        if self.holes[0].is_empty() {
            return;
        }
        let mut mark = |width: f64, set: fn(&mut Loop)| {
            let slack = f64::from(rslicer_geometry::EPSILON);
            let mut reach = outer.offset_twice(-width / 2.0, width / 2.0 + slack, MITER).path_clipper();
            let mut inside = Pieces::default();
            for &hole in &self.holes[0] {
                let hole = &mut self.loops[hole];
                reach.clip_loops([&hole.ring[..]], Keep::Inside, &mut inside);
                if inside.is_empty() {
                    set(hole);
                }
            }
        };
        mark(gap, |hole| hole.in_thin_wall = true);
        if cx.config.walls.wall_sequence == WallSequence::InnerOuterInner {
            mark(wall, |hole| hole.in_narrow_wall = true);
        }
    }

    /// Removes inner walls over top surfaces. Returns the area of the removed ones, and of those that stay because they
    /// only graze one.
    fn remove_over(&mut self, top: &MultiPolygon, cx: &Context<'_>) -> (MultiPolygon, MultiPolygon) {
        let (mut removed, mut kept) = (Vec::new(), Vec::new());
        let bounds = top.bounds();
        for level in self.contours[1..].iter_mut().chain(&mut self.holes[1..]) {
            level.retain(|&i| {
                let wall = &self.loops[i];
                if !wall.bounds.intersects(bounds) {
                    return true;
                }
                let line = wall.ring.open_at(0);
                let over = length_in(top, &line);
                if over <= 0.0 {
                    return true;
                }
                let graze = over < line.length() - ROUNDING && over < 2.0 * cx.inner_width;
                let list = if graze { &mut kept } else { &mut removed };
                list.push(band(&wall.ring, cx.inner_spacing));
                graze
            });
        }
        (removed.merged(), kept.merged())
    }

    /// Makes trees of the loops: each goes under the one that it has to be printed next to.
    fn connect(&mut self) {
        let levels = self.contours.len();
        // The loops of a level are taken away when it is their turn, and never asked for after that.
        let loops = &self.loops;
        let index =
            |level: &Vec<usize>| (level.clone(), RingIndex::new(level.iter().map(|&i| &*loops[i].ring)));
        let (holes, contours): (Vec<_>, Vec<_>) =
            (self.holes.iter().map(index).collect(), self.contours.iter().map(index).collect());
        let find = |(level, rings): &(Vec<usize>, RingIndex<'_>), child: usize| {
            Some(level[rings.around(loops[child].ring[0]).next()?])
        };
        let mut children: Vec<(usize, usize)> = Vec::new();
        for (depth, level) in self.holes.iter_mut().enumerate() {
            for child in std::mem::take(level) {
                // Holes lie around smaller ones further out, or else in a contour.
                let parent = (depth + 1..levels)
                    .find_map(|t| find(&holes[t], child))
                    .or_else(|| (0..levels).rev().find_map(|t| find(&contours[t], child)));
                match parent {
                    Some(parent) => children.push((parent, child)),
                    None => level.push(child),
                }
            }
        }
        for depth in (1..levels).rev() {
            for child in std::mem::take(&mut self.contours[depth]) {
                match (0..depth).rev().find_map(|t| find(&contours[t], child)) {
                    Some(parent) => children.push((parent, child)),
                    None => self.contours[depth].push(child),
                }
            }
        }
        for (parent, child) in children {
            self.loops[parent].children.push(child);
        }
    }

    /// Puts the walls in order from the inside out.
    // Orca: PerimeterGenerator.cpp::traverse_loops
    fn trace(&self, cx: &Context<'_>, level: &[usize], thin: &[ThickPolyline], out: &mut Vec<Wall>) {
        let ends = |first: Point, last: Point, reversible| PathEnds { first, last, reversible };
        let ends: Vec<PathEnds> = level
            .iter()
            .map(|&i| ends(self.loops[i].ring[0], self.loops[i].ring[0], false))
            .chain(thin.iter().map(|line| ends(line.points[0], line.points[line.points.len() - 1], true)))
            .collect();
        for step in order_paths(&ends, Some(Point::ZERO)) {
            let Some(&index) = level.get(step.index) else {
                out.push(thin_wall(&thin[step.index - level.len()], step.reversed));
                continue;
            };
            let wall = &self.loops[index];
            if wall.contour {
                self.trace(cx, &wall.children, &[], out);
            }
            let along = wall.contour || wall.in_thin_wall;
            out.push(Wall {
                points: wall.ring.iter().chain(wall.ring.first()).copied().collect(),
                widths: None,
                inset: wall.depth,
                closed: true,
                hole: !wall.contour,
                narrow: wall.narrow,
                ccw: along == (cx.config.walls.wall_direction == WallDirection::CounterClockwise),
            });
            if !wall.contour {
                self.trace(cx, &wall.children, &[], out);
            }
        }
    }
}

fn thin_wall(line: &ThickPolyline, reversed: bool) -> Wall {
    let mut line = line.clone();
    if reversed {
        line.reverse();
    }
    let closed = line.is_loop();
    let widths = line.widths.iter().map(|&w| w as f32).collect();
    Wall { points: line.points, widths: Some(widths), closed, ccw: true, ..Wall::default() }
}

/// Lines where walls leave room for less than another wall.
fn fill_gaps(
    cx: &Context<'_>,
    gaps: &[MultiPolygon],
    min_width: f64,
    last: &mut MultiPolygon,
    reclaimed: &mut MultiPolygon,
    out: &mut Walls,
) {
    if gaps.iter().all(MultiPolygon::is_empty) {
        return;
    }
    let max_width = 2.0 * cx.inner_spacing;
    let wide = gaps.offset_twice(-max_width / 2.0, max_width / 2.0 + ROUNDING, MITER);
    let gaps = gaps.opened(min_width / 2.0).difference(&wide).simplify(cx.resolution);
    let min_length = cx.config.walls.filter_out_gap_fill * UNITS_PER_MM;
    let mut lines: Vec<ThickPolyline> =
        gaps.iter().flat_map(|gap| medial_axis(gap, min_width, max_width)).collect();
    lines.retain(|line| line.length() >= min_length);
    let covered = coverage(&lines, cx.height, &[&*last, &*reclaimed].map(SegmentTree::from));
    if !covered.is_empty() {
        *last = last.difference(&covered);
        *reclaimed = reclaimed.difference(&covered);
    }
    out.gaps = lines;
}

/// The area that lines cover, whose widths are spacings. Those far from `areas` are left out, as most run between walls.
fn coverage(lines: &[ThickPolyline], height: f64, areas: &[SegmentTree]) -> MultiPolygon {
    let extra = height * (1.0 - std::f64::consts::FRAC_PI_4) * UNITS_PER_MM;
    let strokes = lines.iter().flat_map(|line| {
        line.points.windows(2).zip(line.widths.windows(2)).map(|(points, widths)| Stroke {
            points,
            radius: ((widths[0] + widths[1]) / 2.0 + extra) / 2.0 + ROUNDING,
        })
    });
    rslicer_print::coverage(strokes.filter(|stroke| {
        let middle = stroke.points[0].midpoint(stroke.points[1]);
        let reach = stroke.radius + stroke.points[0].distance(stroke.points[1]) / 2.0 + ROUNDING;
        areas.iter().any(|area| area.contains(middle) || area.nearest_within(middle, reach).is_some())
    }))
}

/// What the walls leave for infill, given what lies within the innermost ones.
fn leave_infill(
    cx: &Context<'_>,
    count: u32,
    last: &MultiPolygon,
    top: Option<&MultiPolygon>,
    reclaimed: &MultiPolygon,
    out: &mut Walls,
) {
    let edge = match count {
        0 => 0.0,
        1 => cx.outer_spacing / 2.0,
        _ => cx.inner_spacing / 2.0,
    };
    let (mut overlap, mut top_overlap) = (0.0, 0.0);
    if edge > 0.0 {
        (overlap, top_overlap) = cx.overlaps(edge + cx.solid_spacing / 2.0);
    }
    let slack = cx.solid_spacing * (1.0 - OVERLAP_TOLERANCE) / 2.0;
    let last = last.simplify(cx.object.print.output.resolution * UNITS_PER_MM);
    let shrink = |slack: f64, grow: f64| last.offset_twice(overlap - edge - slack, grow, MITER);
    out.fill = shrink(slack, slack);
    out.without_overlap = if slack > overlap { shrink(slack, slack - overlap) } else { last.offset(-edge) };
    if let Some(top) = top.filter(|top| !top.is_empty()) {
        out.fill = out.fill.union(&top.offset(top_overlap));
        out.without_overlap = out.without_overlap.union(top);
    }
    if !reclaimed.is_empty() {
        out.fill = out.fill.union(reclaimed);
        out.without_overlap = out.without_overlap.union(reclaimed);
    }
}
