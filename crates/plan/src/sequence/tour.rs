//! Short tours through points on the plate.

use rslicer_config::enums::PrintOrder;
use rslicer_geometry::{Point, order_points};

/// Up to this many points the shortest tour is found.
const EXACT: usize = 10;
const MAX_PASSES: usize = 1000;
/// Pairs of steps to compare at most, so that a layer with thousands of islands takes no longer than this allows. The tour is
/// a good one before that.
const MAX_PAIRS: usize = 1 << 25;
/// Rows closer than this are one, in units.
const MIN_ROW: f64 = 10_000.0;

/// Orders points so that the way through all of them and back is short. It starts near `start`.
// Orca: OrderingStrategies.cpp::order_points_with_strategy, ShortestPath.cpp::chain_points_with_postprocessing
pub(super) fn order(points: &[Point], strategy: PrintOrder, start: Option<Point>) -> Vec<usize> {
    match strategy {
        PrintOrder::Snake => snake(points, start),
        PrintOrder::BestOf => {
            let (a, b) = (short(points, start), snake(points, start));
            if measure(&b, points) < measure(&a, points) { b } else { a }
        }
        PrintOrder::Default | PrintOrder::ObjectList => short(points, start),
    }
}

/// Length of the round trip and of its longest step.
fn measure(tour: &[usize], points: &[Point]) -> (f64, f64) {
    let steps = (0..tour.len()).map(|i| distance(points, tour[i], tour[(i + 1) % tour.len()]));
    steps.fold((0.0, 0.0), |(sum, max), d| (sum + d, f64::max(max, d)))
}

fn distance(points: &[Point], a: usize, b: usize) -> f64 {
    points[a].distance(points[b])
}

fn nearest(tour: &[usize], points: &[Point], to: Point) -> usize {
    (0..tour.len()).min_by_key(|&i| points[tour[i]].distance_sq(to)).unwrap_or(0)
}

fn short(points: &[Point], start: Option<Point>) -> Vec<usize> {
    let mut tour;
    if points.len() <= EXACT {
        tour = shortest(points);
        if let Some(start) = start
            && tour.len() > 2
        {
            let first = nearest(&tour, points, start);
            tour.rotate_left(first);
            let last = tour.len() - 1;
            if distance(points, tour[0], tour[last]) < distance(points, tour[0], tour[1]) {
                tour[1..].reverse();
            }
        }
    } else {
        tour = order_points(points, start);
        // It also resolves all crossings, as a tour gets shorter without them.
        two_opt(&mut tour, points);
    }
    if start.is_none() {
        close(&mut tour, points);
    }
    tour
}

/// Ends the tour where the way back to its start is shortest, as the next layer starts there again.
// Orca: OrderingStrategies.cpp::tsp_rotate_minimize_closing
fn close(tour: &mut [usize], points: &[Point]) {
    let count = tour.len();
    let step_before = |i: usize| points[tour[i]].distance_sq(points[tour[(i + count - 1) % count]]);
    if let Some(first) = (0..count).min_by_key(|&i| step_before(i)) {
        tour.rotate_left(first);
    }
}

/// The shortest round trip, by the Held-Karp algorithm.
// Orca: OrderingStrategies.cpp::tsp_exact_cycle
fn shortest(points: &[Point]) -> Vec<usize> {
    let count = points.len();
    if count <= 3 {
        return (0..count).collect();
    }
    // `cost[visited * m + last]` for ways from point 0. Bit i of `visited` and `last` stand for point i + 1.
    let m = count - 1;
    let mut cost = vec![f64::INFINITY; (1 << m) * m];
    let mut from = vec![usize::MAX; cost.len()];
    for j in 0..m {
        cost[(1 << j) * m + j] = distance(points, 0, j + 1);
    }
    for visited in 1..1 << m {
        for j in 0..m {
            let c = cost[visited * m + j];
            if c == f64::INFINITY {
                continue;
            }
            for k in (0..m).filter(|k| visited >> k & 1 == 0) {
                let next = (visited | 1 << k) * m + k;
                let sum = c + distance(points, j + 1, k + 1);
                if sum < cost[next] {
                    (cost[next], from[next]) = (sum, visited * m + j);
                }
            }
        }
    }
    let all = ((1 << m) - 1) * m;
    let total = |j: &usize| cost[all + j] + distance(points, j + 1, 0);
    let last = (0..m).min_by(|a, b| total(a).total_cmp(&total(b))).unwrap_or(0);
    let mut tour = vec![0; count];
    let mut state = all + last;
    for slot in tour[1..].iter_mut().rev() {
        *slot = state % m + 1;
        state = from[state];
    }
    tour
}

