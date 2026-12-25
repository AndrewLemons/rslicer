//! Walls of variable width for an island.

use rslicer_config::enums::{WallDirection, WallSequence};
use rslicer_geometry::{
    AreaIndex, AreaOps, Cap, ExPolygonRef, Keep, MITER, MultiPolygon, Path, PathClipper, UNITS_PER_MM, carry,
    split_line, stroke,
};
use rslicer_print::LayerId;

use crate::arachne::{Arachne, Bead, Params};
use crate::context::{Context, OVERLAP_TOLERANCE, ROUNDING, Wall, Walls};
use crate::one_wall::length_in;
use crate::order;

// Orca: PerimeterGenerator.cpp::PerimeterGenerator::process_arachne
pub fn walls(cx: &Context<'_>, island: ExPolygonRef<'_>, arachne: &mut Arachne) -> Walls {
    let count = cx.wall_count();
    let precise = cx.precise();
    let margin = (cx.outer_width - cx.outer_spacing) / 2.0;
    let area = island.simplify(cx.resolution).offset(if precise { -2.0 * margin } else { -margin });
    let params = params(cx, if precise { -margin } else { 0.0 });
    let is_shell = cx.layer == LayerId::FIRST || cx.above.is_none();
    let mut generate =
        |area: &MultiPolygon, count, params: &Params| arachne.fill(area, count, is_shell, params);

    let mut top = MultiPolygon::new();
    let (mut beads, mut rest) = match cx.above.filter(|_| cx.one_wall_on_top()) {
        Some(above) if count > 1 => one_wall(cx, &area, count, &params, above, &mut top, &mut generate),
        _ => generate(&area, count, &params),
    };
    beads.retain(|bead| bead.points.len() > 1);
    let levels = beads.iter().map(|bead| bead.inset + 1).max().unwrap_or(0);

    let along = cx.config.walls.wall_direction == WallDirection::CounterClockwise;
    let pair = beads.len() == 2;
    let to_wall = |bead: Bead| {
        let contour = bead.is_contour();
        Wall {
            inset: bead.inset,
            closed: bead.closed,
            hole: bead.closed && !contour,
            ccw: along == (contour || pair),
            points: bead.points,
            widths: Some(bead.widths),
            narrow: false,
        }
    };
    let mut walls: Vec<Wall> = beads.into_iter().map(to_wall).collect();
    if !top.is_empty() && !cx.top_replaces_walls() {
        order::number_by_depth(&mut walls, reach(cx));
    }
    let mut out = Walls { walls: put_in_order(cx, walls), ..Walls::default() };

    let half = if levels == 1 { (cx.outer_spacing + cx.inner_spacing) / 4.0 } else { cx.inner_spacing / 2.0 };
    if rest.offset(-half).is_empty() {
        rest.clear();
    }
    let base = match levels {
        0 => 0.0,
        1 => cx.outer_spacing,
        _ => cx.inner_spacing,
    };
    let (overlap, top_overlap) = cx.overlaps(base);
    let slack = cx.solid_spacing * (1.0 - OVERLAP_TOLERANCE) / 2.0;
    let rest = rest.simplify(cx.object.print.output.resolution * UNITS_PER_MM);
    out.fill = rest.offset_twice(-slack, overlap + slack, MITER);
    out.without_overlap = rest.offset_twice(-slack, slack, MITER);
    if !top.is_empty() {
        out.fill = out.fill.union(&top.offset(top_overlap));
        out.without_overlap = out.without_overlap.union(&top);
    }
    out
}

