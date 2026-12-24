use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use rayon::prelude::*;
use rslicer_geometry::Vector;
use rslicer_mesh::Monitor;

use crate::arena::{Arena, Placed};
use crate::input::{Arrangement, Item, Options, Part, Placement, Plate, Pose, Reason};
use crate::pack::{Filled, fill, strategies};

/// The caller stopped the work.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("cancelled")]
pub struct Cancelled;

/// Finds places for all `items`.
///
/// Plates fill up in order. When `plates` are full, copies of `more` are added until there are `max_plates`. All positions
/// are relative to the plate, in the coordinates of its area.
// Orca: Arrange.cpp::arrange, ArrangeJob.cpp, IMEXArrange.cpp
pub fn arrange(
    plates: &[Plate],
    more: Option<&Plate>,
    max_plates: usize,
    items: &[Item],
    options: &Options,
    monitor: Monitor<'_>,
) -> Result<Arrangement, Cancelled> {
    let mut placements: Vec<Result<Placement, Reason>> =
        items.iter().map(|i| Err(refusal(i, options))).collect();
    let mut left: Vec<usize> = (0..items.len()).filter(|&i| placements[i] == Err(Reason::NoRoom)).collect();
    let mut fits_somewhere = vec![false; items.len()];
    let mut out = Arrangement::default();
    let progress = Progress::new(monitor, left.len());
    let mut fresh: Option<Arena> = None;

    for index in 0..max_plates.max(plates.len()) {
        let Some(plate) = plates.get(index).or(more) else { break };
        let is_new = index >= plates.len();
        if is_new && left.is_empty() {
            break;
        }
        let mut order: Vec<(Part, f64, Pose, &Item)> = Vec::new();
        for (i, fixed) in plate.fixed.iter().enumerate() {
            let pose = Pose { rotation: fixed.part.rotation, offset: fixed.offset };
            order.push((Part::Fixed(i), fixed.part.height, pose, &fixed.part));
        }
        let mut tower = None;
        if !plate.locked && !left.is_empty() {
            let arena = Arena::new(plate, items, &left, options);
            let arena = if is_new { &*fresh.get_or_insert(arena) } else { &arena };
            for &i in &left {
                fits_somewhere[i] |= !arena.classes[arena.class_of[i] as usize].shapes.is_empty();
            }
            let filled = fill_best(arena, &left, items, &progress)?;
            if is_new && filled.parts.is_empty() {
                break;
            }
            for part in &filled.parts {
                let pose = pose(arena, part);
                placements[part.item] = Ok(Placement { plate: index, pose });
                order.push((Part::Item(part.item), items[part.item].height, pose, &items[part.item]));
            }
            tower = filled.tower.as_ref().map(|t| pose(arena, t));
            left.retain(|&i| placements[i].is_err());
            progress.settled(items.len() - left.len());
        }
        out.towers.push(tower);
        out.print_order.push(print_order(order, options));
    }
    for i in left {
        if !fits_somewhere[i] {
            placements[i] = Err(Reason::TooLarge);
        }
    }
    out.placements = placements;
    Ok(out)
}

/// Places as many copies of an item as fit on the plate, next to what is there already.
// Orca: FillBedJob.cpp
pub fn fill_plate(
    plate: &Plate,
    item: &Item,
    options: &Options,
    limit: usize,
    monitor: Monitor<'_>,
) -> Result<Vec<Pose>, Cancelled> {
    let area = item.outline.area();
    if plate.locked || refusal(item, options) != Reason::NoRoom {
        return Ok(Vec::new());
    }
    let count = ((plate.area.area().abs() / area) as usize).saturating_add(1).min(limit).min(MAX_COPIES);
    let items = vec![item.clone(); count];
    let all: Vec<usize> = (0..count).collect();
    let arena = Arena::new(plate, &items, &all, options);
    if count == 0 || arena.classes[0].shapes.is_empty() {
        return Ok(Vec::new());
    }
    let filled = fill_best(&arena, &all, &items, &Progress::new(monitor, count))?;
    Ok(filled.parts.iter().map(|p| pose(&arena, p)).collect())
}

/// Nobody prints more parts at once, and tiny ones would take forever.
const MAX_COPIES: usize = 5000;

