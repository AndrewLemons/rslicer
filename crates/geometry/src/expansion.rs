use rslicer_clipper::{BooleanOp, Cap, Join, Keep, Pieces, Rings};

use crate::{
    AreaIndex, AreaOps, MultiPolygon, Path, Point, Polyline, Rect, RectIndex, mm_to_units_f64,
    region::Workspace,
};

/// How [`expand`] proceeds: a slight push across the border, then equal steps.
///
/// Each step is clipped to the boundary, so the wave flows around obstacles instead of jumping over them. More steps follow
/// the boundary more closely.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExpansionSteps {
    /// Finds where a source touches a boundary.
    pub push: f64,
    pub step: f64,
    pub count: usize,
}

impl ExpansionSteps {
    /// Expands by `distance` in steps of about `step` units, at most `max_steps` of them.
    // Orca: RegionExpansion.cpp::RegionExpansionParameters::build
    pub fn new(distance: f64, step: f64, max_steps: usize) -> Self {
        let push = (0.25 * distance).min(mm_to_units_f64(0.05));
        let rest = distance - push;
        let mut count = ((rest / step).ceil() as usize).clamp(1, max_steps.max(1));
        // Steps must swamp the push, or a cusp stays where the wave comes back to the border.
        if count > 1 && rest / (count as f64) < 4.0 * push {
            count = ((rest / (4.0 * push)) as usize).max(1);
        }
        if count == 1 || rest / (count as f64) < 4.0 * push {
            return Self { push: 0.2 * distance, step: 0.8 * distance, count };
        }
        Self { push, step: rest / count as f64, count }
    }
}

/// A piece of the outline of source area `source`, just inside boundary area `boundary`. It is a loop, with its first point
/// repeated, when the outline lies in the boundary area entirely.
#[derive(Clone, Debug, PartialEq)]
pub struct WaveSeed {
    pub source: usize,
    pub boundary: usize,
    pub path: Polyline,
}

/// The part of boundary area `boundary` reached from source area `source`.
#[derive(Clone, Debug, PartialEq)]
pub struct Expansion {
    pub source: usize,
    pub boundary: usize,
    pub area: MultiPolygon,
}

/// Finds where the outlines of source areas touch or enter boundary areas. Sorted by boundary, then source.
// Orca: RegionExpansion.cpp::wave_seeds
pub fn wave_seeds(sources: &MultiPolygon, boundaries: &MultiPolygon, push: f64) -> Vec<WaveSeed> {
    let mut workspace = Workspace::new();
    let pushed: Vec<Rings> = sources
        .iter()
        .map(|source| {
            let mut rings = Rings::default();
            workspace.offset_rings(&source, push, Join::Square, &mut rings);
            rings
        })
        .collect();
    let rings: Vec<(usize, &[Point])> = pushed
        .iter()
        .enumerate()
        .flat_map(|(source, rings)| rings.iter().map(move |r| (source, r)))
        .collect();
    // A source with thousands of holes can meet as many small boundaries, each next to one of the holes.
    let boxes = RectIndex::new(rings.iter().map(|(_, r)| Rect::from_points(r.iter().copied())).collect());
    let mut seeds = Vec::new();
    let mut pieces = Pieces::default();
    // One boundary at a time: areas that share an edge would merge into one otherwise.
    for (boundary, area) in boundaries.iter().enumerate() {
        let near = boxes.near(area.bounds());
        if near.is_empty() {
            continue;
        }
        area.path_clipper().clip_loops(near.iter().map(|&i| rings[i].1), Keep::Inside, &mut pieces);
        seeds.extend(pieces.iter().map(|(piece, points)| {
            let closing = points.first().filter(|_| piece.closed);
            let source = rings[near[piece.path as usize]].0;
            WaveSeed { source, boundary, path: points.iter().chain(closing).copied().collect() }
        }));
    }
    seeds
}

