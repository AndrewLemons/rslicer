//! Interlocks regions of different filaments with beams that alternate between them, so that materials which do not stick
//! to each other hold together.
//!
//! The room is divided into cells, two beams wide and two beams high. Around the border of two regions, a cell gets a
//! beam of each side by side, along X in its lower half and along Y in the upper one.
//!
//! Orca: Feature/Interlocking/InterlockingGenerator.cpp, VoxelUtils.cpp

use rayon::prelude::*;
use rslicer_geometry::{
    AreaOps, EPSILON_MM, MultiPolygon, Point, PointsExt, Polygon, Rect, Rotation, Segment, mm_to_units,
};
use rslicer_print::{FlowRole, ObjectContext, RegionId, SliceError};

use super::{Phases, Regions};
use cells::{Cells, Kernel, Layer, Run};

mod cells;

/// Regions this close count as touching, in units.
const GAP: f64 = 10.0;
/// Makes up for rounding where areas are cut apart and put together, in units.
const ROUNDING: f64 = 5.0;

struct Interlocking<'a> {
    phases: &'a Phases<'a>,
    /// In units.
    beam_width: i32,
    /// Layers of one beam.
    beam_layers: usize,
    /// Cells to stay away from the surface.
    avoidance: usize,
    /// Cells on either side of the border.
    depth: usize,
    rotation: Rotation,
}

/// Interlocks every pair of regions with different filaments, if the settings ask for it.
pub fn generate(
    phases: &Phases,
    context: &ObjectContext,
    mut layers: Vec<Regions>,
) -> Result<Vec<Regions>, SliceError> {
    let config = &context.config.slicing;
    let count = |setting: i32| usize::try_from(setting).unwrap_or(0);
    let (beam_layers, depth) =
        (count(config.interlocking_beam_layer_count), count(config.interlocking_depth));
    if !config.interlocking_beam
        || beam_layers < 1
        || depth < 1
        || config.interlocking_beam_width < EPSILON_MM
    {
        return Ok(layers);
    }
    let work = Interlocking {
        phases,
        beam_width: mm_to_units(config.interlocking_beam_width).max(1),
        beam_layers,
        avoidance: count(config.interlocking_boundary_avoidance),
        depth,
        rotation: Rotation::new(config.interlocking_orientation.to_radians()),
    };
    let filament = |region| context.filament(region, FlowRole::OuterWall);
    for a in context.region_ids() {
        for b in context.region_ids().filter(|b| *b > a && filament(*b) != filament(a)) {
            // Thin walls count from the narrower of both lines, on a thin layer.
            let width = |region: RegionId| -> Result<f64, SliceError> {
                let role = FlowRole::OuterWall;
                let nozzle = context.tools.nozzle(filament(region)).diameter;
                let setting = context.region(region).walls.outer_wall_line_width;
                Ok(role.resolve_width(setting, config.line_width, nozzle))
            };
            let line = rslicer_geometry::mm_to_units_f64(width(a)?.min(width(b)?));
            layers = work.interlock(layers, [a.index(), b.index()], line)?;
        }
    }
    Ok(layers)
}

fn turned(area: &MultiPolygon, rotation: Rotation) -> MultiPolygon {
    let mut area = area.clone();
    area.points_mut().rotate(rotation);
    area
}

