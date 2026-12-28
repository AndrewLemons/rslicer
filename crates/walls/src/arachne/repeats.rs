//! Remembers what fills an area, for the same area on other layers.
//!
//! Upright walls have the same outline on many layers, and what fills an area depends on nothing but the area and the
//! settings. So this changes how long the work takes, never its result.

use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, PoisonError};

use rslicer_geometry::{Area, MultiPolygon, Point, Ring};
use rustc_hash::{FxHashMap, FxHasher};

use super::{Bead, Params};

/// How many points of areas and lines are kept, some 4 MB.
const MOST_POINTS: usize = 1 << 18;

/// The areas filled so far by all [`Arachne`](super::Arachne)s that share it.
#[derive(Default)]
pub struct Repeats(Mutex<Known>);

#[derive(Default)]
struct Known {
    by_hash: FxHashMap<u64, Entry>,
    points: usize,
}

struct Entry {
    points: Vec<Point>,
    /// The number of points in each outline.
    lengths: Vec<usize>,
    settings: Settings,
    filled: Arc<Filled>,
}

/// The lines, and the area that is left.
pub(super) type Filled = (Vec<Bead>, MultiPolygon);

/// What the lines depend on besides the area.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Settings {
    pub walls: u32,
    pub is_shell: bool,
    pub params: Params,
}

impl Repeats {
    /// Looks an area up, or fills it.
    pub(super) fn fill(
        &self,
        area: &(impl Area + ?Sized),
        settings: Settings,
        fill: impl FnOnce(&Settings) -> Filled,
    ) -> Filled {
        let rings = || area.outlines().map(|ring: &Ring| &**ring);
        let mut hasher = FxHasher::default();
        rings().for_each(|ring| ring.hash(&mut hasher));
        // Of all settings, these are the ones that differ between lines of one print.
        let Params { outer_spacing, inner_spacing, .. } = settings.params;
        (settings.walls, outer_spacing.to_bits(), inner_spacing.to_bits()).hash(&mut hasher);
        let hash = hasher.finish();
        let is_same = |entry: &Entry| {
            entry.settings == settings
                && rings().map(<[Point]>::len).eq(entry.lengths.iter().copied())
                && rings().flatten().eq(&entry.points)
        };
        let found =
            self.lock().by_hash.get(&hash).filter(|entry| is_same(entry)).map(|e| Arc::clone(&e.filled));
        if let Some(filled) = found {
            return Filled::clone(&filled);
        }

        let filled = fill(&settings);
        let entry = Entry {
            points: rings().flatten().copied().collect(),
            lengths: rings().map(<[Point]>::len).collect(),
            settings,
            filled: Arc::new(filled.clone()),
        };
        self.lock().insert(hash, entry);
        filled
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Known> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Known {
    fn insert(&mut self, hash: u64, entry: Entry) {
        let size = entry.size();
        if size > MOST_POINTS {
            return;
        }
        if self.points + size > MOST_POINTS {
            *self = Self::default();
        }
        let before = self.by_hash.insert(hash, entry);
        self.points = self.points + size - before.map_or(0, |entry| entry.size());
    }
}

impl Entry {
    fn size(&self) -> usize {
        let (beads, rest) = &*self.filled;
        self.points.len()
            + beads.iter().map(|bead| bead.points.len()).sum::<usize>()
            + rest.rings().map(|ring| ring.len()).sum::<usize>()
    }
}

#[cfg(test)]
mod tests {
    use rslicer_geometry::{Polygon, Rect};

    use super::super::tests::params;
    use super::*;

    fn square(at: i32) -> Polygon {
        Polygon::from(Rect::new(Point::new(at, 0), Point::new(at + 1000, 1000)))
    }

    /// Whether an area had to be filled, with a line of `length` points.
    fn is_new(repeats: &Repeats, at: i32, walls: u32, length: usize) -> bool {
        let mut is_new = false;
        let settings = Settings { walls, is_shell: false, params: params() };
        let (beads, _) = repeats.fill(&square(at), settings, |settings| {
            is_new = true;
            let points = vec![Point::new(at, settings.walls as i32); length];
            (vec![Bead { widths: vec![1.0; length], points, ..Bead::default() }], MultiPolygon::new())
        });
        assert_eq!(beads[0].points[0], Point::new(at, walls as i32));
        is_new
    }

    #[test]
    fn the_same_area_is_filled_once() {
        let repeats = Repeats::default();
        assert!(is_new(&repeats, 0, 1, 9));
        assert!(is_new(&repeats, 1, 1, 9), "elsewhere");
        assert!(is_new(&repeats, 0, 2, 9), "with more walls");
        assert!(!is_new(&repeats, 0, 1, 9));
        assert!(!is_new(&repeats, 1, 1, 9));
        assert!(!is_new(&repeats, 0, 2, 9));
    }

    #[test]
    fn little_is_kept() {
        let repeats = Repeats::default();
        for at in 0..100 {
            assert!(is_new(&repeats, at, 1, MOST_POINTS / 10));
            assert!(repeats.lock().points <= MOST_POINTS);
        }
        assert!(!is_new(&repeats, 99, 1, 0));
        assert!(is_new(&repeats, 100, 1, MOST_POINTS));
        assert!(!is_new(&repeats, 99, 1, 0), "one that is too large takes no space");
    }
}
