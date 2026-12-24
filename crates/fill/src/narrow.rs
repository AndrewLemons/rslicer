//! Finds the parts of solid areas where a pattern would consist of many short lines, which make the printer vibrate.

use std::f64::consts::{FRAC_PI_2, PI};

use rslicer_config::enums::InfillPattern;
use rslicer_geometry::{AreaOps, MultiPolygon, PointsExt, Rotation, UNITS_PER_MM};

use crate::groups::Recipe;
use crate::scan::{ByLine, Scan};
use crate::trace::Tracer;

/// Splits areas into those for the pattern and narrow ones, or returns `None` if nothing is narrow.
// Orca: Fill.cpp::split_solid_surface
pub(crate) fn split(
    recipe: &Recipe<'_>,
    number: u32,
    areas: &MultiPolygon,
) -> Option<(MultiPolygon, MultiPolygon)> {
    use InfillPattern as P;
    let spacing = recipe.spacing;
    if !matches!(recipe.pattern, P::Rectilinear | P::Monotonic | P::MonotonicLine | P::AlignedRectilinear) {
        let wide = areas.opened(spacing).intersection(areas);
        let narrow = areas.difference(&wide);
        return (!narrow.is_empty()).then_some((wide, narrow));
    }

    let turned = recipe.pattern != P::AlignedRectilinear && number / recipe.thickness % 2 == 1;
    let direction = recipe.angle + if turned { PI } else { FRAC_PI_2 };
    split_by_lines(spacing, direction, areas)
}

/// Looks at the lines that would fill the areas, which run across `direction`.
fn split_by_lines(
    spacing: f64,
    direction: f64,
    areas: &MultiPolygon,
) -> Option<(MultiPolygon, MultiPolygon)> {
    let upright = Rotation::new(PI - direction);
    let step = spacing as i64;
    let mut traced = Vec::new();
    let mut by_line = ByLine::default();
    for area in areas.iter() {
        let mut area: MultiPolygon = std::iter::once(area).collect();
        area.points_mut().rotate(upright);
        let bounds = area.bounds();
        let core = area
            .offset_twice(-2.0 * spacing, 3.0 * spacing, rslicer_geometry::MITER)
            .intersection(&area)
            .offset(-0.5 * spacing);
        let count = (bounds.size().x + step - 1) / step;
        let scan = Scan { start: bounds.min.x.into(), step, count: count.max(0) as usize };
        by_line.sort_segments(scan, core.rings().flat_map(|r| r.segments()));
        let mut stretches = Stretches::default();
        for line in 0..scan.count {
            for ends in by_line.of(line).as_chunks::<2>().0 {
                if ends[1].0 - ends[0].0 > spacing {
                    stretches.push([ends[0].0, ends[1].0]);
                }
            }
            stretches.end_line();
        }
        stretches.remove_short();

        let mut tracer = Tracer::new(step, 2.0 * spacing);
        let mut sections = Vec::new();
        for line in 0..scan.count {
            let kept = stretches.line(line).iter().filter(|s| !s.removed);
            sections.clear();
            sections.extend(kept.map(|s| [s.ends[0] - 0.5 * spacing, s.ends[1] + 0.5 * spacing]));
            tracer.advance(scan.x(line), &sections);
        }
        traced.extend(tracer.finish());
    }
    let mut wide = traced.snug();
    wide.points_mut().rotate(upright.inverse());

    // Slivers along wide areas are no use on their own.
    let mut narrow = MultiPolygon::new();
    for part in areas.difference(&wide).iter() {
        if part.offset(-0.5 * spacing).is_empty() && part.offset(0.3 * spacing).overlaps(&wide) {
            wide.push(part);
        } else {
            narrow.push(part);
        }
    }
    if narrow.is_empty() {
        return None;
    }
    // The core was half a line smaller. The reference grows the wide areas into the narrow ones without taking that from them.
    // Their lines would be half a line apart there, but it loses the last one, so they are one and a half apart.
    let wide = wide.offset(0.5 * spacing).intersection(areas);
    let narrow = narrow.difference(&wide);
    Some((wide, narrow))
}

/// Shorter lines make the printer vibrate if there are many of them.
const SHORT: f64 = 4.0 * UNITS_PER_MM;
/// Among short lines, this many long ones do not count.
const MAX_SKIPS: i32 = 2;
/// Short lines next to each other that are fine.
const MAX_SHORT: i32 = 5;

/// The stretches of parallel lines within an area.
#[derive(Default)]
struct Stretches {
    items: Vec<Stretch>,
    /// End of each line in `items`.
    ends: Vec<usize>,
}

struct Stretch {
    ends: [f64; 2],
    removed: bool,
    /// How the search got here, if it did.
    visit: Option<Visit>,
}

#[derive(Clone, Copy)]
struct Visit {
    skips: i32,
    short: i32,
    /// Whether the search started next to a long line.
    from_long: bool,
}

impl Stretch {
    fn is_short(&self) -> bool {
        self.ends[1] - self.ends[0] < SHORT
    }

    fn meets(&self, other: &Self) -> bool {
        self.ends[0] <= other.ends[1] && other.ends[0] <= self.ends[1]
    }
}

impl Stretches {
    fn push(&mut self, ends: [f64; 2]) {
        self.items.push(Stretch { ends, removed: false, visit: None });
    }

    fn end_line(&mut self) {
        self.ends.push(self.items.len());
    }

