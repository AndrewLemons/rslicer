//! Looks for moves through volumes that the toolhead has to stay out of.

use rslicer_config::PrintConfig;
use rslicer_config::exclusions::{ExcludedVolume, Exclusion, Exclusions};
use rslicer_geometry::glam::DVec2;
use rslicer_geometry::{Aabb, Point, Polygon, Segment, SegmentTree};

/// What an extruder has to stay out of.
struct Volume {
    outline: SegmentTree,
    bounds: Aabb<DVec2>,
    /// In mm.
    heights: [f64; 2],
}

/// The volumes of a printer, by extruder.
pub struct Volumes(Vec<Vec<Volume>>);

impl Volumes {
    /// `None` if nothing is in the way.
    pub fn new(config: &PrintConfig) -> Option<Self> {
        let exclusions = Exclusions::from(config);
        if !exclusions.has_volumes() {
            return None;
        }
        let of = |volumes: Vec<ExcludedVolume>| {
            let collisions = volumes.into_iter().filter(|v| v.kind == Exclusion::Collision);
            let volume = |v: ExcludedVolume| {
                let corners: Vec<Point> = v.outline.iter().map(|p| Point::from_mm(*p)).collect();
                Volume {
                    outline: SegmentTree::from_rings([&*Polygon::new(corners)]),
                    bounds: v.outline.iter().copied().collect(),
                    heights: [v.z_min, v.z_max],
                }
            };
            collisions.map(volume).collect()
        };
        Some(Self(exclusions.by_extruder().into_iter().map(of).collect()))
    }

    /// Whether a move between two places, given with their heights in mm, leads through a volume.
    // Orca: GCodeProcessor.cpp::GCodeProcessor::update_exclusion_volume_path_check_result
    pub fn are_hit(&self, extruder: usize, from: (Point, f64), to: (Point, f64)) -> bool {
        const MARGIN: f64 = 1e-3;
        let Some(volumes) = self.0.get(extruder) else { return false };
        let (low, high) = (from.1.min(to.1), from.1.max(to.1));
        let line: Aabb<DVec2> = [from.0.to_mm(), to.0.to_mm()].into_iter().collect();
        volumes.iter().any(|v| {
            low < v.heights[1] - MARGIN
                && high > v.heights[0] + MARGIN
                && line.intersects(&v.bounds)
                && (v.outline.contains(from.0) || v.outline.intersects(Segment::new(from.0, to.0)))
        })
    }
}
