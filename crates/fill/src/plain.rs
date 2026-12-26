//! Filling areas that are not part of the object, such as support.

use rslicer_config::enums::{InfillPattern, SurfaceCenter, SurfaceFillOrder};
use rslicer_config::region::SparseInfill;
use rslicer_geometry::{MultiPolygon, Path, Point, Rect, UNITS_PER_MM};
use rslicer_print::{Job, LayerId, Layered, SliceError};

use crate::lightning::{Growth, Lightning};
use crate::patterns::{self, Filled, Request, Scratch};
use crate::smooth::Smoothing;

/// Lines at least as far apart as given, in the same places on every layer.
#[derive(Clone, Copy, Debug)]
pub struct Hatching {
    /// Those that follow the model are not possible: adaptive and support cubic. For lightning there is [`Branches`].
    pub pattern: InfillPattern,
    /// From 0 to 1, where lines touch.
    pub density: f64,
    /// Distance between two lines that touch, in units.
    pub spacing: f64,
    /// Direction in radians.
    pub angle: f64,
    /// For patterns that change with height: number and top of the layer.
    pub layer: u32,
    pub print_z: f64,
}

/// Fills areas, and keeps its working memory for the next.
#[derive(Default)]
pub struct Hatcher {
    scratch: Scratch,
    filled: Filled,
    config: SparseInfill,
}

impl Hatcher {
    /// Passes each line to `line`. Those of patterns made of loops can end where they start.
    ///
    /// The middle of the outermost lines is half a spacing within the area.
    pub fn fill(&mut self, area: &MultiPolygon, how: &Hatching, mut line: impl FnMut(&Path)) {
        for area in area.iter() {
            self.filled.clear();
            let request = Request {
                area,
                pattern: how.pattern,
                density: how.density,
                spacing: how.spacing,
                keep_spacing: true,
                vary_width: false,
                multiline: 1,
                anchor: 1000.0 * UNITS_PER_MM,
                anchor_max: 1000.0 * UNITS_PER_MM,
                angle: how.angle,
                fixed_angle: true,
                keep_direction: true,
                bridge_angle: None,
                // Lines have the same places in all areas.
                bounds: Rect::from_points([Point::ZERO]).inflated(UNITS_PER_MM),
                layer: how.layer,
                thickness: 1,
                z: how.print_z,
                layer_height: 0.2,
                model_z: how.print_z,
                octree: None,
                branches: None,
                depth: None,
                smoothing: Smoothing::new(0.0, 0.0),
                order: SurfaceFillOrder::Default,
                surface_center: Some(SurfaceCenter::EachSurface),
                spiral_last: false,
                resolution: 0.0125 * UNITS_PER_MM,
                nozzle: 0.4 * UNITS_PER_MM,
                gap: 0.0,
                config: &self.config,
            };
            patterns::fill(&request, &mut self.scratch, &mut self.filled);
            self.filled.lines.iter().for_each(&mut line);
            self.filled.thick.iter().for_each(|l| line(l.path()));
        }
    }
}

impl std::fmt::Debug for Hatcher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hatcher").finish_non_exhaustive()
    }
}

/// Lightning: branches that hold the tops of areas, and get fewer further down.
#[derive(Clone, Debug)]
pub struct Branches(Lightning);

impl Branches {
    /// `gap` is the distance between what branches hold, and `height` that of the layers. Both are in units.
    // Orca: Lightning/Generator.cpp::Generator::Generator, the one for support
    pub fn new(job: &Job, areas: &Layered<MultiPolygon>, gap: f64, height: f64) -> Result<Self, SliceError> {
        // Everything leans by up to 45°.
        let growth = Growth { reach: gap, wall_reach: height, prune: height, straighten: height };
        Lightning::new(job, areas, &growth).map(Self)
    }

    /// The branches of a layer. They end on the outline of the area, or on each other.
    pub fn lines(&self, layer: LayerId) -> impl Iterator<Item = &Path> {
        self.0.branches(layer).iter()
    }
}

#[cfg(test)]
mod tests {
    use rslicer_geometry::{AreaOps, Polygon};

    use super::*;

    #[test]
    fn density_gives_the_amount_of_lines() {
        let area = Polygon::from(Rect::new(Point::ZERO, Point::new(4_000_000, 4_000_000))).merged();
        let mut hatcher = Hatcher::default();
        for pattern in [InfillPattern::Rectilinear, InfillPattern::Grid, InfillPattern::Concentric] {
            let how =
                Hatching { pattern, density: 0.2, spacing: 40_000.0, angle: 0.5, layer: 0, print_z: 1.0 };
            let mut covered = 0.0;
            hatcher.fill(&area, &how, |line| covered += line.length() * how.spacing);
            let density = covered / area.area();
            assert!((0.17..0.27).contains(&density), "{pattern:?} {density}");
        }
    }
}