fn refusal(item: &Item, options: &Options) -> Reason {
    if item.outline.area() <= 0.0 {
        Reason::Empty
    } else if item.height > options.max_height {
        Reason::TooHigh
    } else {
        // Until a plate takes it.
        Reason::NoRoom
    }
}

fn pose(arena: &Arena, part: &Placed) -> Pose {
    Pose { rotation: arena.shape_at(part.shape).rotation, offset: part.offset }
}

fn fill_best(arena: &Arena, items: &[usize], all: &[Item], progress: &Progress) -> Result<Filled, Cancelled> {
    let strategies = strategies(arena, items);
    progress.start(items.len() * strategies.len());
    let step = || progress.step();
    let results: Vec<Option<Filled>> =
        strategies.into_par_iter().map(|s| fill(arena, s, items, all, &step)).collect();
    let mut best: Option<Filled> = None;
    for filled in results {
        let filled = filled.ok_or(Cancelled)?;
        if best.as_ref().is_none_or(|b| filled.beats(b, items.len())) {
            best = Some(filled);
        }
    }
    best.ok_or(Cancelled)
}

/// Printing by object, low parts come first, because the gantry passes over them; then from front to back and left to right.
// Orca: Print.cpp::sequential_print_clearance_valid checks the order, but leaves finding one to the user.
fn print_order(mut parts: Vec<(Part, f64, Pose, &Item)>, options: &Options) -> Vec<Part> {
    let level = |height: f64| {
        options.by_object.map_or(0, |c| u8::from(height > c.rod_height) + u8::from(height > c.lid_height))
    };
    let mut keyed: Vec<_> = parts
        .drain(..)
        .map(|(part, height, pose, item)| {
            let bounds = pose.apply(&item.outline).bounds();
            // Rows count as one when they start within a millimetre.
            const ROW: i32 = rslicer_geometry::UNITS_PER_MM as i32;
            let (along, row) = match options.belt {
                Some(belt) => {
                    let (low, high, side) = match belt.axis {
                        crate::Axis::X => (bounds.min.x, bounds.max.x, bounds.min.y),
                        crate::Axis::Y => (bounds.min.y, bounds.max.y, bounds.min.x),
                    };
                    (side, if belt.reversed { -high } else { low })
                }
                None => (bounds.min.x, bounds.min.y),
            };
            ((level(height), row.div_euclid(ROW), along), part)
        })
        .collect();
    keyed.sort_by_key(|k| k.0);
    keyed.into_iter().map(|k| k.1).collect()
}

/// Turns steps of all strategies into progress that never goes back.
struct Progress<'a> {
    monitor: Monitor<'a>,
    items: usize,
    settled: AtomicUsize,
    steps: AtomicUsize,
    expected: AtomicUsize,
    /// In thousandths.
    reported: AtomicU32,
}

impl<'a> Progress<'a> {
    fn new(monitor: Monitor<'a>, items: usize) -> Self {
        Self {
            monitor,
            items: items.max(1),
            settled: AtomicUsize::new(0),
            steps: AtomicUsize::new(0),
            expected: AtomicUsize::new(1),
            reported: AtomicU32::new(0),
        }
    }

    fn settled(&self, items: usize) {
        self.settled.store(items, Ordering::Relaxed);
    }

    fn start(&self, steps: usize) {
        self.steps.store(0, Ordering::Relaxed);
        self.expected.store(steps.max(1), Ordering::Relaxed);
    }

    /// Whether to go on.
    fn step(&self) -> bool {
        if self.monitor.cancelled.is_some_and(|cancelled| cancelled()) {
            return false;
        }
        let steps = self.steps.fetch_add(1, Ordering::Relaxed) + 1;
        if let Some(progress) = self.monitor.progress {
            let settled = self.settled.load(Ordering::Relaxed).min(self.items) as f64 / self.items as f64;
            let plate = steps as f64 / self.expected.load(Ordering::Relaxed) as f64;
            let done = ((settled + (1.0 - settled) * plate.min(1.0)) * 1000.0) as u32;
            if self.reported.fetch_max(done, Ordering::Relaxed) < done {
                progress(done as f32 / 1000.0);
            }
        }
        true
    }
}

impl Pose {
    pub const IDENTITY: Self = Self { rotation: 0.0, offset: Vector::ZERO };
}