impl Interlocking<'_> {
    fn cell_width(&self) -> i32 {
        2 * self.beam_width
    }

    fn cell_layers(&self) -> usize {
        2 * self.beam_layers
    }

    fn interlock(
        &self,
        layers: Vec<Regions>,
        pair: [usize; 2],
        line: f64,
    ) -> Result<Vec<Regions>, SliceError> {
        if pair.iter().any(|r| layers.iter().all(|l| l[*r].is_empty())) {
            return Ok(layers);
        }
        let shells = pair.map(|r| {
            let areas =
                layers.par_iter().map(|regions| turned(&regions[r], self.rotation)).collect::<Vec<_>>();
            self.boundary_cells(&areas, self.depth)
        });
        let [a, b] = shells;
        let mut cells = a?.common(&b?);
        if cells.is_empty() {
            return Ok(layers);
        }
        // An empty layer on top makes the topmost one a surface.
        let mut whole: Vec<MultiPolygon> = layers
            .par_iter()
            .map(|regions| turned(&pair.map(|r| &regions[r]).closed(GAP), self.rotation))
            .collect();
        whole.push(MultiPolygon::new());
        let mut layers = layers;
        if self.avoidance > 0 {
            let air = self.boundary_cells(&whole, self.avoidance)?;
            cells = cells.without(&air);
            layers = self.widen_thin_parts(layers, pair, &cells, line)?;
        }
        self.weave(layers, pair, &cells, &whole)
    }

    /// The cells near the surface of a body, given its area on each layer.
    // Orca: InterlockingGenerator.cpp::InterlockingGenerator::addBoundaryCells
    fn boundary_cells(&self, areas: &[MultiPolygon], size: usize) -> Result<Cells, SliceError> {
        let width = self.cell_width();
        // Cells of an even kernel lie around a corner instead of a middle.
        let shift = if size.is_multiple_of(2) { width / 2 } else { 0 };
        let level_shift = if size.is_multiple_of(2) { self.beam_layers } else { 0 };
        let found = self.phases.layers(84..84, (0..areas.len()).collect(), |_, i: usize| {
            let mut sides = Vec::new();
            let move_by = Point::new(shift, shift).to_vector();
            for ring in areas[i].rings() {
                for s in ring.segments() {
                    walk_line(Segment::new(s.a + move_by, s.b + move_by), width, |column, y| {
                        sides.push(Run { column, from: y, to: y });
                    });
                }
            }
            let skin = if i == 0 { areas[0].clone() } else { areas[i].xor(&areas[i - 1]) };
            let skin = skin.opened(f64::from(width) / 2.0);
            Ok([Layer::new(sides), Layer::new(runs_within(&skin, width, shift))])
        })?;
        // Tops and bottoms count half a cell lower than sides, so there is one level below the bed.
        let skin_level = |i: usize| {
            (i + level_shift + self.cell_layers()).saturating_sub(self.beam_layers) / self.cell_layers()
        };
        let mut levels = vec![Vec::new(); areas.len().div_ceil(self.cell_layers()) + 2];
        for (i, [sides, skin]) in found.into_iter().enumerate() {
            levels[(i + level_shift) / self.cell_layers() + 1].extend(sides.into_runs());
            levels[skin_level(i)].extend(skin.into_runs());
        }
        let levels = levels.into_par_iter().map(Layer::new).collect();
        Ok(Kernel::new(size).dilate(levels))
    }

    /// A row of cells, and the part of each of its cells between two distances across the row.
    fn beam(&self, run: Run, from: i32, to: i32) -> Rect {
        let width = self.cell_width();
        let start = run.column * width;
        Rect::new(Point::new(start + from, run.from * width), Point::new(start + to, (run.to + 1) * width))
    }

    /// Where a strip is too thin to hold beams that stay away from the surface, it grows into the other region.
    // Orca: InterlockingGenerator.cpp::InterlockingGenerator::handleThinAreas
    fn widen_thin_parts(
        &self,
        layers: Vec<Regions>,
        pair: [usize; 2],
        cells: &Cells,
        line: f64,
    ) -> Result<Vec<Regions>, SliceError> {
        let detect = f64::from(self.beam_width) * self.avoidance as f64 + ROUNDING;
        let expand = f64::from(self.beam_width) * (self.avoidance - 1) as f64 + ROUNDING;
        let near: Vec<MultiPolygon> = cells
            .levels(layers.len().div_ceil(self.cell_layers()))
            .par_iter()
            .map(|cells| {
                let whole = |run: &Run| Polygon::from(self.beam(*run, 0, self.cell_width()));
                let squares: Vec<Polygon> = cells.runs().iter().map(whole).collect();
                turned(&squares.closed(ROUNDING).offset(detect), self.rotation.inverse())
            })
            .collect();
        self.phases.layers(84..85, layers, |layer, mut regions| {
            let near = &near[layer.index() / self.cell_layers()];
            let areas = pair.map(|r| std::mem::take(&mut regions[r]));
            if near.is_empty() || areas.iter().any(MultiPolygon::is_empty) {
                pair.into_iter().zip(areas).for_each(|(r, area)| regions[r] = area);
                return Ok(regions);
            }
            let borders = grow_from_air(&areas, line, detect);
            let large = [0, 1].map(|i| areas[i].opened(detect));
            let added = [0, 1].map(|i| {
                let thin = areas[i].difference(&large[i]).offset(expand);
                large[1 - i].intersection(&thin).intersection(near).intersection(&borders[i]).offset(ROUNDING)
            });
            for (i, r) in pair.into_iter().enumerate() {
                regions[r] = areas[i].union(&added[i]).difference(&added[1 - i]).closed(line / 4.0);
            }
            Ok(regions)
        })
    }

    // Orca: InterlockingGenerator.cpp::InterlockingGenerator::applyMicrostructureToOutlines
    fn weave(
        &self,
        layers: Vec<Regions>,
        pair: [usize; 2],
        cells: &Cells,
        whole: &[MultiPolygon],
    ) -> Result<Vec<Regions>, SliceError> {
        let levels = cells.levels(layers.len().div_ceil(self.cell_layers()));
        // For each level, both halves of the height, and both regions.
        let beams: Vec<[[MultiPolygon; 2]; 2]> = levels
            .par_iter()
            .map(|cells| {
                // Beams of neighbouring cells are one.
                [false, true].map(|upper| {
                    let turned_cells = upper.then(|| cells.turned());
                    let runs = turned_cells.as_ref().unwrap_or(cells).runs();
                    [0, 1].map(|side| {
                        let start = side * self.beam_width;
                        let beam = |run: &Run| {
                            let Rect { min, max } = self.beam(*run, start, start + self.beam_width);
                            let turn = |p: Point| if upper { Point::new(p.y, p.x) } else { p };
                            Polygon::from(Rect::new(turn(min), turn(max)))
                        };
                        let beams: Vec<Polygon> = runs.iter().map(beam).collect();
                        turned(&beams.merged(), self.rotation.inverse())
                    })
                })
            })
            .collect();
        self.phases.layers(85..85, layers, |layer, mut regions| {
            let i = layer.index();
            let beams = &beams[i / self.cell_layers()][i / self.beam_layers % 2];
            if beams[0].is_empty() && beams[1].is_empty() {
                return Ok(regions);
            }
            let whole = turned(&whole[i], self.rotation.inverse());
            for (side, r) in pair.into_iter().enumerate() {
                let own = beams[side].intersection(&whole);
                regions[r] = regions[r].difference(&beams[1 - side]).union(&own);
            }
            Ok(regions)
        })
    }
}