    fn range(&self, line: usize) -> std::ops::Range<usize> {
        if line >= self.ends.len() {
            return 0..0;
        }
        (if line == 0 { 0 } else { self.ends[line - 1] })..self.ends[line]
    }

    fn line(&self, line: usize) -> &[Stretch] {
        &self.items[self.range(line)]
    }

    /// The stretches of `line` that lie next to `item` on a neighbouring one.
    fn beside(&self, item: usize, line: usize) -> impl Iterator<Item = usize> + '_ {
        self.range(line).filter(move |&i| self.items[i].meets(&self.items[item]))
    }

    fn before(&self, item: usize, line: usize) -> impl Iterator<Item = usize> + '_ {
        line.checked_sub(1).into_iter().flat_map(move |line| self.beside(item, line))
    }

    /// Removes short stretches where many follow each other.
    ///
    /// From each line, a search follows the short stretches to the next lines, across a few long ones.
    // Orca: Fill.cpp::filter_vibrating_extrusions
    fn remove_short(&mut self) {
        for start in 0..self.ends.len() {
            for i in self.range(start) {
                let item = &self.items[i];
                if item.removed || !item.is_short() {
                    self.items[i].visit = None;
                    continue;
                }
                let from_long =
                    self.before(i, start).any(|p| !self.items[p].removed && !self.items[p].is_short());
                self.items[i].visit = Some(Visit { skips: 0, short: 1, from_long });
            }
            for line in start..self.ends.len() {
                for i in self.range(line + 1) {
                    self.items[i].visit = None;
                }
                let mut goes_on = false;
                for i in self.range(line) {
                    let Some(visit) = self.items[i].visit.filter(|_| !self.items[i].removed) else {
                        continue;
                    };
                    goes_on = true;
                    for next in self.range(line + 1) {
                        let to = &self.items[next];
                        let is_short = to.is_short();
                        if to.removed || !to.meets(&self.items[i]) || !is_short && visit.skips >= MAX_SKIPS {
                            continue;
                        }
                        let short = visit.short + i32::from(is_short);
                        let skips = visit.skips + i32::from(!is_short);
                        self.items[next].visit = Some(match to.visit {
                            Some(old) => Visit {
                                skips: old.skips.max(short).min(skips),
                                short: old.short,
                                from_long: old.from_long && visit.from_long,
                            },
                            None => Visit { skips, short, from_long: visit.from_long },
                        });
                    }
                    self.remove_from(i, line);
                }
                if !goes_on {
                    break;
                }
            }
        }
    }

    /// Removes a stretch if it can go, and then those before it that stood only because of it.
    fn remove_from(&mut self, item: usize, line: usize) {
        let mut queue = vec![(item, line)];
        while let Some((i, line)) = queue.pop() {
            let item = &self.items[i];
            let is_dead_end = || {
                let from_long =
                    self.before(i, line).any(|p| self.items[p].visit.is_some_and(|v| v.from_long));
                !from_long && !self.beside(i, line + 1).any(|n| !self.items[n].removed)
            };
            let many = item.visit.is_some_and(|v| v.short > MAX_SHORT);
            if !item.removed && item.is_short() && (many || is_dead_end()) {
                self.items[i].removed = true;
                queue.extend(self.before(i, line).map(|p| (p, line - 1)));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use rslicer_geometry::{Point, Polygon, Rect};

    use super::*;

    /// Lines of both would overlap otherwise, or leave a gap.
    #[test]
    fn wide_and_narrow_areas_share_nothing_and_leave_nothing() {
        let mm = |x: f64| (x * UNITS_PER_MM) as i32;
        let rect = |x: f64, y: f64, w: f64, h: f64| {
            Rect::new(Point::new(mm(x), mm(y)), Point::new(mm(x + w), mm(y + h)))
        };
        let block = Polygon::from(rect(0.0, 0.0, 20.0, 20.0));
        let area = block.union(&Polygon::from(rect(20.0, 5.0, 15.0, 2.0)));
        for direction in [0.0, 0.6, 2.5] {
            let (wide, narrow) = split_by_lines(0.4 * UNITS_PER_MM, direction, &area).unwrap();
            let square_mm = |a: &MultiPolygon| a.area() / UNITS_PER_MM / UNITS_PER_MM;
            assert!(square_mm(&narrow) > 20.0, "{direction}: {}", square_mm(&narrow));
            assert!(square_mm(&wide.intersection(&narrow)) < 0.01, "{direction}");
            assert!(square_mm(&area.difference(&wide.union(&narrow))) < 0.01, "{direction}");
        }
    }

    fn left(lengths: &[f64]) -> Vec<bool> {
        let mut out = Stretches::default();
        for length in lengths {
            out.push([0.0, length * UNITS_PER_MM]);
            out.end_line();
        }
        out.remove_short();
        out.items.iter().map(|s| !s.removed).collect()
    }

    #[test]
    fn keeps_few_short_lines_among_long_ones() {
        assert_eq!(left(&[10.0, 2.0, 2.0, 2.0, 10.0]), [true; 5]);
        assert_eq!(left(&[10.0; 8]), [true; 8]);
    }

    #[test]
    fn removes_many_short_lines() {
        let mut lengths = vec![2.0; 10];
        assert_eq!(left(&lengths), [false; 10]);
        lengths.insert(0, 10.0);
        lengths.push(10.0);
        let kept = left(&lengths);
        // Two that lean on the long line stay.
        assert!(kept[0] && kept[11] && kept[3..11].iter().all(|k| !k), "{kept:?}");
    }
}
