use std::{cmp::Reverse, collections::BinaryHeap};

use crate::{Point, kdtree::ShrinkingKdTree};

/// Where a path to be ordered starts and ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PathEnds {
    pub first: Point,
    pub last: Point,
    /// Whether it may be travelled from `last` to `first`.
    pub reversible: bool,
}

/// One path in the chosen order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Step {
    pub index: usize,
    pub reversed: bool,
}

/// Orders points for short travel. See [`order_paths`].
// Orca: ShortestPath.cpp::chain_points
pub fn order_points(points: &[Point], start: Option<Point>) -> Vec<usize> {
    let paths: Vec<_> = points.iter().map(|&p| PathEnds { first: p, last: p, reversible: true }).collect();
    order_paths(&paths, start).into_iter().map(|step| step.index).collect()
}

/// Orders and orients paths so that the travel between them is short.
///
/// With `start`, the path end nearest to it comes first. The result is a good tour, not the optimum: greedy matching of
/// the closest ends, then local improvement. It does not depend on anything but the input.
// Orca: ShortestPath.cpp::chain_segments_greedy_constrained_reversals and chain_polylines
pub fn order_paths(paths: &[PathEnds], start: Option<Point>) -> Vec<Step> {
    let mut steps = match paths {
        [] => return Vec::new(),
        [only] => {
            let reversed = only.reversible
                && start.is_some_and(|s| s.distance_sq(only.last) < s.distance_sq(only.first));
            return vec![Step { index: 0, reversed }];
        }
        _ => join_closest_ends(paths, start),
    };
    improve(paths, start, &mut steps);
    steps
}

/// How a free end of a partial chain can be used once the chain holds a path that cannot be reversed.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Either,
    /// The chain is entered here.
    Head,
    /// The chain is left here.
    Tail,
}

impl Role {
    fn opposite(self) -> Self {
        match self {
            Self::Either => Self::Either,
            Self::Head => Self::Tail,
            Self::Tail => Self::Head,
        }
    }

    fn joins(self, other: Self) -> bool {
        self == Self::Either || self != other
    }
}

/// Repeatedly joins the two closest free ends of different chains. End `2 i` is the first point of path `i`, end
/// `2 i + 1` its last point.
fn join_closest_ends(paths: &[PathEnds], start: Option<Point>) -> Vec<Step> {
    const NONE: usize = usize::MAX;
    let ends: Vec<Point> = paths.iter().flat_map(|p| [p.first, p.last]).collect();
    let mut roles: Vec<Role> = paths
        .iter()
        .flat_map(|p| if p.reversible { [Role::Either; 2] } else { [Role::Head, Role::Tail] })
        .collect();
    let mut free = ShrinkingKdTree::new(ends.iter().copied());
    // For a free end, the free end at the other side of its chain.
    let mut far_end: Vec<usize> = (0..ends.len()).map(|e| e ^ 1).collect();
    let mut joined = vec![NONE; ends.len()];

    let entry = start.and_then(|s| free.nearest_where(s, |e| roles[e] != Role::Tail)).map(|(e, _)| e);
    if let Some(entry) = entry {
        free.remove(entry);
        roles[entry] = Role::Head;
        roles[entry ^ 1] = Role::Tail;
    }

    let closest = |e: usize, free: &ShrinkingKdTree<i32, 2>, roles: &[Role], far_end: &[usize]| {
        let accept = |other: usize| other != e && other != far_end[e] && roles[e].joins(roles[other]);
        free.nearest_where(ends[e], accept)
            .map(|(other, _)| Reverse((ends[e].distance_sq(ends[other]), e, other)))
    };
    // Candidates only disappear, so a stale entry is a lower bound and refreshing it on demand keeps the order exact.
    let mut candidates: BinaryHeap<_> = (0..ends.len())
        .filter(|&e| free.contains(e))
        .filter_map(|e| closest(e, &free, &roles, &far_end))
        .collect();
    while let Some(Reverse((_, a, b))) = candidates.pop() {
        if !free.contains(a) {
            continue;
        }
        if !free.contains(b) || far_end[a] == b || !roles[a].joins(roles[b]) {
            candidates.extend(closest(a, &free, &roles, &far_end));
            continue;
        }
        free.remove(a);
        free.remove(b);
        (joined[a], joined[b]) = (b, a);
        let (a_far, b_far) = (far_end[a], far_end[b]);
        (far_end[a_far], far_end[b_far]) = (b_far, a_far);
        // One side with a fixed direction fixes the other.
        let role = if roles[a] == Role::Either { roles[b].opposite() } else { roles[a] };
        (roles[a_far], roles[b_far]) = (role.opposite(), role);
    }

    let mut enter = entry.unwrap_or_else(|| {
        (0..ends.len())
            .find(|&e| joined[e] == NONE && roles[e] != Role::Tail)
            .expect("a chain has an end that can be entered")
    });
    let mut steps = Vec::with_capacity(paths.len());
    loop {
        steps.push(Step { index: enter / 2, reversed: enter % 2 == 1 });
        enter = joined[enter ^ 1];
        if enter == NONE {
            break;
        }
    }
    debug_assert_eq!(steps.len(), paths.len());
    steps
}

