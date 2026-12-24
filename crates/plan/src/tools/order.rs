//! The order of the filaments on each layer that wastes the least on changes.
//!
//! A layer starts with the filament of the layer before it, so the layers depend on each other: ending a layer with a
//! filament that is cheap to leave can be worth a dearer order within it. The orders are found together, by dynamic
//! programming over the filament that each layer ends with. Within a layer the cheapest path through its filaments for
//! every pair of ends comes from the Held-Karp algorithm, once for each distinct set of filaments.
//!
//! The reference looks one layer ahead and gives up on the optimum for more than eight filaments.

use std::collections::HashMap;
use std::ops::Add;

/// The sum of the changes of an order. Among orders that waste the same, the one with fewer changes is better.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Waste {
    /// In 1/1000 mm³: whole numbers add up to the same sum in any order.
    pub flush: u64,
    pub changes: u32,
}

impl Waste {
    const MAX: Self = Self { flush: u64::MAX / 4, changes: u32::MAX / 4 };

    pub fn mm3(self) -> f64 {
        self.flush as f64 / 1000.0
    }
}

impl Add for Waste {
    type Output = Self;

    fn add(self, other: Self) -> Self {
        Self { flush: self.flush + other.flush, changes: self.changes + other.changes }.min(Self::MAX)
    }
}

/// What it takes to change a nozzle from one filament to another.
#[derive(Clone, Debug, PartialEq)]
pub struct ChangeCosts {
    filaments: usize,
    volumes: Vec<u64>,
}

impl ChangeCosts {
    /// `volume` in mm³ for a change from one filament to another.
    pub fn new(filaments: usize, volume: impl Fn(usize, usize) -> f64) -> Self {
        let pairs = (0..filaments).flat_map(|from| (0..filaments).map(move |to| (from, to)));
        let volumes = pairs.map(|(from, to)| if from == to { 0.0 } else { volume(from, to) });
        // Casts of negative and undefined numbers give zero.
        let volumes = volumes.map(|v| (v.min(1e9) * 1000.0).round() as u64).collect();
        Self { filaments, volumes }
    }

    pub fn change(&self, from: u16, to: u16) -> Waste {
        if from == to {
            return Waste::default();
        }
        let flush = self.volumes[usize::from(from) * self.filaments + usize::from(to)];
        Waste { flush, changes: 1 }
    }

    /// The volume in mm³ for a change.
    pub fn volume(&self, from: u16, to: u16) -> f64 {
        self.change(from, to).mm3()
    }

    /// What it takes to print `sequence` with a nozzle that holds `loaded`.
    pub fn along(&self, loaded: Option<u16>, sequence: impl IntoIterator<Item = u16>) -> Waste {
        let mut waste = Waste::default();
        let mut current = loaded;
        for filament in sequence {
            waste = waste + current.map_or(Waste::default(), |from| self.change(from, filament));
            current = Some(filament);
        }
        waste
    }
}

/// The filaments that a layer needs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Needs {
    /// Without duplicates.
    pub filaments: Vec<u16>,
    /// The filaments are to be printed in the order given.
    pub is_fixed: bool,
    /// Pairs of which the first has to come before the second. They must not contradict each other.
    pub before: Vec<(u16, u16)>,
}

impl Needs {
    pub fn any_order(filaments: Vec<u16>) -> Self {
        Self { filaments, ..Self::default() }
    }

    pub fn fixed(filaments: Vec<u16>) -> Self {
        Self { filaments, is_fixed: true, before: Vec::new() }
    }

    fn allows(&self, order: &[u8]) -> bool {
        let place = |f: u16| order.iter().position(|i| self.filaments[usize::from(*i)] == f);
        self.before.iter().all(|(a, b)| match (place(*a), place(*b)) {
            (Some(a), Some(b)) => a < b,
            _ => true,
        })
    }
}

/// Up to this many filaments on a layer the result is optimal.
const EXACT: usize = 9;

/// The cheapest ways through the filaments of a layer, as indices into them.
struct Ways {
    count: usize,
    /// The waste for each start and end.
    waste: Vec<Waste>,
    /// For more than [`EXACT`] filaments or a fixed order: the ways that were found, by start.
    known: Vec<Option<Vec<u8>>>,
}

