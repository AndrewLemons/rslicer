//! Letters one by one along the outline of the model.

use rslicer_geometry::glam::{DAffine3, DMat3, DQuat, DVec2, DVec3};
use rslicer_geometry::{MultiPolygon, Point, Ring, SegmentTree, UNITS_PER_MM};
use rslicer_mesh::{Monitor, SliceParams, slice};

use crate::{Drawing, EmbossError, Surface};

/// The direction of a letter is that of the outline this far to both sides, in mm, so that small bumps do not matter.
// Orca: Emboss.cpp TextLines angle distance
const REACH: f64 = 5.0;

/// Where each piece goes: from a frame with the middle of its bottom edge line at the origin, to the drawing.
///
/// Every line follows the outline of the model at the height of the middle of its small letters. It starts at the point of
/// the outline nearest to the origin and keeps the distances between the letters as chords. Pieces of lines that meet no
/// outline stay where they are.
// Orca: Emboss.cpp::sample_slice, TextLines.cpp::create_text_lines, EmbossJob.cpp::create_mesh_per_glyph
pub(crate) fn along_surface(
    drawing: &Drawing,
    surface: &Surface,
    placement: &DAffine3,
    monitor: Monitor,
) -> Result<Vec<DAffine3>, EmbossError> {
    // Looking down the lines from above: x to the right, y to the back, height up the page.
    let from_above = DAffine3::from_mat3(DMat3::from_cols(
        DVec3::new(1.0, 0.0, 0.0),
        DVec3::new(0.0, 0.0, 1.0),
        DVec3::new(0.0, -1.0, 0.0),
    ));
    let transform = from_above * placement.inverse() * *surface.placement();
    let mut heights: Vec<f32> = drawing.lines.iter().map(|&h| h as f32).chain([0.0]).collect();
    heights.sort_by(f32::total_cmp);
    heights.dedup();
    let outlines =
        slice(surface.mesh(), &heights, &SliceParams { transform, ..SliceParams::default() }, monitor)?;
    let outline_at =
        |height: f64| heights.binary_search_by(|h| h.total_cmp(&(height as f32))).ok().map(|i| &outlines[i]);
    let middles: Vec<DVec2> = drawing.pieces.iter().map(|p| p.area.bounds().center().to_mm()).collect();
    let mut frames: Vec<DAffine3> =
        middles.iter().map(|m| DAffine3::from_translation(DVec3::new(m.x, 0.0, 0.0))).collect();
    let mut first = 0;
    for line in drawing.pieces.chunk_by(|a, b| a.line == b.line) {
        let range = first..first + line.len();
        first = range.end;
        let outline = drawing
            .lines
            .get(line[0].line as usize)
            .and_then(|&h| outline_at(h))
            .filter(|o| !o.is_empty())
            .or_else(|| outline_at(0.0).filter(|o| !o.is_empty()));
        let Some(walk) = outline.and_then(Walk::nearest_to_origin) else { continue };
        let start = walk.start;
        // The first letter wholly right of the start leads those after it, and those before it follow in reverse.
        let bounds = |i: usize| drawing.pieces[i].area.bounds();
        let lead = range.clone().find(|&i| bounds(i).min.x >= 0).unwrap_or(range.end);
        let (mut at, mut x) = (start, 0.0);
        let mut leader = None;
        for i in lead..range.end {
            at = walk.moved(at, middles[i].x - x);
            x = middles[i].x;
            leader.get_or_insert((at, x));
            frames[i] = walk.frame(at);
        }
        (at, x) = leader.unwrap_or((start, 0.0));
        for i in (range.start..lead).rev() {
            at = walk.moved(at, middles[i].x - x);
            x = middles[i].x;
            frames[i] = walk.frame(at);
        }
    }
    Ok(frames)
}

/// A closed outline to walk along, counter-clockwise around the solid. In mm.
struct Walk {
    points: Vec<DVec2>,
    start: Position,
}

#[derive(Clone, Copy)]
struct Position {
    point: DVec2,
    /// It lies between this point of the outline and the next.
    segment: usize,
}

impl Walk {
    fn nearest_to_origin(outline: &MultiPolygon) -> Option<Self> {
        let rings: Vec<&Ring> = outline.rings().collect();
        let tree = SegmentTree::from_rings(rings.iter().copied());
        let nearest = tree.nearest(Point::ZERO)?;
        let (ring, segment) = tree.locate(nearest.segment);
        let points: Vec<DVec2> = rings[ring].iter().map(|p| p.to_mm()).collect();
        Some(Self { points, start: Position { point: nearest.point.to_mm(), segment } })
    }

    /// The first point on the way that is `distance` away as the crow flies, forwards or, if negative, backwards.
    fn moved(&self, from: Position, distance: f64) -> Position {
        let count = self.points.len();
        let forwards = distance >= 0.0;
        let mut before = from.point;
        for step in 0..count {
            let (corner, segment) = if forwards {
                let segment = (from.segment + step) % count;
                ((segment + 1) % count, segment)
            } else {
                let segment = (from.segment + count - step) % count;
                (segment, segment)
            };
            let corner = self.points[corner];
            if corner.distance(from.point) >= distance.abs() {
                // Between a point inside the circle and one outside there is exactly one on it.
                let (offset, way) = (before - from.point, corner - before);
                let (a, half_b) = (way.length_squared(), offset.dot(way));
                let c = offset.length_squared() - distance * distance;
                let t = if a > 0.0 { ((half_b * half_b - a * c).max(0.0).sqrt() - half_b) / a } else { 0.0 };
                return Position { point: before + way * t.clamp(0.0, 1.0), segment };
            }
            before = corner;
        }
        // The outline is too small.
        from
    }

    fn frame(&self, at: Position) -> DAffine3 {
        let chord = self.moved(at, REACH).point - self.moved(at, -REACH).point;
        let along = match chord.try_normalize() {
            Some(along) if chord.length() * UNITS_PER_MM > 1.0 => along,
            _ => DVec2::X,
        };
        DAffine3::from_rotation_translation(
            DQuat::from_rotation_y(along.to_angle()),
            DVec3::new(at.point.x, 0.0, -at.point.y),
        )
    }
}
