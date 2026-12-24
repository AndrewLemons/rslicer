//! Joins pieces of lines and removes needless points.

use rslicer_geometry::{Point, PointGrid, Segment, UNITS_PER_MM};

use super::Bead;

const FIVE_MICRONS: f64 = 0.005 * UNITS_PER_MM;
const TEN_MICRONS: f64 = 2.0 * FIVE_MICRONS;
/// Points this close to a straight line, in units, do not matter.
const STRAIGHT: f64 = 10.0;
/// The change in area, in square units, that is worth a point.
const MAX_AREA_CHANGE: f64 = 2e-6 * UNITS_PER_MM * UNITS_PER_MM;

/// Joins the lines of an inset that end less than `reach` apart, and closes those that end where they start.
///
/// Lines with an outside keep their direction. They are not joined with those in the middle.
// Orca: Arachne/utils/PolylineStitcher.hpp::stitch and WallToolPaths.cpp::stitchToolPaths
pub fn stitch(mut lines: Vec<Bead>, reach: f64) -> Vec<Bead> {
    let mut ends = PointGrid::new((reach as i32).max(2) - 1);
    for (i, line) in lines.iter().enumerate() {
        ends.insert(line.points[0], (i, false));
        ends.insert(line.points[line.points.len() - 1], (i, true));
    }
    let reach = reach - 1.0;
    let mut used = vec![false; lines.len()];
    let (mut open, mut closed) = (Vec::new(), Vec::new());
    for start in 0..lines.len() {
        if used[start] {
            continue;
        }
        used[start] = true;
        let mut chain = std::mem::take(&mut lines[start]);
        // First on from its end, then on from its start.
        for backwards in [false, true] {
            if backwards {
                chain.reverse();
            }
            let mut length = chain.length();
            loop {
                let from = chain.points[chain.points.len() - 1];
                // Contours are rather closed, lines in the middle rather continued.
                let to_start = from.distance(chain.points[0]);
                let can_close =
                    to_start <= reach && length + to_start >= 3.0 * reach && chain.points.len() > 2;
                let bias = if chain.odd { TEN_MICRONS } else { -TEN_MICRONS };
                let next = ends
                    .within(from)
                    // What touches the other end of a short chain belongs there. Reaching for it from here would
                    // double back.
                    .filter(|(p, _)| p.distance(chain.points[0]) >= TEN_MICRONS)
                    .filter(|&(_, &(i, at_end))| {
                        !used[i] && lines[i].odd == chain.odd && (chain.odd || at_end == backwards)
                    })
                    .map(|(p, &(i, at_end))| (from.distance(p), i, at_end))
                    .min_by(|a, b| a.0.total_cmp(&b.0).then((a.1, a.2).cmp(&(b.1, b.2))));
                if can_close && next.is_none_or(|(distance, ..)| to_start + bias <= distance) {
                    chain.closed = true;
                    break;
                }
                let Some((distance, i, at_end)) = next else { break };
                used[i] = true;
                let mut line = std::mem::take(&mut lines[i]);
                if at_end {
                    line.reverse();
                }
                length += distance + line.length();
                let skip = usize::from(distance < TEN_MICRONS);
                chain.points.extend_from_slice(&line.points[skip..]);
                chain.widths.extend_from_slice(&line.widths[skip..]);
            }
            if chain.closed {
                if backwards {
                    chain.reverse();
                }
                break;
            }
        }
        if chain.closed {
            if chain.points[0] != chain.points[chain.points.len() - 1] {
                chain.points.push(chain.points[0]);
                chain.widths.push(chain.widths[0]);
            }
            closed.push(chain);
        } else {
            chain.reverse();
            open.push(chain);
        }
    }
    open.append(&mut closed);
    open
}

/// Whether the line and the way back to its start are shorter than `factor` times its smallest width.
// Orca: Arachne/WallToolPaths.cpp::removeSmallLines
pub fn is_shorter(line: &Bead, factor: f64) -> bool {
    let width = line.widths.iter().copied().fold(f32::INFINITY, f32::min);
    let back = line.points[0].distance(line.points[line.points.len() - 1]);
    line.length() + back < f64::from(width) * factor
}

