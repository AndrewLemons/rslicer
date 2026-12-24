use crate::ExPolygonRef;

/// Triangles over [`ExPolygonRef::points`], counter-clockwise, without adding points.
///
/// Expects simple rings, as produced by polygon booleans. Points in the middle of a straight run may be left out, so
/// caps that must join a mesh edge for edge need [`crate::Polygon::remove_collinear`] on both sides first.
// Orca: Triangulation.cpp and Tesselate.cpp, which serve the same purpose.
pub fn triangulate(area: ExPolygonRef<'_>) -> Vec<[u32; 3]> {
    let mut flat = Vec::new();
    // `i32` differences would overflow in the solver; `f64` holds them and their products well enough to clip ears.
    earcut::Earcut::new().earcut(
        area.points().iter().map(|p| p.as_f64().to_array()),
        area.hole_starts(),
        &mut flat,
    );
    let points = area.points();
    flat.as_chunks::<3>()
        .0
        .iter()
        .map(|&[a, b, c]: &[u32; 3]| {
            let ccw = crate::cross3(points[a as usize], points[b as usize], points[c as usize]) >= 0;
            if ccw { [a, b, c] } else { [a, c, b] }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ExPolygon, Point, Polygon, Rect, cross3};

    #[test]
    fn covers_the_area_exactly() {
        let mut area = ExPolygon::new(Polygon::circle(5_000_000.0, 1000.0));
        for i in -1..=1 {
            let c = i * 2_000_000;
            let mut hole = Polygon::from(Rect::new(Point::new(c, c), Point::new(c + 500_000, c + 300_000)));
            hole.reverse();
            area.push_hole(&hole);
        }
        let points = area.as_ref().points();
        let triangles = triangulate(area.as_ref());
        let twice: i64 = triangles
            .iter()
            .map(|t| cross3(points[t[0] as usize], points[t[1] as usize], points[t[2] as usize]))
            .sum();
        assert_eq!(twice as f64 / 2.0, area.area());
        assert!(triangles.len() <= points.len() + 2 * 3 - 2);
        assert!(triangulate(ExPolygon::default().as_ref()).is_empty());
    }
}
