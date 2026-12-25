//! Which part of the tower each change of filament gets, and so how large the tower is.
//!
//! The tower consists of blocks behind each other in Y, one for each kind of filament that sticks to itself, and just
//! one if that does not matter. In each row, the layers of the tower, changes take slots of their block from its
//! start. What is left of a block is filled loosely, for as deep as a row above needs it.

use rayon::prelude::*;
use rslicer_config::enums::WipeTowerWallType;
use rslicer_geometry::EPSILON_MM;
use rslicer_print::{FilamentId, ToolId};

use super::TowerError;
use super::settings::{MOST_SIZE, Settings, section};
use super::wall::{Body, min_depth, rib_length};

/// Rounds of deducting what the walls take from the purges, as less purging also makes smaller walls.
const ROUNDS: usize = 5;
/// Purges that change by a smaller share are settled.
const SETTLED: f64 = 0.02;
/// Rows below lines that would not stick to loose fill of another kind are solid.
const SOLID_ROWS: usize = 4;

/// A change of filament that the tower takes part in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Wanted {
    pub from: FilamentId,
    pub to: FilamentId,
    pub tools: [ToolId; 2],
    /// Another nozzle goes on, which may be at the same extruder.
    pub leaves_nozzle: bool,
    /// mm³ to wipe.
    pub volume: f64,
}

/// A layer of the tower, before it is known how large that is.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Need {
    pub z: f64,
    pub height: f64,
    /// The filament that prints at the start.
    pub filament: FilamentId,
    pub tool: ToolId,
    pub changes: Vec<Wanted>,
}

/// Lines side by side in a block.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Slot {
    pub block: usize,
    /// mm from the start of the block.
    pub start: f64,
    pub rows: usize,
    pub pitch: f64,
}