/// Removes points of short segments while the line moves by less than `deviation`, and all those that change nothing.
///
/// A closed line repeats its first point at the end.
// Orca: Arachne/utils/ExtrusionLine.cpp::simplify and WallToolPaths.cpp::simplify
pub fn simplify(
    points: &mut Vec<Point>,
    mut widths: Option<&mut Vec<f32>>,
    closed: bool,
    resolution: f64,
    deviation: f64,
) {
    let n = points.len();
    if n <= if closed { 4 } else { 2 } {
        return;
    }
    // The part already done is written over the front, which works because it never gets ahead.
    let mut done = 1;
    let mut previous = points[0];
    let mut before = if closed { points[n - 2] } else { points[0] };
    let width = |widths: &Option<&mut Vec<f32>>, i: usize| widths.as_ref().map_or(0.0, |w| f64::from(w[i]));
    let mut previous_width = width(&widths, 0);
    // Twice the area between the points removed since `previous` and the straight line from it to the last of them.
    let mut area = 0.0;
    let mut last_removed = previous;
    let last = if closed { n } else { n - 1 };
    'points: for i in 1..last {
        let is_last = i + 1 == n;
        let current = points[i];
        let current_width = width(&widths, i);
        let next_index = if !is_last { i + 1 } else { 1 };
        let next = points[next_index];
        let next_width = width(&widths, next_index);
        let keep = 'keep: {
            if closed && done + (n - i) <= 4 {
                break 'keep true;
            }
            area += (last_removed - previous).as_f64().perp_dot((current - previous).as_f64());
            last_removed = current;
            let step = previous.distance(current);
            if step < FIVE_MICRONS {
                break 'keep false;
            }
            let base = previous.distance(next);
            if base == 0.0 {
                break 'keep false;
            }
            let shortcut_area = area + (current - previous).as_f64().perp_dot((next - previous).as_f64());
            let height = shortcut_area.abs() / base;
            let line = Segment::new(previous, next);
            if height <= STRAIGHT
                && line.line_distance(current) <= STRAIGHT
                && area_change([previous, current, next], [previous_width, current_width, next_width])
                    <= MAX_AREA_CHANGE
            {
                break 'keep false;
            }
            if step >= resolution || height > deviation {
                break 'keep true;
            }
            if current.distance(next) <= 2.0 * resolution {
                break 'keep false;
            }
            // Removing this point would tilt a long segment. Extend its neighbours to a common corner instead.
            let corner = Segment::new(before, previous).line_intersection(Segment::new(current, next));
            let corner = corner.map(Point::from_f64).filter(|&corner| {
                Segment::new(previous, current).line_distance(corner) <= deviation
                    && corner.distance(previous) <= resolution
                    && corner.distance(current) <= resolution
            });
            if let Some(corner) = corner.filter(|_| done > 1) {
                points[done - 1] = corner;
                if let Some(widths) = &mut widths {
                    widths[done - 1] = current_width as f32;
                }
                previous = corner;
                previous_width = current_width;
                area = 0.0;
                last_removed = corner;
                continue 'points;
            }
            true
        };
        if keep {
            points[done] = current;
            if let Some(widths) = &mut widths {
                widths[done] = current_width as f32;
            }
            done += 1;
            before = previous;
            previous = current;
            previous_width = current_width;
            area = 0.0;
            last_removed = current;
        }
    }
    if closed {
        points[0] = points[done - 1];
        if let Some(widths) = &mut widths {
            widths[0] = widths[done - 1];
        }
    } else {
        points[done] = points[n - 1];
        if let Some(widths) = &mut widths {
            widths[done] = widths[n - 1];
        }
        done += 1;
    }
    points.truncate(done);
    if let Some(widths) = widths {
        widths.truncate(done);
    }
}

/// How much the covered area changes if the middle point of three goes and the line gets its average width.
// Orca: Arachne/utils/ExtrusionLine.cpp::calculateExtrusionAreaDeviationError
fn area_change(points: [Point; 3], widths: [f64; 3]) -> f64 {
    let [a, b, c] = points;
    let (ab, bc) = (a.distance(b), b.distance(c));
    let step = (widths[1] - widths[0]).abs().max((widths[2] - widths[1]).abs());
    if step <= 0.1 {
        return step * ab.min(bc);
    }
    let area = ab * (widths[0] + widths[1]) / 2.0 + bc * (widths[1] + widths[2]) / 2.0;
    (area - area / (ab + bc) * a.distance(c)).abs()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(points: &[(i32, i32)], odd: bool) -> Bead {
        let mut line = Bead { odd, ..Bead::default() };
        for &p in points {
            line.push(p.into(), 40_000.0);
        }
        line
    }

    #[test]
    fn pieces_become_a_loop() {
        let side = 1_000_000;
        let pieces = vec![
            line(&[(0, 0), (side, 0)], false),
            line(&[(side, side), (0, side), (300, 200)], false),
            line(&[(side, 0), (side, side)], false),
        ];
        let joined = stitch(pieces, 40_000.0);
        assert_eq!(joined.len(), 1);
        assert!(joined[0].closed && joined[0].points.len() == 6);
        assert_eq!(joined[0].points[0], joined[0].points[5]);
    }

    #[test]
    fn short_pieces_are_continued_where_they_touch() {
        let pieces = vec![line(&[(0, 0), (0, 9000)], true), line(&[(0, 0), (0, -90_000)], true)];
        let lines = stitch(pieces, 10_000.0);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].length(), 99_000.0);
    }

    #[test]
    fn contours_are_not_reversed() {
        let pieces = |odd| vec![line(&[(0, 0), (500_000, 0)], odd), line(&[(900_000, 0), (500_100, 0)], odd)];
        assert_eq!(stitch(pieces(false), 40_000.0).len(), 2);
        let joined = stitch(pieces(true), 40_000.0);
        assert_eq!(joined.len(), 1);
        assert_eq!(joined[0].length(), 900_000.0);
    }

    #[test]
    fn needless_points_go() {
        let mut points: Vec<Point> =
            [(0, 0), (100_000, 3), (200_000, 0), (200_000, 1000), (400_000, 100_000)].map(Point::from).into();
        let mut widths = vec![4e4; 5];
        simplify(&mut points, Some(&mut widths), false, 50_000.0, 2_500.0);
        assert_eq!(points[0], (0, 0).into());
        assert_eq!(points.len(), 3, "{points:?}");
        assert_eq!(points.len(), widths.len());

        // A step in width is worth a point.
        let mut points: Vec<Point> = [(0, 0), (100_000, 0), (200_000, 0)].map(Point::from).into();
        let mut widths = vec![4e4, 6e4, 4e4];
        simplify(&mut points, Some(&mut widths), false, 50_000.0, 2_500.0);
        assert_eq!(points.len(), 2, "Orca drops it too: the average width makes up for it");
    }
}
