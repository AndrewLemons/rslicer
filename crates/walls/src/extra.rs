//! Extra lines that carry infill across overhangs, each held by the one before.

use rslicer_geometry::{
    AreaIndex, AreaOps, Join, Keep, MultiPolygon, Path, Point, PointGrid, PointPool, Polyline, RectIndex,
    Ring, SegmentTree, UNITS_PER_MM, bridging_direction, convex_hull, medial_axis,
};

use crate::context::Context;

/// How far the lines reach into what is supported, in mm.
const MARGIN: f64 = 3.0;

/// Returns the lines in printing order and the area they fill. `supported` is the layer below with half a nozzle around.
// Orca: PerimeterGenerator.cpp::generate_extra_perimeters_over_overhangs
pub fn over_overhangs(
    cx: &Context<'_>,
    area: &MultiPolygon,
    supported: &AreaIndex<&MultiPolygon>,
) -> (Vec<Polyline>, MultiPolygon) {
    let spacing = cx.overhang.spacing() * UNITS_PER_MM;
    let width = cx.overhang.width() * UNITS_PER_MM;
    let below = supported.near(area.bounds(), 0.0);
    let overhangs = area.difference(&below);
    if overhangs.is_empty() {
        return Default::default();
    }
    let reach = (MARGIN * UNITS_PER_MM).min(spacing * f64::from(cx.config.walls.wall_loops + 1));
    let anchors = area.intersection(&below);
    let infill = anchors.difference(&overhangs.offset_with(reach + 0.1 * width, Join::Square));
    let below = SegmentTree::from(&below);
    let (mut lines, mut unfilled) = (Vec::new(), Vec::new());
    let mut covered = Vec::new();
    for part in area.difference(&infill).iter() {
        let hanging = part.intersection(&overhangs);
        if hanging.is_empty() {
            continue;
        }
        let grown = part.offset(1.1 * spacing);
        let anchor = grown.intersection(&infill);
        let hull = convex_hull(anchor.points().iter().copied());
        let outline: f64 = hanging.rings().map(Ring::length).sum();
        let bridges = hanging.difference(&hull).area() < 0.2 * hanging.area()
            && bridging_direction(&hanging, &anchors).unsupported < 0.2 * outline;
        if bridges {
            continue;
        }

        let shrunk = part.offset(-0.1 * spacing);
        let mut found: Vec<Polyline> = Vec::new();
        let mut left = part.offset(0.1 * spacing).union(&anchor).offset(-0.6 * spacing);
        // Two more once the overhang is covered.
        let mut more = 2;
        while more >= 0 {
            let loops = shrunk.clip_rings(left.rings(), Keep::Inside);
            let next = left.union(&anchor).offset(-spacing).intersection(&grown);
            if next.is_empty() {
                let mut gap = left.offset(-0.3 * spacing).intersection(&grown);
                if gap.is_empty() {
                    gap = left.offset(0.5 * spacing);
                } else {
                    found.extend(joined(loops, spacing));
                }
                let middle = gap.iter().flat_map(|gap| medial_axis(gap, 0.75 * width, 3.0 * spacing));
                let middle: Vec<Polyline> = middle.map(|line| line.points.into()).collect();
                let middle = shrunk.clip_paths(middle.iter().map(|line| &**line), Keep::Inside);
                found.extend(joined(middle, spacing));
                left = next;
                break;
            }
            found.extend(joined(loops, spacing));
            if !next.overlaps(&hanging) {
                more -= 1;
            }
            if std::mem::replace(&mut left, next.clone()) == next {
                break;
            }
        }
        covered.push(part.to_owned());
        unfilled.extend(left.offset(0.5 * spacing).union(&anchor).iter().map(|part| part.to_owned()));
        found.retain(|line| line.len() > 1);
        lines.extend(in_order(found, &below, spacing));
    }
    (lines, covered.difference(&unfilled))
}

/// Joins lines whose ends are close.
// Orca: PerimeterGenerator.cpp::reconnect_polylines
fn joined(lines: Vec<Polyline>, reach: f64) -> Vec<Polyline> {
    let mut out: Vec<Polyline> = Vec::with_capacity(lines.len());
    let ends = |line: &Polyline| (line[0], line[line.len() - 1]);
    let mut lines: Vec<Option<Polyline>> =
        lines.into_iter().filter(|line| line.len() > 1).map(Some).collect();
    let mut grid = PointGrid::new((reach.ceil() as i32).max(1));
    for (i, line) in lines.iter().enumerate() {
        for p in line.iter().flat_map(|line| [line[0], line[line.len() - 1]]) {
            grid.insert(p, i);
        }
    }
    for i in 0..lines.len() {
        let Some(mut line) = lines[i].take() else { continue };
        // The lines come in the order in which they were cut, so the first that fits usually goes on where this one ends.
        let mut after = i;
        loop {
            let (first, last) = ends(&line);
            let near =
                [first, last].into_iter().flat_map(|p| grid.within(p).map(move |(q, &j)| (p.distance(q), j)));
            let fits = near.filter(|&(distance, j)| distance < reach && j > after && lines[j].is_some());
            let Some(j) = fits.map(|(_, j)| j).min() else { break };
            after = j;
            let Some(mut next) = lines[j].take() else { break };
            let (from, to) = ends(&next);
            if last.distance(from) < reach {
                line.append(&next);
            } else if last.distance(to) < reach {
                next.reverse();
                line.append(&next);
            } else {
                if first.distance(to) >= reach {
                    next.reverse();
                }
                next.append(&line);
                line = next;
            }
        }
        out.push(line);
    }
    out
}

