//! Operations on finished sets of lines, independent of the pattern.

use rslicer_geometry::{
    Cap, EPSILON, KdTree, Point, Segment, SegmentTree, glam::DVec2, segments_intersect, stroke,
};

use crate::lines::Lines;

const SLACK: f64 = EPSILON as f64;
const NONE: u32 = u32::MAX;

/// Turns each line into a strand of `count` lines `spacing` apart, which run around each other and form closed outlines.
// Orca: FillBase.cpp::multiline_fill
pub(crate) fn make_strands(lines: &mut Lines, count: u32, spacing: f64) {
    if count <= 1 || lines.is_empty() {
        return;
    }
    let mut out = Lines::default();
    if !count.is_multiple_of(2) {
        out.append(lines);
    }
    let first = if count.is_multiple_of(2) { 0.5 } else { 1.0 };
    for i in 0..count / 2 {
        let distance = (first + f64::from(i)) * spacing;
        // Arcs within 10 µm are as smooth as any printer gets.
        let cap = Cap::Round { tolerance: 1000.0_f64.min(0.25 * distance) };
        let outline = stroke(lines.iter(), distance, rslicer_geometry::MITER, cap);
        for ring in outline.rings() {
            out.extend_points(ring.iter().copied());
            out.push_point(ring[0]);
            out.end_line();
        }
    }
    *lines = out;
}

/// Joins ends that are at most `max_gap` apart, unless the joint would cross a line.
///
/// Ends that touch go first. Then come gaps between lines that run on in their usual direction, and the smallest first.
/// Without `turn`, lines keep their direction.
// Orca: FillBase.cpp::join_close_ends
pub(crate) fn join_close_ends(lines: &mut Lines, max_gap: f64, turn: bool) {
    let n = lines.len();
    if n < 2 || max_gap <= 0.0 {
        return;
    }
    let ends: Vec<Point> = lines.iter().flat_map(|l| [l[0], l[l.len() - 1]]).collect();
    let tree = KdTree::<i32, 2>::new(ends.iter().map(|p| [p.x, p.y]));
    let is_trailing = |end: u32| {
        let i = end as usize & !1;
        let d = ends[i + 1] - ends[i];
        let backwards = if d.x.abs() >= d.y.abs() { d.x < 0 } else { d.y < 0 };
        (end % 2 == 1) != backwards
    };
    let mut gaps: Vec<(bool, bool, f64, u32, u32)> = Vec::new();
    for (a, p) in ends.iter().enumerate() {
        tree.within([p.x, p.y], max_gap, |b, distance_sq| {
            if a < b && a / 2 != b / 2 && (turn || a % 2 != b % 2) {
                let distance = distance_sq.sqrt();
                let (a, b) = (a as u32, b as u32);
                let apart = distance > SLACK;
                gaps.push((apart, apart && (is_trailing(a) || is_trailing(b)), distance, a, b));
            }
        });
    }
    if gaps.is_empty() {
        return;
    }
    gaps.sort_by(|x, y| {
        (x.0, x.1).cmp(&(y.0, y.1)).then(x.2.total_cmp(&y.2)).then((x.3, x.4).cmp(&(y.3, y.4)))
    });

    let segments = gaps.iter().any(|g| g.0).then(|| SegmentTree::from_paths(lines.iter()));
    let mut partner = vec![NONE; 2 * n];
    let mut sets: Vec<u32> = (0..n as u32).collect();
    let find = |sets: &mut [u32], mut i: u32| {
        while sets[i as usize] != i {
            sets[i as usize] = sets[sets[i as usize] as usize];
            i = sets[i as usize];
        }
        i
    };
    for &(_, _, distance, a, b) in &gaps {
        if partner[a as usize] != NONE || partner[b as usize] != NONE {
            continue;
        }
        let (set_a, set_b) = (find(&mut sets, a / 2), find(&mut sets, b / 2));
        if set_a == set_b {
            continue;
        }
        if distance > 2.0 * SLACK {
            let (p, q) = (ends[a as usize].as_f64(), ends[b as usize].as_f64());
            let inset: DVec2 = (q - p) * (SLACK / distance);
            let gap = Segment::new(Point::from_f64(p + inset), Point::from_f64(q - inset));
            let mut crosses = segments.as_ref().is_some_and(|s| s.intersects(gap));
            tree.within([ends[a as usize].x, ends[a as usize].y], 2.0 * max_gap, |e, _| {
                crosses |= partner[e] != NONE
                    && segments_intersect(gap.a, gap.b, ends[e], ends[partner[e] as usize]);
            });
            if crosses {
                continue;
            }
        }
        partner[a as usize] = b;
        partner[b as usize] = a;
        sets[set_a.max(set_b) as usize] = set_a.min(set_b);
    }

    let mut out = Lines::default();
    let mut done = vec![false; n];
    // Lines that start free go first, so that they keep their direction.
    for side in [0, 1] {
        for line in 0..n as u32 {
            let mut end = 2 * line + side;
            if done[line as usize] || partner[end as usize] != NONE {
                continue;
            }
            loop {
                done[end as usize / 2] = true;
                let points = lines.get(end as usize / 2);
                if end.is_multiple_of(2) {
                    out.extend_points(points.iter().copied());
                } else {
                    out.extend_points(points.iter().rev().copied());
                }
                end = partner[(end ^ 1) as usize];
                if end == NONE {
                    break;
                }
            }
            out.end_line();
        }
    }
    *lines = out;
}

/// Joins the parts of strands that were cut where their outlines start.
// Orca: FillBase.cpp::join_cut_outlines
pub(crate) fn join_cut_strands(lines: &mut Lines, multiline: u32) {
    if multiline > 1 {
        join_close_ends(lines, SLACK, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(all: &[&[(i32, i32)]]) -> Lines {
        let mut out = Lines::default();
        for line in all {
            out.push(&line.iter().map(|&p| Point::from(p)).collect::<Vec<_>>());
        }
        out
    }

    #[test]
    fn joins_what_continues() {
        let mut found = lines(&[&[(0, 0), (1000, 0)], &[(1100, 0), (2000, 0)], &[(5000, 500), (3000, 500)]]);
        join_close_ends(&mut found, 600.0, true);
        assert_eq!(found, lines(&[&[(0, 0), (1000, 0), (1100, 0), (2000, 0)], &[(5000, 500), (3000, 500)]]));
    }

    #[test]
    fn joins_no_gap_with_a_line_in_it() {
        let apart = lines(&[&[(0, 0), (1000, 0)], &[(1500, 0), (3000, 0)], &[(1200, -5000), (1200, 5000)]]);
        let mut found = apart.clone();
        join_close_ends(&mut found, 600.0, true);
        assert_eq!(found, apart);
    }

    #[test]
    fn strands_go_around_lines() {
        let line = lines(&[&[(0, 0), (1_000_000, 0)]]);
        for (count, expected, outlines) in [(1, 1.0, 1), (2, 2.0, 1), (3, 3.0, 2), (4, 4.0, 2)] {
            let mut strand = line.clone();
            make_strands(&mut strand, count, 40_000.0);
            assert_eq!(strand.len(), outlines);
            let length = strand.length() / 1e6;
            assert!((expected..expected + 0.6).contains(&length), "{count}: {length}");
        }
    }
}
