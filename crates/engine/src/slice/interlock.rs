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

/// Column, row and level. Levels are counted in cell heights.
type Cell = [i32; 3];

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

/// The cells around one, as a diamond in the plane and a block in height.
// Orca: VoxelUtils.cpp::DilationKernel
fn kernel(size: usize) -> Vec<Cell> {
    let size = size as i32;
    let (start, end) = (-(size / 2), size - size / 2);
    let mut out = Vec::new();
    // The share of the way from the middle to the rim, in whole numbers.
    let share = |v: i32| {
        let limit = if v < 0 { start } else { (end - 1).max(1) };
        size.pow(3) * v / limit
    };
    for x in start..end {
        for y in start..end {
            if share(x) + share(y) <= size.pow(3) {
                out.extend((start..end).map(|z| [x, y, z]));
            }
        }
    }
    out
}

fn dilate(mut cells: Vec<Cell>, kernel: &[Cell]) -> Vec<Cell> {
    cells.sort_unstable();
    cells.dedup();
    let near = |c: &Cell| kernel.iter().map(|k| [c[0] + k[0], c[1] + k[1], c[2] + k[2]]).collect::<Vec<_>>();
    let mut out: Vec<Cell> = cells.par_iter().flat_map_iter(near).filter(|c| c[2] >= 0).collect();
    out.par_sort_unstable();
    out.dedup();
    out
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
        let b = b?;
        let mut cells = a?;
        cells.retain(|c| b.binary_search(c).is_ok());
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
            cells.retain(|c| air.binary_search(c).is_err());
            layers = self.widen_thin_parts(layers, pair, &cells, line)?;
        }
        self.weave(layers, pair, &cells, &whole)
    }

    /// The cells near the surface of a body, given its area on each layer.
    // Orca: InterlockingGenerator.cpp::InterlockingGenerator::addBoundaryCells
    fn boundary_cells(&self, areas: &[MultiPolygon], size: usize) -> Result<Vec<Cell>, SliceError> {
        let width = self.cell_width();
        // Cells of an even kernel lie around a corner instead of a middle.
        let shift = if size.is_multiple_of(2) { width / 2 } else { 0 };
        let level_shift = if size.is_multiple_of(2) { self.beam_layers } else { 0 };
        let mut cells: Vec<Cell> = Vec::new();
        let found = self.phases.layers(84..84, (0..areas.len()).collect(), |_, i: usize| {
            let level = ((i + level_shift) / self.cell_layers()) as i32;
            let mut out = Vec::new();
            let move_by = Point::new(shift, shift).to_vector();
            for ring in areas[i].rings() {
                for s in ring.segments() {
                    walk_line(Segment::new(s.a + move_by, s.b + move_by), width, |x, y| {
                        out.push([x, y, level])
                    });
                }
            }
            // Tops and bottoms count half a cell lower than sides. Cells below the bed are dropped later.
            let skin_level = (i as i32 + level_shift as i32 - self.beam_layers as i32)
                .div_euclid(self.cell_layers() as i32);
            let skin = if i == 0 { areas[0].clone() } else { areas[i].xor(&areas[i - 1]) };
            let skin = skin.opened(f64::from(width) / 2.0);
            cells_within(&skin, width, shift, |x, y| out.push([x, y, skin_level]));
            out.sort_unstable();
            out.dedup();
            Ok(out)
        })?;
        found.into_iter().for_each(|f| cells.extend(f));
        Ok(dilate(cells, &kernel(size)))
    }

    fn cell_square(&self, [x, y, _]: Cell) -> Polygon {
        let width = self.cell_width();
        Rect::new(Point::new(x * width, y * width), Point::new((x + 1) * width, (y + 1) * width)).into()
    }

    /// The cells of each level, which are sorted by column first.
    fn by_level<'c>(&self, cells: &'c [Cell], layer_count: usize) -> Vec<Vec<&'c Cell>> {
        let mut levels = vec![Vec::new(); layer_count.div_ceil(self.cell_layers())];
        for cell in cells {
            if let Some(level) = levels.get_mut(cell[2] as usize) {
                level.push(cell);
            }
        }
        levels
    }

    /// Where a strip is too thin to hold beams that stay away from the surface, it grows into the other region.
    // Orca: InterlockingGenerator.cpp::InterlockingGenerator::handleThinAreas
    fn widen_thin_parts(
        &self,
        layers: Vec<Regions>,
        pair: [usize; 2],
        cells: &[Cell],
        line: f64,
    ) -> Result<Vec<Regions>, SliceError> {
        let detect = f64::from(self.beam_width) * self.avoidance as f64 + ROUNDING;
        let expand = f64::from(self.beam_width) * (self.avoidance - 1) as f64 + ROUNDING;
        let near: Vec<MultiPolygon> = self
            .by_level(cells, layers.len())
            .par_iter()
            .map(|cells| {
                let squares: Vec<Polygon> = cells.iter().map(|c| self.cell_square(**c)).collect();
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
        cells: &[Cell],
        whole: &[MultiPolygon],
    ) -> Result<Vec<Regions>, SliceError> {
        let levels = self.by_level(cells, layers.len());
        // For each level, both halves of the height, and both regions.
        let beams: Vec<[[MultiPolygon; 2]; 2]> = levels
            .par_iter()
            .map(|cells| {
                [false, true].map(|upper| {
                    [0, 1].map(|side| {
                        let beam = |cell: &&Cell| {
                            let Rect { min, .. } = self.cell_square(**cell).bounds();
                            let (long, start) = (self.cell_width(), side * self.beam_width);
                            let (from, to) = ((start, 0), (start + self.beam_width, long));
                            let at = |(x, y): (i32, i32)| {
                                let (x, y) = if upper { (y, x) } else { (x, y) };
                                Point::new(min.x + x, min.y + y)
                            };
                            Polygon::from(Rect::new(at(from), at(to)))
                        };
                        let beams: Vec<Polygon> = cells.iter().map(beam).collect();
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
    let core = areas.offset(line).merged().offset(-2.0 * line);
    let mut borders = [0, 1].map(|i| areas[i].difference(&core));
    for _ in 0..(reach / line) as usize + 2 {
        let grown = [0, 1].map(|i| borders[i].offset(line));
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

/// Visits the squares whose middle, moved by `shift`, lies in an area.
// Orca: VoxelUtils.cpp::VoxelUtils::walkDilatedAreas, spreadDotsArea
fn cells_within(area: &MultiPolygon, width: i32, shift: i32, mut visit: impl FnMut(i32, i32)) {
    if area.is_empty() {
        return;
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
            for y in row(inside[0]).ceil() as i32..=row(inside[1]).floor() as i32 {
                visit(column, y);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kernels_are_diamonds() {
        assert_eq!(kernel(1), [[0, 0, 0]]);
        // Three of four: the far corner is left out.
        assert_eq!(kernel(2).len(), 3 * 2);
        // Of 3 by 3, the corners are left out.
        assert_eq!(kernel(3).len(), 5 * 3);
    }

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
        let mut out = Vec::new();
        cells_within(&area, 10, 0, |x, y| out.push((x, y)));
        assert_eq!(out, [(0, 0), (0, 1), (0, 2), (1, 0), (1, 1), (1, 2)]);
    }
}