impl Ways {
    fn new(needs: &Needs, costs: &ChangeCosts) -> Self {
        let count = needs.filaments.len();
        let mut ways = Self { count, waste: vec![Waste::MAX; count * count], known: Vec::new() };
        if needs.is_fixed {
            ways.known = vec![None; count];
            ways.add(needs, costs, (0..count as u8).collect());
        } else if count > EXACT {
            ways.known = vec![None; count];
            for start in 0..count {
                if let Some(way) = short_way(needs, costs, start as u8) {
                    ways.add(needs, costs, way);
                }
            }
        } else {
            let mut search = Search::new(needs, costs);
            for start in 0..count {
                search.run(start);
                for end in 0..count {
                    ways.waste[start * count + end] = search.total(end);
                }
            }
        }
        ways
    }

    fn add(&mut self, needs: &Needs, costs: &ChangeCosts, way: Vec<u8>) {
        let (start, end) = (usize::from(way[0]), usize::from(way[way.len() - 1]));
        self.waste[start * self.count + end] =
            costs.along(None, way.iter().map(|i| needs.filaments[usize::from(*i)]));
        self.known[start] = Some(way);
    }

    fn way(&self, needs: &Needs, costs: &ChangeCosts, start: usize, end: usize) -> Vec<u16> {
        let way = self.known.get(start).cloned().flatten().unwrap_or_else(|| {
            let mut search = Search::new(needs, costs);
            search.run(start);
            search.way(end)
        });
        way.into_iter().map(|i| needs.filaments[usize::from(i)]).collect()
    }
}

/// The Held-Karp algorithm: the cheapest ways from one filament through every subset of the others.
struct Search {
    count: usize,
    changes: Vec<Waste>,
    /// For each filament, those that must come before it.
    before: Vec<u16>,
    /// By visited set and last filament.
    waste: Vec<Waste>,
    previous: Vec<u8>,
}

impl Search {
    fn new(needs: &Needs, costs: &ChangeCosts) -> Self {
        let filaments = &needs.filaments;
        let count = filaments.len();
        let changes = filaments.iter().flat_map(|a| filaments.iter().map(|b| costs.change(*a, *b)));
        let mut before = vec![0; count];
        for (a, b) in &needs.before {
            let place = |f| filaments.iter().position(|x| *x == f);
            if let (Some(a), Some(b)) = (place(*a), place(*b)) {
                before[b] |= 1 << a;
            }
        }
        Self { count, changes: changes.collect(), before, waste: Vec::new(), previous: Vec::new() }
    }

    fn run(&mut self, start: usize) {
        let count = self.count;
        self.waste.clear();
        self.waste.resize(count << count, Waste::MAX);
        self.previous.resize(count << count, 0);
        if self.before[start] != 0 {
            return;
        }
        self.waste[(1 << start) * count + start] = Waste::default();
        for visited in 1 << start..1usize << count {
            for last in 0..count {
                let so_far = self.waste[visited * count + last];
                if so_far == Waste::MAX {
                    continue;
                }
                for next in 0..count {
                    if visited & 1 << next != 0 || usize::from(self.before[next]) & !visited != 0 {
                        continue;
                    }
                    let total = so_far + self.changes[last * count + next];
                    let slot = (visited | 1 << next) * count + next;
                    if total < self.waste[slot] {
                        self.waste[slot] = total;
                        self.previous[slot] = last as u8;
                    }
                }
            }
        }
    }

    fn total(&self, end: usize) -> Waste {
        self.waste[((1 << self.count) - 1) * self.count + end]
    }

    fn way(&self, end: usize) -> Vec<u8> {
        let mut way = vec![end as u8];
        let (mut visited, mut last) = ((1usize << self.count) - 1, end);
        for _ in 1..self.count {
            let previous = self.previous[visited * self.count + last];
            visited &= !(1 << last);
            last = usize::from(previous);
            way.push(previous);
        }
        way.reverse();
        way
    }
}