// Orca: Arachne/WallToolPaths.cpp::make_paths_params
fn params(cx: &Context<'_>, outer_inset: f64) -> Params {
    let beads = &cx.object.config.beads;
    let nozzles = cx.object.tools.nozzles().iter();
    let nozzle = nozzles.map(|n| n.diameter).fold(f64::INFINITY, f64::min) * UNITS_PER_MM;
    let min_bead = if cx.number == 0 { beads.initial_layer_min_bead_width } else { beads.min_bead_width };
    Params {
        outer_spacing: cx.outer_spacing,
        inner_spacing: cx.inner_spacing,
        outer_inset,
        layer_height: cx.height,
        min_bead_width: min_bead.of(nozzle),
        min_feature_size: beads.min_feature_size.of(nozzle),
        min_length_factor: beads.min_length_factor,
        transition_length: beads.wall_transition_length.of(nozzle),
        transition_angle: beads.wall_transition_angle.to_radians(),
        transition_deviation: beads.wall_transition_filter_deviation.of(nozzle),
        distribution_count: beads.wall_distribution_count,
        resolution: beads.wall_maximum_resolution * UNITS_PER_MM,
        max_deviation: beads.wall_maximum_deviation * UNITS_PER_MM,
    }
}

/// The distance between an outer wall and the next, and between inner walls.
fn reach(cx: &Context<'_>) -> [f64; 2] {
    let to_second = if cx.precise() { cx.outer_spacing } else { cx.outer_spacing / 2.0 };
    [to_second + cx.inner_spacing / 2.0, cx.inner_spacing]
}

fn put_in_order(cx: &Context<'_>, walls: Vec<Wall>) -> Vec<Wall> {
    let sequence = cx.config.walls.wall_sequence;
    let on_bed = cx.number == 0;
    let outer_first = sequence == WallSequence::OuterInner
        || if on_bed { cx.outer_first_for_brim() } else { sequence == WallSequence::InnerOuterInner };
    let mut walls = order::by_neighbours(walls, outer_first);
    if sequence == WallSequence::InnerOuterInner && !on_bed && walls.len() > 2 {
        walls = order::by_proximity(walls, reach(cx));
        order::sandwich(&mut walls, false);
    }
    // In a ring of two lines, the hole is printed first.
    let in_pair = walls.len() == 2 && walls[1].hole;
    if in_pair && sequence != WallSequence::OuterInner && !cx.outer_first_for_brim() {
        walls.reverse();
    }
    walls
}

type Generated = (Vec<Bead>, MultiPolygon);

/// One wall around everything, and the others only where something covers them. `top` becomes the uncovered area.
fn one_wall(
    cx: &Context<'_>,
    area: &MultiPolygon,
    count: u32,
    params: &Params,
    above: &AreaIndex<&MultiPolygon>,
    top: &mut MultiPolygon,
    generate: &mut impl FnMut(&MultiPolygon, u32, &Params) -> Generated,
) -> Generated {
    let (mut outer, mut rest) = generate(area, 1, params);
    let above = above.near(area.bounds(), 0.0);
    let below = cx.below.map(|below| below.near(area.bounds(), 0.0));
    let find_top = |inside: &MultiPolygon| {
        let open = inside.difference(&above);
        if open.is_empty() {
            return None;
        }
        let mut flat = open.clone();
        if let Some(below) = &below {
            flat = flat.difference(&open.difference(below).offset(cx.outer_spacing.max(cx.inner_width)));
        }
        let setting =
            cx.config.walls.min_width_top_surface.over(cx.inner_width / UNITS_PER_MM) * UNITS_PER_MM;
        let min_width = (cx.outer_spacing / 4.0 + ROUNDING).max(setting / 4.0);
        let flat = flat.offset_twice(-min_width, min_width + 0.85 * cx.inner_width, MITER);
        Some(flat.intersection(inside))
    };

    // Where the area is too narrow for two walls, a single one is wider than it should be. Then the outer walls are
    // taken from the full set, unless a top surface is there.
    let tolerance = cx.outer_spacing / 10.0;
    let widest = outer.iter().flat_map(|bead| &bead.widths).copied().fold(0.0, f32::max);
    if f64::from(widest) > cx.outer_spacing + 2.0 * tolerance {
        let inside = area.offset(-(cx.outer_spacing + params.outer_inset));
        if let Some(open) = find_top(&inside) {
            let (all, _) = generate(area, count, params);
            let first: Vec<Bead> = all.into_iter().filter(|bead| bead.inset == 0).collect();
            let zone = open.offset(cx.outer_spacing);
            if !first.is_empty() && length_off(&outer, &first, &zone, tolerance) > cx.inner_width {
                rest = inside.difference(&footprint(&first).snug());
                outer = first;
            }
        }
    }

    let Some(open) = find_top(&rest) else { return generate(area, count, params) };
    *top = open;
    let clip = cx.top_replaces_walls();
    let region = if clip { rest } else { rest.difference(top) };
    let inner_params = Params { outer_spacing: cx.inner_spacing, outer_inset: 0.0, ..params.clone() };
    let (mut inner, rest) = generate(&region.offset(params.outer_inset), count - 1, &inner_params);
    if clip {
        let kept = cut_over(cx, &mut inner, top);
        *top = top.difference(&kept);
    }
    if !outer.is_empty() {
        inner.iter_mut().for_each(|bead| bead.inset += 1);
    }
    outer.append(&mut inner);
    (outer, top.union(&rest))
}