impl Slot {
    pub fn depth(&self) -> f64 {
        self.rows as f64 * self.pitch
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Change {
    pub wanted: Wanted,
    /// mm³ to wipe, after deducting what the filament prints of the walls.
    pub volume: f64,
    pub ram: Option<Slot>,
    pub wipe: Slot,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Row {
    /// Index of the [`Need`].
    pub need: usize,
    /// Height of the nozzle, and of the layer, in mm.
    pub z: f64,
    pub height: f64,
    pub is_first: bool,
    pub filament: FilamentId,
    pub changes: Vec<Change>,
    /// How much of each block the changes take, and how deep it is, in mm.
    pub used: Vec<f64>,
    pub depths: Vec<f64>,
    /// The change after which the walls are printed. `None` is before the first one.
    pub walls_after: Option<usize>,
    /// The same for what is left of each block.
    pub fills_after: Vec<Option<usize>>,
    /// Blocks that lie on filament that they do not stick to.
    pub contact: Vec<bool>,
    /// Blocks without gaps.
    pub solid: Vec<bool>,
}

impl Row {
    /// The filament after a change.
    pub fn filament_after(&self, change: Option<usize>) -> FilamentId {
        change.map_or(self.filament, |i| self.changes[i].wanted.to)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Layout {
    pub body: Body,
    /// The kind of filament of each block.
    pub categories: Vec<i32>,
    /// Those that are printed, from the bottom.
    pub rows: Vec<Row>,
}

/// Which layers without changes are merged into the next one. The first layer never is.
// Orca: WipeTower.cpp::WipeTower::combine_sparse_layers
fn folded(heights: &[f64], sparse: &[bool], max_heights: &[f64]) -> Vec<bool> {
    let mut out = vec![false; heights.len()];
    let mut pending = 0.0;
    for i in 0..heights.len() {
        if i == 0 || !sparse[i] {
            pending = 0.0;
            continue;
        }
        let merged = pending + heights[i];
        let goes_on = sparse.get(i + 1).is_some_and(|s| *s);
        if goes_on && merged + heights[i + 1] <= max_heights[i + 1] + EPSILON_MM {
            out[i] = true;
            pending = merged;
        } else {
            pending = 0.0;
        }
    }
    out
}

/// The most frequent, or the first of these.
fn most_frequent<T: PartialEq + Copy>(items: impl Iterator<Item = T>) -> Option<T> {
    let mut counts: Vec<(T, usize)> = vec![];
    for item in items {
        match counts.iter_mut().find(|(i, _)| *i == item) {
            Some((_, n)) => *n += 1,
            None => counts.push((item, 1)),
        }
    }
    counts.iter().rev().max_by_key(|(_, n)| *n).map(|(item, _)| *item)
}

struct Planner<'a> {
    settings: &'a Settings,
    needs: &'a [Need],
    categories: Vec<i32>,
    /// For each block, between wiped lines, and between lines that leave a nozzle, in mm.
    pitches: Vec<[f64; 2]>,
    /// Factor on the pitches for a tower that would not stand.
    spread: f64,
}

impl Planner<'_> {
    fn category(&self, f: FilamentId) -> i32 {
        if self.settings.primes_only { self.settings.filaments[f.index()].category } else { 0 }
    }

    fn block(&self, f: FilamentId) -> usize {
        let category = self.category(f);
        self.categories.iter().position(|c| *c == category).unwrap_or(0)
    }

    /// mm of filament that leave a nozzle before a change.
    fn parting(&self, change: &Wanted) -> f64 {
        let settings = self.settings;
        if !(settings.primes_only && settings.ramming && change.leaves_nozzle) {
            return 0.0;
        }
        settings.filaments[change.from.index()].parting[kind(change)].length
    }

    // Orca: WipeTower.cpp::WipeTower::calc_block_infill_gap
    fn find_pitches(&mut self) {
        let settings = self.settings;
        let (line, parting) = (settings.line, settings.parting_line());
        let extra = (settings.spacing - 1.0) * line;
        self.pitches = (0..self.categories.len())
            .map(|block| {
                if !settings.primes_only {
                    return [settings.wipe_line() * settings.spacing, 0.0];
                }
                let leaving: Vec<_> = (self.needs.iter().flat_map(|n| &n.changes))
                    .filter(|c| self.block(c.from) == block && self.parting(c) > 0.0)
                    .collect();
                if leaving.is_empty() {
                    return [line + extra, 0.0];
                }
                // The nozzle comes back between the lines.
                let returns =
                    |c: &&Wanted| settings.filaments[c.from.index()].parting[kind(c)].travel_time > 0.0;
                let extra_parting = if leaving.iter().any(returns) { extra.max(line) } else { extra };
                let gap = parting + extra_parting;
                [if gap < 2.0 * parting { line + extra } else { gap }, gap]
            })
            .collect();
    }

    fn slots(
        &self,
        need: &Need,
        is_first: bool,
        change: &Wanted,
        volume: f64,
        width: f64,
    ) -> (Option<Slot>, Slot) {
        let settings = self.settings;
        let spread = if is_first { 1.0 } else { self.spread };
        let slot = |f: FilamentId, length: f64, line: f64, pitch: f64| {
            let usable = (width - settings.line - line).max(1.0);
            let rows = (length / usable - 1e-6).ceil().max(1.0) as usize;
            let pitch = if is_first { line } else { pitch * spread };
            Slot { block: self.block(f), start: 0.0, rows, pitch }
        };
        let from = &settings.filaments[change.from.index()];
        let ram = if settings.primes_only {
            let line = settings.parting_line();
            let length = self.parting(change) * from.area / section(line, need.height);
            let pitch = self.pitches[self.block(change.from)][1];
            (length > 0.0).then(|| slot(change.from, length, line, pitch))
        } else {
            from.ramming.as_ref().map(|ram| {
                let length = ram.volume() / section(ram.width, need.height);
                slot(change.from, length, ram.width, ram.pitch * settings.spacing)
            })
        };
        let length = volume / (section(settings.line, need.height) * settings.flow);
        let pitch = self.pitches[self.block(change.to)][0];
        (ram, slot(change.to, length, settings.wipe_line(), pitch))
    }

    /// The rows for a width, with what each change has to wipe.
    fn rows(&self, volumes: &[Vec<f64>], width: f64) -> Vec<Row> {
        let settings = self.settings;
        let needs = self.needs;
        let sparse: Vec<bool> = needs.iter().map(|n| n.changes.is_empty()).collect();
        let heights: Vec<f64> = needs.iter().map(|n| n.height).collect();
        let is_folded = if settings.combines_sparse {
            let max = |n: &Need| settings.max_layer_heights.get(n.tool.index()).copied().unwrap_or(0.0);
            folded(&heights, &sparse, &needs.iter().map(max).collect::<Vec<_>>())
        } else {
            vec![false; needs.len()]
        };
        let mut last_of_tool: Vec<usize> = vec![0; settings.printable_heights.len()];
        for (i, need) in needs.iter().enumerate() {
            let tools = need.changes.iter().map(|c| c.tools[1]).chain([need.tool]);
            tools.for_each(|t| {
                if let Some(last) = last_of_tool.get_mut(t.index()) {
                    *last = i;
                }
            });
        }

        let mut rows: Vec<Row> = vec![];
        let mut pending = 0.0;
        let mut top = 0.0;
        for (i, need) in needs.iter().enumerate() {
            if settings.skips_sparse && sparse[i] {
                continue;
            }
            pending += need.height;
            if is_folded[i] {
                continue;
            }
            let height = std::mem::take(&mut pending);
            let need = Need { height, ..need.clone() };
            top += height;
            let is_first = rows.is_empty();
            let mut used = vec![0.0; self.categories.len()];
            let changes = need.changes.iter().zip(&volumes[i]).map(|(wanted, &volume)| {
                let (mut ram, mut wipe) = self.slots(&need, is_first, wanted, volume, width);
                // The nozzle cannot come up here again, so it need not get ready for that.
                let tool = wanted.tools[0].index();
                let reach = settings.printable_heights.get(tool).filter(|h| **h > 0.0);
                if settings.primes_only
                    && last_of_tool.get(tool) == Some(&i)
                    && reach.is_some_and(|h| need.z > *h)
                {
                    ram = None;
                }
                for slot in ram.iter_mut().chain([&mut wipe]) {
                    slot.start = used[slot.block];
                    used[slot.block] += slot.depth();
                }
                Change { wanted: *wanted, volume, ram, wipe }
            });
            let changes = changes.collect();
            rows.push(Row {
                need: i,
                z: if settings.skips_sparse { top } else { need.z },
                height,
                is_first,
                filament: need.filament,
                changes,
                depths: used.clone(),
                used,
                walls_after: None,
                fills_after: vec![],
                contact: vec![],
                solid: vec![],
            });
        }
        rows
    }

    /// Every row has to be as deep as those above.
    // Orca: WipeTower.cpp::WipeTower::generate_wipe_tower_blocks
    fn support(&self, rows: &mut [Row], min: f64) {
        for block in 0..self.categories.len() {
            let mut depth: f64 = if block == 0 { min } else { 0.0 };
            for row in rows.iter_mut().rev() {
                depth = depth.max(row.used[block]);
                row.depths[block] = depth;
            }
            // A block between others cannot get smaller.
            if self.settings.keeps_depth || self.categories.len() > 1 {
                rows.iter_mut().for_each(|r| r.depths[block] = depth);
            }
        }
    }

    /// Who prints the walls and fills what is left.
    // Orca: WipeTower.cpp::WipeTower::generate_new, WipeTower2.cpp::WipeTower2::generate
    fn assign(&self, rows: &mut [Row]) {
        let settings = self.settings;
        let weak = |f: FilamentId| settings.filaments[f.index()].is_weak;
        let all = || {
            rows.iter().flat_map(|r| [r.filament].into_iter().chain(r.changes.iter().map(|c| c.wanted.to)))
        };
        let main = settings.wall_filament.or_else(|| {
            let category = most_frequent(all().map(|f| self.category(f)))?;
            most_frequent(all().filter(|f| self.category(*f) == category))
        });
        for row in rows.iter_mut() {
            let stops: Vec<Option<usize>> =
                [None].into_iter().chain((0..row.changes.len()).map(Some)).collect();
            let find = |test: &dyn Fn(FilamentId) -> bool| {
                stops.iter().copied().find(|s| test(row.filament_after(*s)))
            };
            let is_main = |f: FilamentId| Some(f) == main;
            let walls = if settings.walls_first || row.changes.is_empty() {
                None
            } else if settings.primes_only {
                let kind = main.map(|f| self.category(f));
                find(&is_main).or_else(|| find(&|f| Some(self.category(f)) == kind)).unwrap_or(Some(0))
            } else {
                let wanted = settings.wall_filament.and_then(|_| find(&is_main));
                let after = (0..row.changes.len()).find(|i| !weak(row.changes[*i].wanted.to));
                wanted.unwrap_or_else(|| match after {
                    Some(i) => Some(i),
                    None if !weak(row.filament) => None,
                    None => Some(0),
                })
            };
            let fills = self.categories.iter().map(|category| {
                if !settings.primes_only {
                    return walls;
                }
                let own = stops.iter().rev().find(|s| self.category(row.filament_after(**s)) == *category);
                own.copied().unwrap_or(walls)
            });
            let fills = fills.collect();
            row.walls_after = walls;
            row.fills_after = fills;
        }

        // Kind of filament that covers each block.
        let covers: Vec<Vec<i32>> = rows
            .iter()
            .map(|row| {
                (self.categories.iter().enumerate())
                    .map(|(b, category)| match row.used[b] > 0.0 {
                        true => *category,
                        false => self.category(row.filament_after(row.fills_after[b])),
                    })
                    .collect()
            })
            .collect();
        let blocks = 0..self.categories.len();
        let changes_at = |r: usize, b: usize| r > 0 && r < covers.len() && covers[r][b] != covers[r - 1][b];
        for (r, row) in rows.iter_mut().enumerate() {
            row.contact = blocks.clone().map(|b| changes_at(r, b)).collect();
            let is_solid = |b: usize| r == 0 || (r..=r + SOLID_ROWS).any(|r| changes_at(r, b));
            row.solid = blocks.clone().map(is_solid).collect();
        }
    }
}

/// Index of the settings that are for leaving a nozzle: those for a change of the extruder, or of the hotend only.
pub(super) fn kind(change: &Wanted) -> usize {
    usize::from(change.leaves_nozzle && change.tools[0] == change.tools[1])
}

/// Every line of a tower is drawn later, so what settings ask for has to be bounded here: the lines of a slot are as many as
/// its volume divided by the cross-section of a line, which is nothing if the layer is higher than the line can be.
fn check(settings: &Settings, rows: &[Row]) -> Result<(), TowerError> {
    /// Share of a line that its round sides may take.
    const ROUND: f64 = 0.5;
    /// Lines of one change on one layer.
    const MOST_LINES: usize = 10_000;
    for row in rows {
        let ramming =
            |c: &Change| settings.filaments[c.wanted.from.index()].ramming.as_ref().map(|r| r.width);
        let lines = row.changes.iter().filter(|c| c.ram.is_some()).filter_map(ramming);
        let line = lines.fold(settings.line, f64::min);
        let is_fine = section(line, row.height) >= ROUND * line * row.height;
        if !is_fine {
            return Err(TowerError::LayerTooHigh { height: row.height, line });
        }
        let slots = row.changes.iter().flat_map(|c| c.ram.iter().chain([&c.wipe]));
        let depth: f64 = row.depths.iter().sum();
        if depth.is_nan() || depth > MOST_SIZE || slots.into_iter().any(|slot| slot.rows > MOST_LINES) {
            return Err(TowerError::TooLarge);
        }
    }
    Ok(())
}

impl Layout {
    /// Fits the changes into a tower `height` mm high. `finish_volume` is what walls and loose fill of a row take in mm³.
    // Orca: WipeTower.cpp::WipeTower::plan_tower_new, WipeTower2.cpp::WipeTower2::generate, save_on_last_wipe
    pub fn new(
        settings: &Settings,
        needs: &[Need],
        height: f64,
        finish_volume: impl Fn(&Self, &Row) -> f64 + Sync,
    ) -> Result<Self, TowerError> {
        let mut planner = Planner { settings, needs, categories: vec![], pitches: vec![], spread: 1.0 };
        for need in needs {
            let filaments = need.changes.iter().flat_map(|c| [c.from, c.to]);
            for filament in filaments.chain([need.filament]) {
                let category = planner.category(filament);
                if !planner.categories.contains(&category) {
                    planner.categories.push(category);
                }
            }
        }
        planner.find_pitches();

        let mut volumes: Vec<Vec<f64>> =
            needs.iter().map(|n| n.changes.iter().map(|c| c.volume).collect()).collect();
        let is_rib = settings.wall == WipeTowerWallType::Rib;
        let lines = |mm: f64| (mm / settings.line - 1e-6).ceil() * settings.line;
        let rounds = if settings.primes_only { 1 } else { ROUNDS };
        let mut round = 0;
        loop {
            let depth = |rows: &[Row]| rows.first().map_or(0.0, |r| r.depths.iter().sum::<f64>());
            let fit = |planner: &Planner, width: f64| {
                let mut rows = planner.rows(&volumes, width);
                planner.support(&mut rows, 0.0);
                check(settings, &rows)?;
                Ok(rows)
            };
            let mut width = settings.width;
            let mut rows = fit(&planner, width)?;
            let is_idle = depth(&rows) < EPSILON_MM;
            if is_rib && !is_idle {
                // A square of the same size, or a smaller one if fewer rows are filled better.
                let min = 5.0 * settings.wipe_line().max(settings.parting_line());
                width = lines(((depth(&rows) + settings.line) * width).sqrt()).max(min);
                rows = fit(&planner, width)?;
                while width - settings.line >= min {
                    let smaller = fit(&planner, width - settings.line)?;
                    if depth(&smaller) + settings.line > width - settings.line + EPSILON_MM {
                        break;
                    }
                    (width, rows) = (width - settings.line, smaller);
                }
            }
            let min = min_depth(height);
            if is_idle {
                planner.support(&mut rows, min);
            } else if settings.primes_only && !is_rib && depth(&rows) + EPSILON_MM < min {
                planner.spread = min / depth(&rows);
                rows = fit(&planner, width)?;
                planner.spread = 1.0;
            }
            planner.assign(&mut rows);
            let box_depth = depth(&rows) + settings.line;
            let layout = Self {
                body: Body {
                    wall: settings.wall,
                    width,
                    depth: box_depth,
                    height,
                    rib_length: rib_length(width, box_depth, height, settings.extra_rib_length),
                    rib_width: settings.rib_width.min(width / 2.0).min(box_depth / 2.0),
                    fillet: settings.fillet,
                    cone: settings.cone,
                },
                categories: planner.categories.clone(),
                rows,
            };
            round += 1;
            if round >= rounds {
                return Ok(layout);
            }
            let saved = layout.rows.par_iter().filter_map(|row| {
                let i = row.walls_after?;
                let wanted = row.changes[i].wanted;
                let min = settings.filaments[wanted.to.index()].min_purge.min(wanted.volume);
                Some((row.need, i, (wanted.volume - finish_volume(&layout, row)).max(min)))
            });
            let saved: Vec<_> = saved.collect();
            let mut is_settled = true;
            for (need, i, volume) in saved {
                let old = std::mem::replace(&mut volumes[need][i], volume);
                is_settled &= (old - volume).abs() < SETTLED * volume;
            }
            if is_settled {
                return Ok(layout);
            }
        }
    }

    /// Where the box of a row starts and ends in Y.
    pub fn span(&self, row: &Row, line: f64) -> std::ops::Range<f64> {
        let depth = row.depths.iter().sum::<f64>() + line;
        let start = (self.body.depth - depth) / 2.0;
        start..start + depth
    }

    /// Where a block starts in a row.
    pub fn block_start(&self, row: &Row, block: usize, line: f64) -> f64 {
        self.span(row, line).start + line / 2.0 + row.depths[..block].iter().sum::<f64>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thin_layers_without_changes_are_joined() {
        // Orca: test_wipe_tower.cpp, combining sparse layers
        let fold = |sparse: &[u8], caps: &[f64]| {
            let sparse: Vec<bool> = sparse.iter().map(|s| *s == 1).collect();
            let folded = folded(&vec![0.1; sparse.len()], &sparse, caps);
            folded.into_iter().map(u8::from).collect::<Vec<_>>()
        };
        assert_eq!(fold(&[0, 1, 1, 1, 1, 1, 1, 0], &[0.3; 8]), [0, 1, 1, 0, 1, 1, 0, 0]);
        assert_eq!(fold(&[1; 5], &[0.3, 0.3, 0.3, 0.15, 0.3]), [0, 1, 0, 1, 0]);
    }

    #[test]
    fn the_first_of_the_most_frequent_wins() {
        assert_eq!(most_frequent([1, 2, 2, 1, 3].into_iter()), Some(1));
        assert_eq!(most_frequent([1, 2, 2].into_iter()), Some(2));
        assert_eq!(most_frequent(std::iter::empty::<u8>()), None);
    }
}
