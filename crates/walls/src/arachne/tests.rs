use rslicer_geometry::{ExPolygon, Rect, UNITS_PER_MM};

use super::*;

const MM: f64 = UNITS_PER_MM;

fn params() -> Params {
    Params {
        outer_spacing: 0.4 * MM,
        inner_spacing: 0.4 * MM,
        outer_inset: 0.0,
        layer_height: 0.2,
        min_bead_width: 0.34 * MM,
        min_feature_size: 0.1 * MM,
        min_length_factor: 0.5,
        transition_length: 0.4 * MM,
        transition_angle: 10_f64.to_radians(),
        transition_deviation: 0.1 * MM,
        distribution_count: 1,
        resolution: 0.5 * MM,
        max_deviation: 0.025 * MM,
    }
}

fn polygon(points: &[(f64, f64)]) -> Polygon {
    points.iter().map(|&(x, y)| Point::from_mm((x, y).into())).collect()
}

fn covered(beads: &[Bead]) -> f64 {
    let area = |bead: &Bead| -> f64 {
        let lengths = bead.points.windows(2).map(|p| p[0].distance(p[1]));
        lengths.zip(bead.widths.windows(2)).map(|(l, w)| l * f64::from(w[0] + w[1]) / 2.0).sum()
    };
    beads.iter().map(area).sum::<f64>() / (MM * MM)
}

fn rectangle(width: f64, height: f64) -> Polygon {
    polygon(&[(0.0, 0.0), (width, 0.0), (width, height), (0.0, height)])
}

#[test]
fn square_gets_loops_and_a_rest() {
    let (beads, rest) = Arachne::default().fill(&rectangle(20.0, 20.0), 3, false, &params());
    assert_eq!(beads.len(), 3);
    for (i, bead) in beads.iter().enumerate() {
        assert!(bead.closed && bead.is_contour() && !bead.odd && bead.inset == i as u32);
        assert!(bead.widths.iter().all(|w| (w - 40_000.0).abs() < 1.0));
        assert_eq!(bead.points.len(), 5);
    }
    assert!((rest.area() / (MM * MM) - 17.6 * 17.6).abs() < 0.01);
}

#[test]
fn strips_are_filled_completely() {
    for i in 0..60 {
        let width = 0.34 + f64::from(i) * 0.03;
        let (beads, rest) = Arachne::default().fill(&rectangle(20.0, width), 3, false, &params());
        assert!(rest.is_empty());
        let share = covered(&beads) / (20.0 * width);
        assert!((0.95..=1.06).contains(&share), "{width}: {share} {beads:?}");
    }
}

#[test]
fn holes_get_their_own_loops() {
    let mut area = ExPolygon::new(rectangle(20.0, 20.0));
    let mut hole = Polygon::regular(4.0 * MM, 64);
    hole.iter_mut().for_each(|p| *p = *p + rslicer_geometry::Vector::from_mm((10.0, 10.0).into()));
    hole.make_cw();
    area.push_hole(&hole);
    let (beads, rest) = Arachne::default().fill(&area, 2, false, &params());
    assert_eq!(beads.len(), 4);
    assert_eq!(beads.iter().filter(|b| b.is_contour()).count(), 2);
    assert_eq!(rest.len(), 1);
    assert_eq!(rest.rings().count(), 2);
}

#[test]
fn wedge_changes_the_number_of_beads() {
    let wedge = polygon(&[(0.0, 0.0), (40.0, -1.0), (40.0, 1.0)]);
    let (beads, _) = Arachne::default().fill(&wedge, 4, false, &params());
    let share = covered(&beads) / wedge.area() * MM * MM;
    assert!((0.95..=1.05).contains(&share), "{share}");
    assert!(beads.iter().any(|b| b.odd) && beads.iter().any(|b| !b.odd));
}

#[test]
fn scratch_does_not_leak_between_areas() {
    let areas = [rectangle(10.0, 3.0), Polygon::regular(3.0 * MM, 100), rectangle(5.0, 0.7)];
    let mut shared = Arachne::default();
    for area in &areas {
        assert_eq!(shared.fill(area, 2, false, &params()), Arachne::default().fill(area, 2, false, &params()));
    }
}

#[test]
fn nothing_comes_of_nothing() {
    let mut arachne = Arachne::default();
    assert_eq!(arachne.fill(&MultiPolygon::default(), 3, false, &params()), Default::default());
    let square: Polygon = Rect::new(Point::new(0, 0), Point::new(500_000, 500_000)).into();
    let (beads, rest) = arachne.fill(&square, 0, false, &params());
    assert!(beads.is_empty() && rest.area() == square.area());
}