/// Grows the parts of two areas that border on air, both at the same pace, until they meet or have gone `reach`.
// Orca: InterlockingGenerator.cpp::InterlockingGenerator::growBorderAreasPerpendicular
fn grow_from_air(areas: &[MultiPolygon; 2], line: f64, reach: f64) -> [MultiPolygon; 2] {
    /// More steps are not worth the time. The settings that ask for them make beams of centimetres.
    const MAX_STEPS: f64 = 64.0;
    let core = areas.offset(line).merged().offset(-2.0 * line);
    let mut borders = [0, 1].map(|i| areas[i].difference(&core));
    let step = line.max(reach / MAX_STEPS);
    for _ in 0..(reach / step) as usize + 2 {
        let grown = [0, 1].map(|i| borders[i].offset(step));
        borders = [0, 1].map(|i| grown[i].difference(&grown[1 - i]));
    }
    borders
}

/// Visits the squares of a grid that a line passes.
// Orca: VoxelUtils.cpp::VoxelUtils::walkLine
fn walk_line(line: Segment, width: i32, mut visit: impl FnMut(i32, i32)) {
    let cell = |p: Point| [p.x.div_euclid(width), p.y.div_euclid(width)];
    let (mut at, end) = (cell(line.a), cell(line.b));
    visit(at[0], at[1]);
    let (start, along) = ([line.a.x, line.a.y].map(f64::from), [line.b.x - line.a.x, line.b.y - line.a.y]);
    // Every step brings it one square closer.
    let steps = at[0].abs_diff(end[0]) + at[1].abs_diff(end[1]);
    for _ in 0..steps {
        // Where along the line it leaves the square in either direction.
        let exit = |d: usize| {
            if at[d] == end[d] {
                return f64::INFINITY;
            }
            let border = f64::from(at[d] + i32::from(along[d] > 0)) * f64::from(width);
            (border - start[d]) / f64::from(along[d])
        };
        let d = usize::from(exit(1) < exit(0));
        at[d] += along[d].signum();
        visit(at[0], at[1]);
    }
}

/// The squares whose middle, moved by `shift`, lies in an area.
// Orca: VoxelUtils.cpp::VoxelUtils::walkDilatedAreas, spreadDotsArea
fn runs_within(area: &MultiPolygon, width: i32, shift: i32) -> Vec<Run> {
    let mut out = Vec::new();
    if area.is_empty() {
        return out;
    }
    let bounds = area.bounds();
    let mut crossings: Vec<f64> = Vec::new();
    for column in (bounds.min.x + shift).div_euclid(width)..=(bounds.max.x + shift).div_euclid(width) {
        // Half a unit aside, so that no corner lies on it.
        let x = f64::from(column * width + width / 2 - shift) + 0.5;
        crossings.clear();
        for s in area.rings().flat_map(|r| r.segments()) {
            let (a, b) = (s.a.as_f64(), s.b.as_f64());
            if (a.x < x) != (b.x < x) {
                crossings.push(a.y + (b.y - a.y) * (x - a.x) / (b.x - a.x));
            }
        }
        crossings.sort_by(f64::total_cmp);
        for inside in crossings.as_chunks::<2>().0 {
            let row = |y: f64| (y + f64::from(shift - width / 2)) / f64::from(width);
            let (from, to) = (row(inside[0]).ceil() as i32, row(inside[1]).floor() as i32);
            if from <= to {
                out.push(Run { column, from, to });
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_visit_all_squares_on_their_way() {
        let cells = |a: (i32, i32), b: (i32, i32)| {
            let mut out = Vec::new();
            walk_line(Segment::new(a.into(), b.into()), 10, |x, y| out.push((x, y)));
            out
        };
        assert_eq!(cells((5, 5), (6, 6)), [(0, 0)]);
        assert_eq!(cells((5, 5), (25, 5)), [(0, 0), (1, 0), (2, 0)]);
        assert_eq!(cells((5, 5), (-5, 8)), [(0, 0), (-1, 0)]);
        assert_eq!(cells((5, 1), (18, 27)), [(0, 0), (0, 1), (1, 1), (1, 2)]);
    }

    #[test]
    fn areas_visit_squares_by_their_middle() {
        let area = Polygon::from(Rect::new((0, 0).into(), (24, 26).into())).merged();
        let run = |column| Run { column, from: 0, to: 2 };
        assert_eq!(runs_within(&area, 10, 0), [run(0), run(1)]);
    }
}