/// Length of the outer walls that are neither close to the other ones nor in `except`.
fn length_off(walls: &[Bead], others: &[Bead], except: &MultiPolygon, tolerance: f64) -> f64 {
    let close = stroke(others.iter().map(|bead| Path::new(&bead.points)), tolerance, MITER, Cap::Butt);
    let paths = walls.iter().map(|bead| Path::new(&bead.points));
    close.union(except).clip_paths(paths, Keep::Outside).iter().map(|p| p.length()).sum()
}

/// The area that lines cover.
fn footprint(beads: &[Bead]) -> MultiPolygon {
    let mut parts = Vec::new();
    for bead in beads {
        for (ends, widths) in bead.points.windows(2).zip(bead.widths.windows(2)) {
            let width = f64::from(widths[0].max(widths[1]));
            parts.push(stroke([Path::new(ends)], width / 2.0, MITER, Cap::Butt));
        }
    }
    parts.merged()
}

/// Cuts inner walls off where they run over a top surface. Returns the area of walls that stay whole, because only a bit
/// of them does.
// Orca: PerimeterGenerator.cpp::clip_inner_walls_over_top
fn cut_over(cx: &Context<'_>, beads: &mut Vec<Bead>, top: &MultiPolygon) -> MultiPolygon {
    let bounds = top.bounds();
    let mut clipper: Option<PathClipper> = None;
    let mut kept_whole = Vec::new();
    let mut out = Vec::with_capacity(beads.len());
    for bead in beads.drain(..) {
        let line = Path::new(&bead.points);
        let over = if line.bounds().intersects(bounds) { length_in(top, line) } else { 0.0 };
        if over <= 0.0 {
            out.push(bead);
            continue;
        }
        let length = line.length();
        if over >= length - ROUNDING {
            continue;
        }
        let clipper = clipper.get_or_insert_with(|| top.offset(cx.inner_width / 2.0).path_clipper());
        let end = bead.points.len() - usize::from(bead.closed);
        let source = &bead.points[..end];
        let widths: Vec<f64> = bead.widths[..end].iter().map(|&w| f64::from(w)).collect();
        let mut pieces = split_line(clipper, source, bead.closed);
        pieces.retain(|(.., inside)| !inside);
        let left: f64 = pieces.iter().map(|(_, points, _)| Path::new(points).length()).sum();
        if length - left < 2.0 * cx.inner_width {
            let widest = widths.iter().copied().fold(0.0, f64::max);
            kept_whole.push(stroke([line], widest / 2.0, MITER, Cap::Butt));
            out.push(bead);
            continue;
        }
        for (piece, points, _) in pieces {
            if Path::new(&points).length() >= cx.inner_width {
                let widths = carry(&piece, &points, source, &widths).into_iter().map(|w| w as f32).collect();
                out.push(Bead { points, widths, closed: false, ..bead });
            }
        }
    }
    *beads = out;
    kept_whole.merged()
}