/// A good way through many filaments: always to the nearest one, then improved by moving pieces of it around. `None` if
/// the layer cannot start with `start`.
fn short_way(needs: &Needs, costs: &ChangeCosts, start: u8) -> Option<Vec<u8>> {
    let count = needs.filaments.len();
    let change =
        |a: u8, b: u8| costs.change(needs.filaments[usize::from(a)], needs.filaments[usize::from(b)]);
    let mut way = vec![start];
    if !needs.allows(&way) {
        return None;
    }
    let mut left: Vec<u8> = (0..count as u8).filter(|i| *i != start).collect();
    // Whether all that have to precede a filament do.
    let is_ready = |f: u8, left: &[u8]| {
        let f = needs.filaments[usize::from(f)];
        needs
            .before
            .iter()
            .all(|(a, b)| *b != f || !left.iter().any(|l| needs.filaments[usize::from(*l)] == *a))
    };
    if !is_ready(start, &left) {
        return None;
    }
    while !left.is_empty() {
        let last = way[way.len() - 1];
        let ready = (0..left.len()).filter(|i| is_ready(left[*i], &left));
        let next = ready.min_by_key(|i| (change(last, left[*i]), left[*i]))?;
        way.push(left.remove(next));
    }

    let total = |way: &[u8]| way.windows(2).fold(Waste::default(), |sum, w| sum + change(w[0], w[1]));
    let mut best = total(&way);
    // Moving a piece of up to three filaments elsewhere. Every round shortens the way, so it ends.
    loop {
        let mut improved = false;
        for length in 1..=3 {
            for from in 1..=count.saturating_sub(length) {
                for to in 1..=count - length {
                    if from == to {
                        continue;
                    }
                    let mut other = way.clone();
                    let piece: Vec<u8> = other.drain(from..from + length).collect();
                    other.splice(to..to, piece);
                    let waste = total(&other);
                    if waste < best && needs.allows(&other) {
                        (way, best, improved) = (other, waste, true);
                    }
                }
            }
        }
        if !improved {
            return Some(way);
        }
    }
}

/// Orders the filaments of consecutive layers for a single nozzle, which holds `loaded` at first.
///
/// Orca: ToolOrderUtils.cpp::reorder_filaments_for_minimum_flush_volume
pub fn order(layers: &[Needs], costs: &ChangeCosts, loaded: Option<u16>) -> Vec<Vec<u16>> {
    let mut plan = Plan::new(costs, loaded);
    let steps: Vec<_> = layers.iter().map(|needs| plan.add(needs, true)).collect();

    // Walk back from the cheapest end.
    let mut sequences = vec![Vec::new(); layers.len()];
    let mut end = plan.best_end();
    for ((needs, step), sequence) in layers.iter().zip(&steps).zip(&mut sequences).rev() {
        let Some(step) = step else { continue };
        let (start, previous) = step.from[end];
        let ways = &plan.ways[step.ways];
        *sequence = ways.way(needs, costs, usize::from(start), end);
        end = usize::from(previous);
    }
    sequences
}

/// The waste of the best order without the order itself.
pub fn least_waste(layers: &[Needs], costs: &ChangeCosts, loaded: Option<u16>) -> Waste {
    let mut plan = Plan::new(costs, loaded);
    for needs in layers {
        plan.add(needs, false);
    }
    plan.waste.get(plan.best_end()).copied().unwrap_or_default()
}

struct Plan<'a> {
    costs: &'a ChangeCosts,
    known: HashMap<Needs, usize>,
    ways: Vec<Ways>,
    /// The filaments that the layers so far can end with, and the least waste for each.
    ends: Vec<u16>,
    waste: Vec<Waste>,
}

/// How a layer gets to each of its ends: the start, and the end of the layer before.
struct Step {
    ways: usize,
    from: Vec<(u8, u8)>,
}

impl<'a> Plan<'a> {
    fn new(costs: &'a ChangeCosts, loaded: Option<u16>) -> Self {
        let waste = loaded.map(|_| Waste::default()).into_iter().collect();
        Self { costs, known: HashMap::new(), ways: Vec::new(), ends: loaded.into_iter().collect(), waste }
    }

    fn add(&mut self, needs: &Needs, keep_steps: bool) -> Option<Step> {
        let count = needs.filaments.len();
        if count == 0 {
            return None;
        }
        let ways = match self.known.get(needs) {
            Some(known) => *known,
            None => {
                self.ways.push(Ways::new(needs, self.costs));
                self.known.insert(needs.clone(), self.ways.len() - 1);
                self.ways.len() - 1
            }
        };
        let table = &self.ways[ways];
        // The cheapest way to each start.
        let starts = needs.filaments.iter().map(|start| {
            let all = self.ends.iter().zip(&self.waste).enumerate();
            let all = all.map(|(i, (end, waste))| (*waste + self.costs.change(*end, *start), i as u8));
            all.min().unwrap_or_default()
        });
        let starts: Vec<(Waste, u8)> = starts.collect();
        let mut waste = Vec::with_capacity(count);
        let mut from = Vec::with_capacity(if keep_steps { count } else { 0 });
        for end in 0..count {
            let all = (0..count).map(|start| {
                (starts[start].0 + table.waste[start * count + end], start as u8, starts[start].1)
            });
            let (least, start, previous) = all.min().unwrap_or_default();
            waste.push(least);
            if keep_steps {
                from.push((start, previous));
            }
        }
        self.ends.clone_from(&needs.filaments);
        self.waste = waste;
        keep_steps.then_some(Step { ways, from })
    }

