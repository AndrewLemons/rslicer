use glam::DVec2;
use rustc_hash::FxHashMap;

/// Lines along which a sampled field crosses a level, in grid coordinates: sample `(column, row)` lies at that position.
///
/// The side at or above the level is on the left.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Contours {
    /// Lines that run out of the grid at both ends.
    pub open: Vec<Vec<DVec2>>,
    /// Closed lines, counter-clockwise around high areas. The first point is not repeated.
    pub closed: Vec<Vec<DVec2>>,
}

/// Traces a field sampled at `columns` by `rows` points by marching squares with linear interpolation.
// Orca: MarchingSquares.hpp, and the TPMS and gyroid infill contour tracers
pub fn iso_contours(
    columns: usize,
    rows: usize,
    level: f32,
    field: impl Fn(usize, usize) -> f32,
) -> Contours {
    if columns < 2 || rows < 2 {
        return Contours::default();
    }
    let samples: Vec<f32> = (0..rows)
        .flat_map(|row| (0..columns).map(move |column| (column, row)))
        .map(|(c, r)| field(c, r))
        .collect();
    let high = |i: usize| samples[i] >= level;

    // Grid edges are named by the sample they start at: 2 i runs along the row, 2 i + 1 along the column. Contour lines
    // go from edge to edge, and every crossed edge has at most one line coming in and one going out.
    let mut lines: Vec<(usize, usize)> = Vec::new();
    for row in 0..rows - 1 {
        for column in 0..columns - 1 {
            let i = row * columns + column;
            let (south, west, north, east) = (2 * i, 2 * i + 1, 2 * (i + columns), 2 * (i + 1) + 1);
            let corners = [i, i + 1, i + columns + 1, i + columns].map(high);
            let case = corners.iter().rev().fold(0, |bits, &c| bits << 1 | u32::from(c));
            // Opposite corners alike: the middle of the cell decides whether they are connected.
            let middle_high = || {
                [i, i + 1, i + columns + 1, i + columns].map(|k| samples[k]).iter().sum::<f32>() * 0.25
                    >= level
            };
            match case {
                0b0001 => lines.push((south, west)),
                0b0010 => lines.push((east, south)),
                0b0100 => lines.push((north, east)),
                0b1000 => lines.push((west, north)),
                0b0011 => lines.push((east, west)),
                0b0110 => lines.push((north, south)),
                0b1100 => lines.push((west, east)),
                0b1001 => lines.push((south, north)),
                0b1110 => lines.push((west, south)),
                0b1101 => lines.push((south, east)),
                0b1011 => lines.push((east, north)),
                0b0111 => lines.push((north, west)),
                0b0101 if middle_high() => lines.extend([(south, east), (north, west)]),
                0b0101 => lines.extend([(south, west), (north, east)]),
                0b1010 if middle_high() => lines.extend([(west, south), (east, north)]),
                0b1010 => lines.extend([(east, south), (west, north)]),
                _ => {}
            }
        }
    }

    let position = |edge: usize| {
        let (from, to) = (edge / 2, edge / 2 + if edge.is_multiple_of(2) { 1 } else { columns });
        let at = |i: usize| DVec2::new((i % columns) as f64, (i / columns) as f64);
        let (a, b) = (f64::from(samples[from]), f64::from(samples[to]));
        at(from).lerp(at(to), ((f64::from(level) - a) / (b - a)).clamp(0.0, 1.0))
    };
    let mut next: FxHashMap<usize, usize> = lines.iter().copied().collect();
    let entered: rustc_hash::FxHashSet<usize> = lines.iter().map(|&(_, to)| to).collect();
    let mut trace = |first: usize| {
        let mut points = vec![position(first)];
        let mut at = first;
        while let Some(to) = next.remove(&at) {
            if to == first {
                break;
            }
            points.push(position(to));
            at = to;
        }
        points
    };
    let mut contours = Contours::default();
    for &(from, _) in lines.iter().filter(|(from, _)| !entered.contains(from)) {
        contours.open.push(trace(from));
    }
    for &(from, _) in &lines {
        let points = trace(from);
        if points.len() > 1 {
            contours.closed.push(points);
        }
    }
    contours
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(ring: &[DVec2]) -> f64 {
        (0..ring.len()).map(|i| ring[i].perp_dot(ring[(i + 1) % ring.len()])).sum::<f64>() / 2.0
    }

    // Orca: test_marchingsquares.cpp disks and disks with holes.
    #[test]
    fn disk_with_hole() {
        let field = |x: usize, y: usize| {
            let r = DVec2::new(x as f64 - 50.0, y as f64 - 50.0).length();
            (30.0 - r).min(r - 10.0) as f32
        };
        let c = iso_contours(101, 101, 0.0, field);
        assert!(c.open.is_empty());
        let mut areas: Vec<f64> = c.closed.iter().map(|r| area(r)).collect();
        areas.sort_by(f64::total_cmp);
        assert_eq!(areas.len(), 2);
        assert!((areas[0] + std::f64::consts::PI * 100.0).abs() < 3.0, "holes run clockwise: {areas:?}");
        assert!((areas[1] - std::f64::consts::PI * 900.0).abs() < 5.0);
    }

    #[test]
    fn open_lines_keep_high_on_the_left() {
        let c = iso_contours(6, 4, 2.5, |x, _| x as f32);
        assert!(c.closed.is_empty());
        assert_eq!(c.open.len(), 1);
        let line = &c.open[0];
        assert_eq!(line.len(), 4);
        assert!(line.iter().all(|p| p.x == 2.5));
        assert!(line[0].y > line[3].y, "going down has larger x on the left");
    }

    #[test]
    fn saddles_and_noise_lose_no_line() {
        for seed in 0..50u64 {
            let field = |x: usize, y: usize| {
                let h =
                    (x as u64 * 374_761_393 + y as u64 * 668_265_263 + seed * 97).wrapping_mul(1_274_126_177);
                ((h ^ (h >> 16)) % 3) as f32
            };
            let c = iso_contours(9, 9, 1.0, field);
            for line in &c.open {
                for end in [line[0], line[line.len() - 1]] {
                    assert!(end.x == 0.0 || end.y == 0.0 || end.x == 8.0 || end.y == 8.0, "{end}");
                }
            }
        }
        assert_eq!(iso_contours(1, 5, 0.0, |_, _| 1.0), Contours::default());
    }
}