/// Grows seeds into their boundary areas. Seeds of the same source and boundary must be adjacent, as [`wave_seeds`]
/// returns them; each such group gives one expansion.
// Orca: RegionExpansion.cpp::propagate_waves
pub fn propagate(seeds: &[WaveSeed], boundaries: &MultiPolygon, steps: ExpansionSteps) -> Vec<Expansion> {
    // Finer than the reference's 0.1 mm: round joins use a miter for turns within one arc step, so coarse arcs reach too
    // far, and every step adds to that.
    let tolerance = mm_to_units_f64(0.01);
    let join = Join::Round { tolerance };
    let mut workspace = Workspace::new();
    let (mut open, mut closed, mut wave) = (MultiPolygon::new(), MultiPolygon::new(), MultiPolygon::new());
    let mut out = Vec::new();
    let mut known: Option<(usize, AreaIndex)> = None;
    for group in seeds.chunk_by(|a, b| (a.boundary, a.source) == (b.boundary, b.source)) {
        let index = group[0].boundary;
        // Thousands of small sources can lie in one boundary with as many holes, so each looks only at what is near.
        let (_, boundary) = match known.take().filter(|(known, _)| *known == index) {
            Some(same) => known.insert(same),
            None => {
                let area = boundaries.get(index).expect("a seed names an area of the boundaries");
                known.insert((index, AreaIndex::new(std::iter::once(area).collect())))
            }
        };
        let reach = steps.step * steps.count as f64 * 1.5;
        let place = Rect::from_points(group.iter().flat_map(|s| s.path.iter().copied()));
        let boundary = boundary.near(place, reach);
        let paths =
            |loops: bool| group.iter().map(|s| &*s.path).filter(move |p: &&Path| p.is_closed() == loops);
        workspace.stroke(paths(false), steps.step, join, Cap::Round { tolerance }, &mut open);
        workspace.stroke(paths(true), steps.step, join, Cap::Closed, &mut closed);
        workspace.boolean(BooleanOp::Intersection, &(&open, &closed), &boundary, &mut wave);
        for _ in 1..steps.count {
            workspace.offset(&wave, steps.step, join, &mut open);
            workspace.boolean(BooleanOp::Intersection, &open, &boundary, &mut wave);
        }
        if !wave.is_empty() {
            out.push(Expansion { source: group[0].source, boundary: group[0].boundary, area: wave.clone() });
        }
    }
    out
}

/// Expands source areas into the boundary areas they touch, without crossing gaps between those. The results do not include
/// the sources.
///
/// This is how solid surfaces get anchored in the infill around them.
// Orca: RegionExpansion.cpp::propagate_waves_ex
pub fn expand(sources: &MultiPolygon, boundaries: &MultiPolygon, steps: ExpansionSteps) -> Vec<Expansion> {
    propagate(&wave_seeds(sources, boundaries, steps.push), boundaries, steps)
}

/// Adds expansions to their sources. The result has one area for each source, in the same order.
// Orca: RegionExpansion.cpp::merge_expansions_into_expolygons
pub fn merge_expansions(sources: &MultiPolygon, expansions: &[Expansion]) -> MultiPolygon {
    let mut own: Vec<Vec<&MultiPolygon>> = vec![Vec::new(); sources.len()];
    for expansion in expansions {
        own[expansion.source].push(&expansion.area);
    }
    let mut out = MultiPolygon::new();
    for (source, expansions) in sources.iter().zip(own) {
        if expansions.is_empty() {
            out.push(source);
            continue;
        }
        let merged = source.union(&expansions.snug());
        // Expansions touch their source. If one does not, because the boundary was not quite closed, it is no use.
        let sample = source.points()[0];
        let whole = merged.iter().find(|area| area.contains(sample));
        out.push(whole.unwrap_or(source));
    }
    out
}

/// [`expand`] followed by [`merge_expansions`].
// Orca: RegionExpansion.cpp::expand_merge_expolygons
pub fn expand_merged(
    sources: &MultiPolygon,
    boundaries: &MultiPolygon,
    steps: ExpansionSteps,
) -> MultiPolygon {
    merge_expansions(sources, &expand(sources, boundaries, steps))
}

