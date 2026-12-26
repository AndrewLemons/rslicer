//! Settings that are places on the plate: one as `10x20`, or the corners of an outline as `0x0, 10x0, 10x20`.

use rslicer_ui::expr;

/// In mm. What cannot be read is left out.
pub fn points(text: &str) -> Vec<[f64; 2]> {
    let point = |text: &str| {
        let (x, y) = text.trim().split_once('x')?;
        Some([x.trim().parse().ok()?, y.trim().parse().ok()?])
    };
    text.split(',').filter_map(point).collect()
}

/// The text of a setting.
pub fn points_text(points: &[[f64; 2]]) -> String {
    let point = |[x, y]: &[f64; 2]| format!("{}x{}", expr::format(*x, 4), expr::format(*y, 4));
    points.iter().map(point).collect::<Vec<_>>().join(",")
}

/// A corner to begin with after the last one: halfway back to the first.
pub fn next_point(points: &[[f64; 2]]) -> [f64; 2] {
    match points {
        [first, .., last] => [(first[0] + last[0]) / 2.0, (first[1] + last[1]) / 2.0],
        [one] => [one[0] + 10.0, one[1]],
        [] => [0.0, 0.0],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn points_are_read_and_written() {
        let square = [[0.0, 0.0], [256.0, 0.0], [256.0, 128.5], [0.0, 128.5]];
        assert_eq!(points("0x0, 256x0,256x128.5,0x128.5"), square);
        assert_eq!(points_text(&square), "0x0,256x0,256x128.5,0x128.5");
        assert_eq!(points("0x0, what"), [[0.0, 0.0]]);
        assert!(points("").is_empty() && points_text(&[]).is_empty());
        assert_eq!(next_point(&square), [0.0, 64.25]);
    }
}