/// Starts with the lines that rest on something and goes on with those that touch printed ones.
// Orca: PerimeterGenerator.cpp::sort_extra_perimeters
fn in_order(mut lines: Vec<Polyline>, below: &SegmentTree, spacing: f64) -> Vec<Polyline> {
    let depth = |p: &Point| below.signed_distance(*p);
    let Some(first) = lines.first_mut() else { return lines };
    let closed = first[0] == first[first.len() - 1];
    let deepest =
        (0..first.len()).min_by(|&a, &b| depth(&first[a]).total_cmp(&depth(&first[b]))).unwrap_or(0);
    if closed && depth(&first[deepest]) <= 0.0 {
        *first = Ring::new(&first[1..]).open_at(deepest.checked_sub(1).unwrap_or(first.len() - 2));
    } else {
        lines.reverse();
    }
    let rests = |line: &Polyline| depth(&line[0]) <= 0.0 || depth(&line[line.len() - 1]) <= 0.0;
    lines.sort_by_key(|line| !rests(line));
    let anchored = lines.partition_point(rests);

    let bounds = RectIndex::new(lines.iter().map(|line| line.bounds().inflated(1.5 * spacing)).collect());
    let trees: Vec<SegmentTree> = lines.iter().map(|line| SegmentTree::from_paths([&**line])).collect();
    let reaches =
        |a: usize, b: usize| lines[a].iter().any(|&p| trees[b].nearest_within(p, 1.5 * spacing).is_some());
    let touches: Vec<Vec<usize>> = (0..lines.len())
        .map(|a| {
            let near = bounds.near(bounds.boxes()[a]).into_iter();
            near.filter(|&b| a != b && (reaches(a, b) || reaches(b, a))).collect()
        })
        .collect();
    // Outwards from the anchored lines.
    let mut reached: Vec<usize> = (0..anchored).collect();
    let mut is_reached: Vec<bool> = (0..lines.len()).map(|line| line < anchored).collect();
    let mut next = 0;
    while next < reached.len() {
        for &other in &touches[reached[next]] {
            if !std::mem::replace(&mut is_reached[other], true) {
                reached.push(other);
            }
        }
        next += 1;
    }
    reached.extend((0..lines.len()).filter(|&line| !is_reached[line]));
    let mut rank = vec![0; lines.len()];
    for (i, &line) in reached.iter().enumerate() {
        rank[line] = i;
    }

    // How many of those it touches have to come first.
    let mut waiting_for: Vec<usize> =
        (0..lines.len()).map(|i| touches[i].iter().filter(|&&other| rank[other] < rank[i]).count()).collect();
    // Two ends for each line.
    let mut open = PointPool::new(lines.iter().flat_map(|line| [line[0], line[line.len() - 1]]));
    let make_ready = |open: &mut PointPool, line: usize| {
        open.insert(2 * line);
        open.insert(2 * line + 1);
    };
    for line in (0..lines.len()).filter(|&line| waiting_for[line] == 0) {
        make_ready(&mut open, line);
    }
    let mut at = lines[0][0];
    let mut out: Vec<Polyline> = Vec::with_capacity(lines.len());
    while let Some(end) = open.nearest(at) {
        let (i, reversed) = (end / 2, end % 2 == 1);
        open.remove(2 * i);
        open.remove(2 * i + 1);
        for &other in touches[i].iter().filter(|&&other| rank[other] > rank[i]) {
            waiting_for[other] -= 1;
            if waiting_for[other] == 0 {
                make_ready(&mut open, other);
            }
        }
        let mut line = lines[i].clone();
        if reversed {
            line.reverse();
        }
        at = line[line.len() - 1];
        match out.last_mut() {
            Some(last) if last[last.len() - 1].distance(line[0]) < 2.0 * spacing => last.append(&line),
            _ => out.push(line),
        }
    }
    out.retain(|line| Path::length(line) > 3.0 * spacing);
    out
}