/// The expansions of each source area, merged over all boundaries.
// Orca: RegionExpansion.cpp::expand_expolygons
pub fn expand_by_source(
    sources: &MultiPolygon,
    boundaries: &MultiPolygon,
    steps: ExpansionSteps,
) -> Vec<MultiPolygon> {
    let mut out = vec![MultiPolygon::new(); sources.len()];
    for expansion in expand(sources, boundaries, steps) {
        expansion.area.iter().for_each(|area| out[expansion.source].push(area));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ExPolygon, Point, Polygon};

    const MM: i32 = 100_000;

    fn rect(x0: i32, y0: i32, x1: i32, y1: i32) -> Polygon {
        Rect::new(Point::new(x0 * MM, y0 * MM), Point::new(x1 * MM, y1 * MM)).into()
    }

    fn areas(polygons: &[Polygon]) -> MultiPolygon {
        let mut out = MultiPolygon::new();
        polygons.iter().for_each(|p| out.push(ExPolygon::new(p.clone()).as_ref()));
        out
    }

    fn mm2(area: f64) -> f64 {
        area / f64::from(MM).powi(2)
    }

    fn steps(distance: f64, count: usize) -> ExpansionSteps {
        ExpansionSteps::new(distance * f64::from(MM), distance / count as f64 * f64::from(MM), count)
    }

    #[test]
    fn steps_add_up() {
        for (distance, step, max) in [(1.0, 0.1, 5), (3.0, 0.3, 100), (0.1, 0.1, 5), (0.3, 0.01, 50)] {
            let s = ExpansionSteps::new(distance, step, max);
            assert!(s.count <= max);
            assert!((s.push + s.step * s.count as f64 - distance).abs() < 1e-9 || s.count > 1, "{s:?}");
        }
        let s = ExpansionSteps::new(300_000.0, 30_000.0, 100);
        assert_eq!((s.push, s.count), (5000.0, 10));
        assert!((s.push + s.step * s.count as f64 - 300_000.0).abs() < 1e-6);
    }

    #[test]
    fn grows_only_into_the_boundary() {
        let source = areas(&[rect(0, 0, 10, 10)]);
        let boundary = areas(&[rect(10, 0, 30, 10)]);
        let grown = expand(&source, &boundary, steps(2.0, 4));
        assert_eq!((grown.len(), grown[0].source, grown[0].boundary), (1, 0, 0));
        assert!((mm2(grown[0].area.area()) - 20.0).abs() < 0.5, "{}", mm2(grown[0].area.area()));
        let merged = expand_merged(&source, &boundary, steps(2.0, 4));
        assert_eq!((merged.len(), merged.get(0).unwrap().holes().len()), (1, 0));
        assert!((mm2(merged.area()) - 120.0).abs() < 0.5);
    }

    #[test]
    fn many_steps_reach_as_far_as_one() {
        // Errors at the corners of each step would add up; coarse arcs give 0.7 mm² too much here.
        let source = rect(0, 0, 4, 4);
        let boundary = rect(-10, -10, 20, 20).difference(&source);
        let grown = expand(&areas(&[source]), &boundary, steps(2.0, 10));
        let exact = 4.0 * 4.0 * 2.0 + std::f64::consts::PI * 4.0;
        assert!((mm2(grown[0].area.area()) - exact).abs() < 0.2, "{}", mm2(grown[0].area.area()));
    }

    #[test]
    fn does_not_jump_gaps() {
        // The second area is within reach but does not touch.
        let source = areas(&[rect(0, 0, 10, 10)]);
        let boundary = areas(&[rect(10, 0, 11, 10), rect(12, 0, 20, 10)]);
        let grown = expand(&source, &boundary, steps(5.0, 5));
        assert_eq!(grown.iter().map(|e| e.boundary).collect::<Vec<_>>(), [0]);
    }

    #[test]
    fn neighbouring_boundaries_stay_apart() {
        let sources = areas(&[rect(0, 0, 10, 10), rect(40, 0, 50, 10)]);
        let boundary = areas(&[rect(10, 0, 20, 5), rect(10, 5, 20, 10)]);
        let grown = expand(&sources, &boundary, steps(1.0, 2));
        assert_eq!(grown.iter().map(|e| (e.source, e.boundary)).collect::<Vec<_>>(), [(0, 0), (0, 1)]);
        assert_eq!(expand_merged(&sources, &boundary, steps(1.0, 2)).len(), 2);
    }

    #[test]
    fn island_surrounded_by_its_boundary() {
        let source = areas(&[rect(4, 4, 6, 6)]);
        let boundary = rect(0, 0, 10, 10).difference(&rect(4, 4, 6, 6));
        let seeds = wave_seeds(&source, &boundary, 5000.0);
        assert_eq!((seeds.len(), seeds[0].path.is_closed()), (1, true));
        let merged = expand_merged(&source, &boundary, steps(1.0, 2));
        assert_eq!((merged.len(), merged.get(0).unwrap().holes().len()), (1, 0));
        let expected = 16.0 - (4.0 - std::f64::consts::PI);
        assert!((mm2(merged.area()) - expected).abs() < 0.3, "{}", mm2(merged.area()));
    }
}