/// Turns parts of the round trip around while that makes it shorter.
// Orca: OrderingStrategies.cpp::tsp_2opt_improve
fn two_opt(tour: &mut [usize], points: &[Point]) {
    let count = tour.len();
    if count < 4 {
        return;
    }
    let mut pairs = 0;
    for _ in 0..MAX_PASSES {
        let mut improved = false;
        for i in 0..count - 2 {
            pairs += count - i;
            if pairs > MAX_PAIRS {
                return;
            }
            for j in i + 2..count {
                let after = (j + 1) % count;
                if after == i {
                    continue;
                }
                let d = |a: usize, b: usize| distance(points, tour[a], tour[b]);
                if d(i, j) + d(i + 1, after) + 1.0 < d(i, i + 1) + d(j, after) {
                    tour[i + 1..=j].reverse();
                    improved = true;
                }
            }
        }
        if !improved {
            return;
        }
    }
}

/// Goes through rows of points, back and forth.
// Orca: OrderingStrategies.cpp::snake_core
fn snake(points: &[Point], start: Option<Point>) -> Vec<usize> {
    let mut tour: Vec<usize> = Vec::with_capacity(points.len());
    let height = row_height(points);
    let row_of = |i: &usize| (f64::from(points[*i].y) / height).floor() as i64;
    let mut by_row: Vec<usize> = (0..points.len()).collect();
    by_row.sort_by_key(|i| (row_of(i), points[*i].x));
    for row in by_row.chunk_by(|a, b| row_of(a) == row_of(b)) {
        let to = |i: usize| tour.last().map_or(0, |&last| points[last].distance_sq(points[i]));
        if to(row[0]) <= to(row[row.len() - 1]) {
            tour.extend(row);
        } else {
            tour.extend(row.iter().rev());
        }
    }
    two_opt(&mut tour, points);
    match start {
        Some(start) => {
            let first = nearest(&tour, points, start);
            tour.rotate_left(first);
        }
        None => close(&mut tour, points),
    }
    tour
}

/// Finds rows by the gaps between them.
// Orca: OrderingStrategies.cpp::compute_row_threshold
fn row_height(points: &[Point]) -> f64 {
    let mut ys: Vec<f64> = points.iter().map(|p| f64::from(p.y)).collect();
    ys.sort_by(f64::total_cmp);
    ys.dedup_by(|a, b| *a - *b <= 1.0);
    let (Some(first), Some(last)) = (ys.first(), ys.last()) else { return MIN_ROW };
    let fallback = ((last - first) * 0.02).max(MIN_ROW);
    let mut gaps: Vec<f64> = ys.windows(2).map(|w| w[1] - w[0]).collect();
    gaps.sort_by(f64::total_cmp);
    let (Some(&min), Some(&max)) = (gaps.first(), gaps.last()) else { return fallback };
    let median = gaps[gaps.len() / 2];
    let has_rows = ys.len() * 2 <= points.len() || max < min * 2.0;
    match has_rows {
        true if median < min * 1.5 => min * 0.5,
        true => median * 0.5,
        false => fallback,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mm(x: i32, y: i32) -> Point {
        Point::new(x * 100_000, y * 100_000)
    }

    #[test]
    fn grids_are_toured_without_crossings() {
        let points: Vec<_> = (0..4).flat_map(|y| (0..4).map(move |x| mm(x * 10, y * 10))).collect();
        for strategy in [PrintOrder::Default, PrintOrder::Snake, PrintOrder::BestOf] {
            let tour = order(&points, strategy, None);
            let mut all = tour.clone();
            all.sort_unstable();
            assert_eq!(all, (0..16).collect::<Vec<_>>());
            let (length, _) = measure(&tour, &points);
            assert!(length < 16.0 * 1_000_000.0 * 1.1, "{strategy:?}: {length}");
        }
    }

    #[test]
    fn few_points_are_toured_exactly_from_the_start() {
        let points = [mm(-1, 0), mm(20, 20), mm(20, 0), mm(0, 20), mm(10, 30)];
        assert_eq!(order(&points, PrintOrder::Default, Some(mm(21, -1))), [2, 1, 4, 3, 0]);
        assert_eq!(order(&points[..1], PrintOrder::Default, None), [0]);
        assert!(order(&[], PrintOrder::BestOf, None).is_empty());
    }
}
