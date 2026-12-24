use rslicer_geometry::{
    AreaOps, Cap, Keep, MultiPolygon, Path, Point, Polygon, Polyline, ROUND, Vector, mm_to_units_f64, stroke,
};

/// Loops reach this much over the edge of the overhang, in mm.
// Orca: SupportMaterial.cpp SUPPORT_MATERIAL_MARGIN
const MARGIN: f64 = 1.5;

/// A loop along the edge of a contact area where that lies below an overhang, with a row of bays that make it easier to
/// remove. Returns the lines and the area that is left to fill.
// Orca: SupportCommon.cpp::LoopInterfaceProcessor::generate
pub fn contact_loops(
    area: &MultiPolygon,
    overhang: &MultiPolygon,
    width: f64,
) -> (Vec<Polyline>, MultiPolygon) {
    let radius = 1.5 * width;
    let distance = 3.0 * radius;
    let edge = area.offset(-0.5 * width);
    let reach = overhang.offset(0.5 * width);
    let mut bays = Vec::new();
    for island in edge.iter() {
        let mut centers: Vec<Point> = Vec::new();
        for ring in island.rings() {
            if reach.clip_paths([&*ring.open_at(0)], Keep::Inside).is_empty() {
                continue;
            }
            for p in ring.open_at(0).resampled(0.1 * radius).points {
                if centers.iter().all(|c| c.distance(p) >= distance) {
                    centers.push(p);
                }
            }
        }
        bays.extend(centers.into_iter().map(|c| hexagon(c, radius)));
    }
    let bitten = edge.difference(&bays);
    let lines = overhang.offset(mm_to_units_f64(MARGIN)).clip_rings(bitten.rings(), Keep::Inside);
    let lines: Vec<Polyline> = lines.into_iter().filter(|l| l.len() > 1).collect();
    let paths = lines.iter().map(|l| &**l as &Path);
    let near = stroke(paths, 1.1 * radius, ROUND, Cap::Butt);
    let rest = area.difference(&near);
    (lines, rest)
}

fn hexagon(center: Point, radius: f64) -> Polygon {
    let corner = |i: i32| {
        let (sin, cos) = (f64::from(i) * std::f64::consts::FRAC_PI_3).sin_cos();
        center + Vector::new((radius * cos) as i64, (radius * sin) as i64)
    };
    Polygon::from((0..6).map(corner).collect::<Vec<_>>())
}