    fn best_end(&self) -> usize {
        (0..self.waste.len()).min_by_key(|i| self.waste[*i]).unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sequence of pseudo-random numbers that is the same everywhere.
    fn random(seed: &mut u64) -> usize {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        (*seed >> 20) as usize
    }

    fn permutations(items: &[u16]) -> Vec<Vec<u16>> {
        if items.is_empty() {
            return vec![Vec::new()];
        }
        let mut all = Vec::new();
        for i in 0..items.len() {
            let mut rest = items.to_vec();
            let first = rest.remove(i);
            for mut order in permutations(&rest) {
                order.insert(0, first);
                all.push(order);
            }
        }
        all
    }

    fn brute_force(layers: &[Needs], costs: &ChangeCosts, loaded: Option<u16>) -> Waste {
        let Some((first, rest)) = layers.split_first() else { return Waste::default() };
        let orders = permutations(&first.filaments).into_iter().filter(|order| {
            let place = |f| order.iter().position(|x| *x == f);
            (!first.is_fixed || *order == first.filaments)
                && first.before.iter().all(|(a, b)| place(*a) < place(*b))
        });
        let total = |order: Vec<u16>| {
            let last = order.last().copied().or(loaded);
            costs.along(loaded, order) + brute_force(rest, costs, last)
        };
        orders.map(total).min().unwrap()
    }

    #[test]
    fn finds_the_least_waste() {
        let seed = &mut 0x1234_5678_9abc_def1;
        for round in 0..200 {
            let volumes: Vec<f64> = (0..25).map(|_| (random(seed) % 9) as f64 * 100.0).collect();
            let costs = ChangeCosts::new(5, |a, b| volumes[a * 5 + b]);
            let layers: Vec<_> = (0..4)
                .map(|_| {
                    let set = random(seed) % 32;
                    let filaments: Vec<u16> = (0..5).filter(|f| set & 1 << f != 0).collect();
                    let filaments = filaments[..filaments.len().min(3)].to_vec();
                    let before = match filaments[..] {
                        [a, .., b] if random(seed).is_multiple_of(3) => vec![(a, b)],
                        _ => Vec::new(),
                    };
                    let is_fixed = before.is_empty() && random(seed).is_multiple_of(4);
                    Needs { filaments, is_fixed, before }
                })
                .collect();
            let loaded = (round % 2 == 0).then_some(3);
            let sequences = order(&layers, &costs, loaded);
            let waste = costs.along(loaded, sequences.iter().flatten().copied());
            assert_eq!(waste, brute_force(&layers, &costs, loaded), "{layers:?}");
            assert_eq!(waste, least_waste(&layers, &costs, loaded));
            for (needs, sequence) in layers.iter().zip(&sequences) {
                let mut sorted = sequence.clone();
                sorted.sort_unstable();
                assert_eq!(if needs.is_fixed { sequence } else { &sorted }, &needs.filaments);
            }
        }
    }

    #[test]
    fn many_filaments_get_close_to_the_optimum() {
        // Along a line of 14 colours, the best way through all of them is straight.
        let place = |f: usize| ((f * 5) % 14) as f64;
        let costs = ChangeCosts::new(14, |a, b| (place(a) - place(b)).abs() * 10.0);
        let layers = vec![Needs::any_order((0..14).collect()); 3];
        assert_eq!(least_waste(&layers, &costs, None), Waste { flush: 390_000, changes: 39 });
    }

    #[test]
    fn equal_costs_leave_the_fewest_changes() {
        let costs = ChangeCosts::new(3, |_, _| 45.0);
        let layers = [Needs::fixed(vec![0, 1]), Needs::any_order(vec![0, 1]), Needs::any_order(vec![0, 1])];
        assert_eq!(order(&layers, &costs, None), [vec![0, 1], vec![1, 0], vec![0, 1]]);
        let layers = [vec![0], vec![0, 1, 2], vec![0, 1]].map(Needs::any_order);
        let waste = costs.along(None, order(&layers, &costs, None).into_iter().flatten());
        assert_eq!(waste.changes, 3);
    }

    #[test]
    fn empty_layers_are_skipped() {
        let costs = ChangeCosts::new(2, |_, _| 10.0);
        let layers = [vec![0], vec![], vec![1, 0], vec![]].map(Needs::any_order);
        assert_eq!(order(&layers, &costs, Some(1)), [vec![0], vec![], vec![0, 1], vec![]]);
        assert!(order(&[], &costs, None).is_empty());
    }
}