/// Reverses runs of steps and moves short runs elsewhere while that shortens the travel.
fn improve(paths: &[PathEnds], start: Option<Point>, steps: &mut [Step]) {
    const PASSES: usize = 6;
    /// Longest move considered when there are many paths; greedy joining leaves mostly local flaws.
    const WINDOW: usize = 40;
    const LONGEST_MOVED_RUN: usize = 3;

    let n = steps.len();
    let window = if n <= 200 { n } else { WINDOW };
    let enter = |s: Step| if s.reversed { paths[s.index].last } else { paths[s.index].first };
    let leave = |s: Step| if s.reversed { paths[s.index].first } else { paths[s.index].last };
    let travel = |from: Option<Point>, to: Option<Point>| from.zip(to).map_or(0.0, |(a, b)| a.distance(b));

    for _ in 0..PASSES {
        let mut improved = false;
        for i in 0..n {
            let before = if i == 0 { start } else { Some(leave(steps[i - 1])) };

            // Reverse the order of steps i..=j: either travelling the run backwards, or keeping the direction of each
            // path. The latter mends a zigzag that was joined up in the wrong order.
            let mut can_turn = true;
            let (mut inner, mut inner_swapped) = (0.0, 0.0);
            for j in i..n.min(i + window) {
                can_turn &= paths[steps[j].index].reversible;
                if j > i {
                    inner += leave(steps[j - 1]).distance(enter(steps[j]));
                    inner_swapped += leave(steps[j]).distance(enter(steps[j - 1]));
                }
                let after = steps.get(j + 1).map(|&s| enter(s));
                let (first, last) = (Some(enter(steps[i])), Some(leave(steps[j])));
                let now = travel(before, first) + travel(last, after);
                let turned =
                    if can_turn { travel(before, last) + travel(first, after) } else { f64::INFINITY };
                let swapped = inner_swapped - inner
                    + travel(before, Some(enter(steps[j])))
                    + travel(Some(leave(steps[i])), after);
                if now - turned.min(swapped) <= 1.0 {
                    continue;
                }
                steps[i..=j].reverse();
                if turned <= swapped {
                    steps[i..=j].iter_mut().for_each(|s| s.reversed = !s.reversed);
                } else {
                    std::mem::swap(&mut inner, &mut inner_swapped);
                }
                improved = true;
            }

            // Move steps i..k into the gap before step j, either way round.
            for k in i + 1..=n.min(i + LONGEST_MOVED_RUN) {
                let (first, last) = (Some(enter(steps[i])), Some(leave(steps[k - 1])));
                let next = steps.get(k).map(|&s| enter(s));
                let removed = travel(before, first) + travel(last, next) - travel(before, next);
                if removed <= 1.0 {
                    continue;
                }
                let can_turn = steps[i..k].iter().all(|s| paths[s.index].reversible);
                let mut best = (1.0, i, false);
                for j in (i.saturating_sub(window)..i).chain(k + 1..=n.min(k + window)) {
                    let from = if j == 0 { start } else { Some(leave(steps[j - 1])) };
                    let to = steps.get(j).map(|&s| enter(s));
                    let gain = removed + travel(from, to);
                    let straight = gain - travel(from, first) - travel(last, to);
                    if straight > best.0 {
                        best = (straight, j, false);
                    }
                    let turned = gain - travel(from, last) - travel(first, to);
                    if can_turn && turned > best.0 {
                        best = (turned, j, true);
                    }
                }
                let (_, j, turn) = best;
                if j == i {
                    continue;
                }
                if turn {
                    steps[i..k].reverse();
                    steps[i..k].iter_mut().for_each(|s| s.reversed = !s.reversed);
                }
                if j < i {
                    steps[j..k].rotate_right(k - i);
                } else {
                    steps[i..j].rotate_left(k - i);
                }
                improved = true;
                break;
            }
        }
        if !improved {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn total(paths: &[PathEnds], start: Option<Point>, steps: &[Step]) -> f64 {
        let mut at = start;
        let mut sum = 0.0;
        for s in steps {
            let p = paths[s.index];
            assert!(p.reversible || !s.reversed);
            let (enter, leave) = if s.reversed { (p.last, p.first) } else { (p.first, p.last) };
            sum += at.map_or(0.0, |a| a.distance(enter));
            at = Some(leave);
        }
        sum
    }

    fn assert_permutation(steps: &[Step], n: usize) {
        let mut seen: Vec<usize> = steps.iter().map(|s| s.index).collect();
        seen.sort_unstable();
        assert!(seen.into_iter().eq(0..n));
    }

    fn scattered(n: i32, reversible: impl Fn(i32) -> bool) -> Vec<PathEnds> {
        (0..n)
            .map(|i| {
                let first = Point::new(i.wrapping_mul(7919) % 100_003, i.wrapping_mul(104_729) % 99_991);
                let last = Point::new(first.x + i * 31 % 4001 - 2000, first.y + i * 17 % 4003 - 2000);
                PathEnds { first, last, reversible: reversible(i) }
            })
            .collect()
    }

    // Orca: test_shortest_path.cpp and fff_print "Chained path" cases.
    #[test]
    fn collinear_points_in_order() {
        let points = [(0, 0), (30, 0), (10, 0), (40, 0), (20, 0)].map(|(x, y)| Point::new(x * 1000, y));
        assert_eq!(order_points(&points, Some(Point::new(-5, 0))), [0, 2, 4, 1, 3]);
        assert_eq!(order_points(&points, Some(Point::new(50_000, 0))), [3, 1, 4, 2, 0]);
        assert!(order_points(&[], None).is_empty());
    }

    #[test]
    fn zigzag_reverses_every_other_line() {
        let lines: Vec<_> = (0..40)
            .map(|i| i * 17 % 40)
            .map(|y| PathEnds {
                first: Point::new(0, y * 1000),
                last: Point::new(50_000, y * 1000),
                reversible: true,
            })
            .collect();
        let steps = order_paths(&lines, Some(Point::ZERO));
        assert_permutation(&steps, 40);
        // The optimum is 39 000. One crossing of the pattern alone would add 50 000.
        assert!(total(&lines, Some(Point::ZERO), &steps) <= 45_000.0);
    }

    #[test]
    fn respects_direction_and_start() {
        for (n, every) in [(2, 1), (3, 2), (50, 2), (400, 3), (400, 1), (1500, 1000)] {
            let paths = scattered(n, |i| i % every != 0);
            for start in [None, Some(Point::new(50_000, 50_000))] {
                let steps = order_paths(&paths, start);
                assert_permutation(&steps, n as usize);
                total(&paths, start, &steps);
                assert_eq!(steps, order_paths(&paths, start));
            }
        }
    }

    #[test]
    fn close_to_the_expected_optimum() {
        // The best tour through n random points in a square of area A approaches 0.7124 √(n A).
        let points: Vec<Point> = scattered(2000, |_| true).iter().map(|p| p.first).collect();
        let order = order_points(&points, None);
        let length: f64 = order.windows(2).map(|w| points[w[0]].distance(points[w[1]])).sum();
        let optimum = 0.7124 * (2000.0f64 * 1e10).sqrt();
        assert!(length < 1.25 * optimum, "{:.3}", length / optimum);
    }

    #[test]
    fn coincident_ends() {
        let same = [PathEnds { first: Point::ZERO, last: Point::ZERO, reversible: false }; 20];
        assert_permutation(&order_paths(&same, None), 20);
    }
}
