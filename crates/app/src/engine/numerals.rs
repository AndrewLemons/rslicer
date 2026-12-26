//! Numbers on test prints. Fonts have strokes thinner than a line and differ between computers; these are squares as wide as
//! they need to be to print.

use glam::Vec3;
use rslicer_mesh::Mesh;

/// Height of a character in squares.
pub const TALL: usize = 5;

/// Rows from top to bottom.
fn shape(c: char) -> [&'static str; TALL] {
    match c {
        '0' => ["###", "# #", "# #", "# #", "###"],
        '1' => [" # ", "## ", " # ", " # ", "###"],
        '2' => ["###", "  #", "###", "#  ", "###"],
        '3' => ["###", "  #", "###", "  #", "###"],
        '4' => ["# #", "# #", "###", "  #", "  #"],
        '5' => ["###", "#  ", "###", "  #", "###"],
        '6' => ["###", "#  ", "###", "# #", "###"],
        '7' => ["###", "  #", "  #", "  #", "  #"],
        '8' => ["###", "# #", "###", "# #", "###"],
        '9' => ["###", "# #", "###", "  #", "###"],
        '+' => ["   ", " # ", "###", " # ", "   "],
        '-' => ["   ", "   ", "###", "   ", "   "],
        '.' => [" ", " ", " ", " ", "#"],
        _ => [" "; TALL],
    }
}

/// Width of a text in squares.
pub fn width(text: &str) -> usize {
    text.chars().map(|c| shape(c)[0].len() + 1).sum::<usize>().saturating_sub(1)
}

/// A text in the XY plane, centered on the Y axis, with its feet on the X axis, and raised from there along Z.
pub fn numerals(text: &str, square: f64, depth: f64) -> Mesh {
    let (columns, mut left) = (width(text), 0);
    let mut filled = vec![[false; TALL]; columns];
    for c in text.chars() {
        let rows = shape(c);
        for (row, line) in rows.iter().enumerate() {
            for (column, dot) in line.chars().enumerate() {
                filled[left + column][TALL - 1 - row] = dot == '#';
            }
        }
        left += rows[0].len() + 1;
    }
    let is_filled = |x: i32, y: i32| {
        let column = usize::try_from(x).ok().and_then(|x| filled.get(x));
        column.zip(usize::try_from(y).ok()).is_some_and(|(column, y)| column.get(y) == Some(&true))
    };
    let mut triangles = Vec::new();
    let mut quad = |quad: [[i32; 3]; 4]| {
        let [a, b, c, d] = quad.map(|[x, y, z]| {
            let x = (f64::from(x) - columns as f64 / 2.0) * square;
            Vec3::new(x as f32, (f64::from(y) * square) as f32, (f64::from(z) * depth) as f32)
        });
        triangles.extend([[a, b, c], [a, c, d]]);
    };
    for x in 0..columns as i32 {
        for y in (0..TALL as i32).filter(|y| is_filled(x, *y)) {
            quad([[x, y, 1], [x + 1, y, 1], [x + 1, y + 1, 1], [x, y + 1, 1]]);
            quad([[x, y, 0], [x, y + 1, 0], [x + 1, y + 1, 0], [x + 1, y, 0]]);
            // The square itself is to the left of each side.
            for ([dx, dy], [ax, ay], [bx, by]) in [
                ([0, -1], [0, 0], [1, 0]),
                ([1, 0], [1, 0], [1, 1]),
                ([0, 1], [1, 1], [0, 1]),
                ([-1, 0], [0, 1], [0, 0]),
            ] {
                if !is_filled(x + dx, y + dy) {
                    let (a, b) = ([x + ax, y + ay], [x + bx, y + by]);
                    quad([[a[0], a[1], 0], [b[0], b[1], 0], [b[0], b[1], 1], [a[0], a[1], 1]]);
                }
            }
        }
    }
    // Squares share their corners, so the solid is closed.
    Mesh::from_soup(&triangles).expect("a few finite triangles")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_character_is_a_solid() {
        for c in "0123456789+-.".chars() {
            let mesh = numerals(&c.to_string(), 2.0, 3.0);
            let squares = shape(c).iter().flat_map(|row| row.chars()).filter(|c| *c == '#').count();
            assert_eq!(mesh.stats().open_edges, 0, "{c}");
            assert!((mesh.volume() - squares as f64 * 12.0).abs() < 1e-3, "{c}: {}", mesh.volume());
        }
        let bounds = numerals("-0.5", 1.0, 1.0).bounds();
        assert_eq!((bounds.min.x, bounds.max.x, bounds.min.y), (-6.5, 6.5, 0.0));
    }
}
