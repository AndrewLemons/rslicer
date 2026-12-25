//! Finds few `[[when]]` tables that say how a setting depends on the facts.
//!
//! The values of a setting are known for every place where a preset is used. A solution is a value for all of them,
//! then exceptions by one fact, then exceptions by several facts together. Exceptions are applied in the order of
//! [`rank`], the same for all settings, so that those with equal conditions can share a table.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use super::values::ValueId;

/// The facts of one place, by [`Dim`]. Each is a number whose meaning is known to the caller.
pub type Place = [u16; DIMS];

pub const DIMS: usize = 7;
pub const MODE: usize = 0;
pub const TOOL: usize = 1;
pub const EXTRUDER: usize = 2;
pub const MATERIAL: usize = 3;
pub const FLOW: usize = 4;
pub const NOZZLE: usize = 5;
pub const PRINTER: usize = 6;

/// More than any other solution costs.
const IMPOSSIBLE: f32 = 1e6;

/// A set of facts, as bits.
pub type Class = u8;

/// A condition: for each fact, the values that match, sorted. Empty if the fact does not matter.
pub type Scope = [Vec<u16>; DIMS];

pub fn class_of(scope: &Scope) -> Class {
    (0..DIMS).filter(|dim| !scope[*dim].is_empty()).fold(0, |class, dim| class | 1 << dim)
}

pub fn matches(scope: &Scope, place: &Place) -> bool {
    scope.iter().zip(place).all(|(list, value)| list.is_empty() || list.contains(value))
}

/// Whether a file can have the condition. Most nozzles are of no stated material, number 0, for which there is no word:
/// a condition that includes them must be the same as not asking.
pub fn is_sayable(scope: &Scope, places: &[Place]) -> bool {
    if !scope[MATERIAL].contains(&0) {
        return true;
    }
    let wider = said(scope);
    places.iter().all(|place| matches(scope, place) || !matches(&wider, place))
}

/// The condition as a file has it.
pub fn said(scope: &Scope) -> Scope {
    let mut scope = scope.clone();
    if scope[MATERIAL].contains(&0) {
        scope[MATERIAL].clear();
    }
    scope
}

/// Whether no place can match both conditions.
pub fn are_apart(a: &Scope, b: &Scope) -> bool {
    let is_apart = |(a, b): (&Vec<u16>, &Vec<u16>)| {
        !a.is_empty() && !b.is_empty() && !a.iter().any(|value| b.contains(value))
    };
    a.iter().zip(b).any(is_apart)
}

/// Where a condition on these facts stands among others: what holds for all printers first, then general conditions before
/// special ones, then what is closer to the hardware.
pub fn rank(class: Class) -> (bool, u32, Class) {
    (class & 1 << PRINTER != 0, class.count_ones(), class)
}

/// The value of one setting in all places of a preset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Column {
    Same(ValueId),
    Each(Box<[ValueId]>),
}

impl Column {
    pub fn new(values: Vec<ValueId>) -> Self {
        match values.first() {
            Some(first) if values.iter().all(|value| value == first) => Self::Same(*first),
            _ => Self::Each(values.into()),
        }
    }

    pub fn at(&self, place: usize) -> ValueId {
        match self {
            Self::Same(value) => *value,
            Self::Each(values) => values[place],
        }
    }
}

/// How to reach the wanted values from the inherited ones.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Solution {
    pub base: Option<ValueId>,
    /// In the order in which they apply.
    pub rules: Vec<(Scope, ValueId)>,
    pub cost: f32,
}

impl Solution {
    /// The values after applying the solution.
    pub fn apply(&self, places: &[Place], inherited: &Column) -> Column {
        if self.rules.is_empty() {
            return self.base.map_or_else(|| inherited.clone(), Column::Same);
        }
        let value = |(i, place): (usize, &Place)| {
            let last = self.rules.iter().rev().find(|(scope, _)| matches(scope, place));
            last.map(|(_, value)| *value).or(self.base).unwrap_or_else(|| inherited.at(i))
        };
        Column::new(places.iter().enumerate().map(value).collect())
    }
}

/// What a solution costs.
pub trait Prices {
    /// Of stating a value.
    fn value(&self, value: ValueId) -> f32;
    /// Of a condition, on top of the value.
    fn scope(&self, scope: &Scope) -> f32;
    /// Whether the price of a condition only depends on the facts in it, and is always the same.
    fn are_flat(&self) -> bool {
        false
    }
}

/// The places of a preset, and what was found out about them.
pub struct Places {
    pub places: Vec<Place>,
    /// How many places each of them stands for.
    weights: Vec<u32>,
    /// The places of each printer, in the order of their other facts.
    pub by_printer: BTreeMap<u16, Vec<u32>>,
    /// Facts that are not the same everywhere.
    varying: Class,
    /// For sets of facts, the cell that each place is in: places in a cell agree on these facts.
    cells: RefCell<HashMap<Class, Rc<Cells>>>,
    /// Solutions by pattern: many settings differ in the same places. Values are numbered in order of appearance.
    known: RefCell<HashMap<Pattern, Solution>>,
}

/// The wanted and the inherited values as numbers, and the prices of these.
type Pattern = (Box<[u16]>, Box<[u32]>);

/// Prices for the values of a pattern.
struct Numbered<'a> {
    values: &'a [ValueId],
    prices: &'a dyn Prices,
}

/// Prices for conditions in which a printer stands for all that are like it.
struct Merged<'a> {
    alike: &'a [Vec<u16>],
    prices: &'a dyn Prices,
}

impl Prices for Merged<'_> {
    fn value(&self, value: ValueId) -> f32 {
        self.prices.value(value)
    }

    fn scope(&self, scope: &Scope) -> f32 {
        if self.prices.are_flat() {
            self.prices.scope(scope)
        } else {
            self.prices.scope(&expand(scope, self.alike))
        }
    }

    fn are_flat(&self) -> bool {
        self.prices.are_flat()
    }
}

/// Names all printers in place of those that stand for them.
fn expand(scope: &Scope, alike: &[Vec<u16>]) -> Scope {
    let mut scope = scope.clone();
    scope[PRINTER] = scope[PRINTER].iter().flat_map(|printer| &alike[*printer as usize]).copied().collect();
    scope[PRINTER].sort_unstable();
    scope
}

impl Prices for Numbered<'_> {
    fn value(&self, value: ValueId) -> f32 {
        self.prices.value(self.values[value as usize])
    }

    fn scope(&self, scope: &Scope) -> f32 {
        self.prices.scope(scope)
    }
}

struct Cells {
    of_place: Vec<u32>,
    /// A place in each cell.
    sample: Vec<u32>,
}

impl Places {
    pub fn new(places: Vec<Place>) -> Self {
        let weights = vec![1; places.len()];
        Self::weighted(places, weights)
    }

    fn weighted(places: Vec<Place>, weights: Vec<u32>) -> Self {
        let mut by_printer: BTreeMap<u16, Vec<u32>> = BTreeMap::new();
        for (i, place) in places.iter().enumerate() {
            by_printer.entry(place[PRINTER]).or_default().push(i as u32);
        }
        by_printer.values_mut().for_each(|own| own.sort_by_key(|i| places[*i as usize]));
        let varies = |dim: &usize| places.iter().any(|place| place[*dim] != places[0][*dim]);
        let varying = (0..DIMS).filter(varies).fold(0, |class, dim| class | 1 << dim);
        Self { places, weights, by_printer, varying, cells: RefCell::default(), known: RefCell::default() }
    }

    fn cells(&self, class: Class) -> Rc<Cells> {
        if let Some(cells) = self.cells.borrow().get(&class) {
            return cells.clone();
        }
        let mut known = HashMap::new();
        let mut sample = Vec::new();
        let of_place = self.places.iter().enumerate().map(|(i, place)| {
            *known.entry(project(place, class)).or_insert_with(|| {
                sample.push(i as u32);
                sample.len() as u32 - 1
            })
        });
        let of_place = of_place.collect();
        let cells = Rc::new(Cells { of_place, sample });
        self.cells.borrow_mut().insert(class, cells.clone());
        cells
    }

    /// The cheapest way found to turn the inherited values into the wanted ones.
    pub fn solve(&self, wanted: &Column, inherited: &Column, prices: &dyn Prices) -> Solution {
        if wanted == inherited {
            return Solution::default();
        }
        if let Column::Same(value) = wanted {
            return Solution { base: Some(*value), rules: Vec::new(), cost: prices.value(*value) };
        }
        let mut values: Vec<ValueId> = Vec::new();
        let mut number = |value: ValueId| {
            let known = values.iter().position(|other| *other == value);
            known.unwrap_or_else(|| {
                values.push(value);
                values.len() - 1
            }) as u32
        };
        let all = 0..self.places.len();
        let wanted: Vec<_> = all.clone().map(|i| number(wanted.at(i))).collect();
        let inherited: Vec<_> = all.map(|i| number(inherited.at(i))).collect();
        let pattern = prices.are_flat().then(|| -> Pattern {
            let numbers = wanted.iter().chain(&inherited).map(|value| *value as u16);
            (numbers.collect(), values.iter().map(|value| prices.value(*value).to_bits()).collect())
        });
        let known = pattern.as_ref().and_then(|pattern| self.known.borrow().get(pattern).cloned());
        let mut solution = known.unwrap_or_else(|| {
            let solution = self.solve_merged(&wanted, &inherited, &Numbered { values: &values, prices });
            if let Some(pattern) = pattern {
                self.known.borrow_mut().insert(pattern, solution.clone());
            }
            solution
        });
        solution.base = solution.base.map(|value| values[value as usize]);
        solution.rules.iter_mut().for_each(|(_, value)| *value = values[*value as usize]);
        solution
    }

    /// Solves with one printer in place of all that want and inherit the same, which are most of them.
    fn solve_merged(&self, wanted: &[ValueId], inherited: &[ValueId], prices: &dyn Prices) -> Solution {
        let mut known: HashMap<Vec<(Place, ValueId, ValueId)>, usize> = HashMap::new();
        let mut alike: Vec<Vec<u16>> = Vec::new();
        for (printer, own) in &self.by_printer {
            let key = own.iter().map(|i| {
                let mut place = self.places[*i as usize];
                place[PRINTER] = 0;
                (place, wanted[*i as usize], inherited[*i as usize])
            });
            let index = *known.entry(key.collect()).or_insert(alike.len());
            if index == alike.len() {
                alike.push(Vec::new());
            }
            alike[index].push(*printer);
        }
        if alike.len() == self.by_printer.len() {
            return self.solve_numbered(wanted, inherited, prices);
        }
        let mut cells: Vec<_> = known.into_iter().map(|(cells, index)| (index, cells)).collect();
        cells.sort_unstable_by_key(|(index, _)| *index);
        let (mut places, mut weights) = (Vec::new(), Vec::new());
        let (mut wanted, mut inherited) = (Vec::new(), Vec::new());
        for (index, cells) in cells {
            for (mut place, want, inherit) in cells {
                place[PRINTER] = index as u16;
                places.push(place);
                weights.push(alike[index].len() as u32);
                wanted.push(want);
                inherited.push(inherit);
            }
        }
        let places = Self::weighted(places, weights);
        let mut solution = places.solve_numbered(&wanted, &inherited, &Merged { alike: &alike, prices });
        solution.rules.iter_mut().for_each(|(scope, _)| *scope = expand(scope, &alike));
        solution
    }

    fn solve_numbered(&self, wanted: &[ValueId], inherited: &[ValueId], prices: &dyn Prices) -> Solution {
        let mut counts = BTreeMap::new();
        for (value, weight) in wanted.iter().zip(&self.weights) {
            *counts.entry(*value).or_insert(0) += *weight as usize;
        }
        let mut common: Vec<_> = counts.iter().map(|(value, count)| (usize::MAX - count, *value)).collect();
        common.sort_unstable();
        let bases = std::iter::once(None).chain(common.iter().take(3).map(|(_, value)| Some(*value)));

        let mut classes: Vec<Class> = (1..1 << DIMS).filter(|class| class & !self.varying == 0).collect();
        classes.sort_by_key(|class| rank(*class));

        let mut best: Option<Solution> = None;
        for base in bases {
            let start = match base {
                Some(value) => vec![value; wanted.len()],
                None => inherited.to_vec(),
            };
            let cost = base.map_or(0.0, |value| prices.value(value));
            let start_with = Solution { base, rules: Vec::new(), cost };
            // Large sets of places are mostly those of bases, whose conditions should be simple anyway.
            let depth = if wanted.len() > 200 { 1 } else { 2 };
            self.search(wanted, start, start_with, &classes, depth, prices, &mut best);
        }
        best.expect("all facts together tell places apart")
    }

    /// Completes a partial solution with exceptions by one of the classes, after up to `depth` others.
    fn search(
        &self,
        wanted: &[ValueId],
        current: Vec<ValueId>,
        so_far: Solution,
        classes: &[Class],
        depth: usize,
        prices: &dyn Prices,
        best: &mut Option<Solution>,
    ) {
        let is_better =
            |cost: f32, best: &Option<Solution>| best.as_ref().is_none_or(|b| cost < b.cost - 1e-4);
        if wanted == current {
            if is_better(so_far.cost, best) {
                *best = Some(so_far);
            }
            return;
        }
        // At least one more exception is needed for each wrong value.
        let mut missing: Vec<_> =
            wanted.iter().zip(&current).filter(|(w, c)| w != c).map(|(wanted, _)| *wanted).collect();
        missing.sort_unstable();
        missing.dedup();
        let least: f32 = missing.iter().map(|value| prices.value(*value)).sum();
        if !is_better(so_far.cost + least, best) {
            return;
        }
        let mut finals: Vec<Class> = Vec::new();
        for class in classes {
            // If fewer facts suffice, more of them do not help.
            if finals.iter().any(|fewer| fewer & class == *fewer) {
                continue;
            }
            let Some(chosen) = self.fix_all(wanted, &current, *class) else { continue };
            finals.push(*class);
            let mut solution = so_far.clone();
            self.add_rules(&mut solution, *class, &chosen, &current, prices);
            if is_better(solution.cost, best) {
                *best = Some(solution);
            }
        }
        if depth == 0 {
            return;
        }
        for (i, class) in classes.iter().enumerate() {
            if finals.contains(class) || class.count_ones() > 2 {
                continue;
            }
            let chosen = self.fix_most(wanted, &current, *class);
            if chosen.is_empty() {
                continue;
            }
            let mut solution = so_far.clone();
            self.add_rules(&mut solution, *class, &chosen, &current, prices);
            let cells = self.cells(*class);
            let next: Vec<_> = (current.iter().zip(&cells.of_place))
                .map(|(value, cell)| chosen.get(cell).copied().unwrap_or(*value))
                .collect();
            self.search(wanted, next, solution, &classes[i + 1..], depth - 1, prices, best);
        }
    }

    /// Values for the cells that are wrong, if every place in them wants the same.
    fn fix_all(
        &self,
        wanted: &[ValueId],
        current: &[ValueId],
        class: Class,
    ) -> Option<BTreeMap<u32, ValueId>> {
        let cells = self.cells(class);
        let mut chosen = BTreeMap::new();
        for (i, cell) in cells.of_place.iter().enumerate() {
            if wanted[i] != current[i] {
                chosen.insert(*cell, wanted[i]);
            }
        }
        let fits = |(i, cell): (usize, &u32)| chosen.get(cell).is_none_or(|value| *value == wanted[i]);
        cells.of_place.iter().enumerate().all(fits).then_some(chosen)
    }

    /// Values for the cells in which another one than the current is right more often.
    fn fix_most(&self, wanted: &[ValueId], current: &[ValueId], class: Class) -> BTreeMap<u32, ValueId> {
        let cells = self.cells(class);
        let mut counts: Vec<BTreeMap<ValueId, u32>> = vec![BTreeMap::new(); cells.sample.len()];
        let mut right = vec![0; cells.sample.len()];
        for (i, cell) in cells.of_place.iter().enumerate() {
            *counts[*cell as usize].entry(wanted[i]).or_default() += self.weights[i];
            right[*cell as usize] += if wanted[i] == current[i] { self.weights[i] } else { 0 };
        }
        let most = counts.iter().enumerate().filter_map(|(cell, counts)| {
            let (value, count) = counts.iter().rev().max_by_key(|(_, count)| **count)?;
            (*count > right[cell]).then_some((cell as u32, *value))
        });
        most.collect()
    }

    fn add_rules(
        &self,
        solution: &mut Solution,
        class: Class,
        chosen: &BTreeMap<u32, ValueId>,
        current: &[ValueId],
        prices: &dyn Prices,
    ) {
        let cells = self.cells(class);
        // Cells in which some place has another value than the key would change if a condition included them.
        let mut by_value: BTreeMap<ValueId, Vec<Place>> = BTreeMap::new();
        for (cell, value) in chosen {
            let place = self.places[cells.sample[*cell as usize] as usize];
            by_value.entry(*value).or_default().push(project(&place, class));
        }
        for (value, needed) in by_value {
            let mut others = vec![false; cells.sample.len()];
            for (i, cell) in cells.of_place.iter().enumerate() {
                others[*cell as usize] |= current[i] != value;
            }
            let forbidden = others
                .iter()
                .enumerate()
                .filter(|(cell, other)| **other && chosen.get(&(*cell as u32)) != Some(&value));
            let forbidden: Vec<_> = forbidden
                .map(|(cell, _)| project(&self.places[cells.sample[cell] as usize], class))
                .collect();
            for scope in cover(&needed, &forbidden, class) {
                if !is_sayable(&scope, &self.places) {
                    solution.cost += IMPOSSIBLE;
                }
                solution.cost += prices.value(value) + prices.scope(&scope);
                solution.rules.push((scope, value));
            }
        }
    }
}

/// The place as conditions on some facts see it.
pub fn project(place: &Place, class: Class) -> Place {
    let mut out = [0; DIMS];
    for dim in 0..DIMS {
        if class & (1 << dim) != 0 {
            out[dim] = place[dim];
        }
    }
    out
}

/// Few conditions that together match all `needed` places and none of the `forbidden` ones.
pub fn cover(needed: &[Place], forbidden: &[Place], class: Class) -> Vec<Scope> {
    let dims: Vec<usize> = (0..DIMS).filter(|dim| class & (1 << dim) != 0).collect();
    let forwards = cover_by(needed, forbidden, &dims);
    if dims.len() < 2 || forwards.len() == 1 {
        return forwards;
    }
    let reversed: Vec<_> = dims.iter().rev().copied().collect();
    let backwards = cover_by(needed, forbidden, &reversed);
    if backwards.len() < forwards.len() { backwards } else { forwards }
}

/// Grows a condition from the first place that is left, along one fact after the other.
fn cover_by(needed: &[Place], forbidden: &[Place], dims: &[usize]) -> Vec<Scope> {
    if let [dim] = dims {
        let mut scope = Scope::default();
        scope[*dim] = needed.iter().map(|place| place[*dim]).collect();
        scope[*dim].sort_unstable();
        scope[*dim].dedup();
        return if needed.is_empty() { Vec::new() } else { vec![scope] };
    }
    let mut left: Vec<Place> = needed.to_vec();
    left.sort_unstable();
    let mut scopes = Vec::new();
    while let Some(first) = left.first().copied() {
        let mut scope = Scope::default();
        dims.iter().for_each(|dim| scope[*dim] = vec![first[*dim]]);
        for dim in dims {
            let except = |place: &&Place| {
                dims.iter().all(|other| other == dim || scope[*other].contains(&place[*other]))
            };
            let mut values: Vec<_> = left.iter().filter(except).map(|place| place[*dim]).collect();
            values.sort_unstable();
            values.dedup();
            let blocked: Vec<_> = forbidden.iter().filter(except).map(|place| place[*dim]).collect();
            values.retain(|value| !blocked.contains(value));
            scope[*dim] = values;
        }
        left.retain(|place| !dims.iter().all(|dim| scope[*dim].contains(&place[*dim])));
        scopes.push(scope);
    }
    scopes
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Flat;

    impl Prices for Flat {
        fn value(&self, _: ValueId) -> f32 {
            1.0
        }

        fn scope(&self, scope: &Scope) -> f32 {
            0.4 + 0.1 * class_of(scope).count_ones() as f32
        }
    }

    /// Printers 0..3 with nozzles 0..3.
    fn places() -> Places {
        let places = (0..9).map(|i| {
            let mut place = [0; DIMS];
            place[PRINTER] = i / 3;
            place[NOZZLE] = i % 3;
            place
        });
        Places::new(places.collect())
    }

    fn solve(wanted: [ValueId; 9], inherited: ValueId) -> Solution {
        let places = places();
        let (wanted, inherited) = (Column::new(wanted.to_vec()), Column::Same(inherited));
        let solution = places.solve(&wanted, &inherited, &Flat);
        assert_eq!(solution.apply(&places.places, &inherited), wanted);
        solution
    }

    #[test]
    fn keeps_what_is_inherited() {
        assert_eq!(solve([4; 9], 4), Solution::default());
        assert_eq!(solve([4; 9], 5).base, Some(4));
    }

    #[test]
    fn uses_the_fact_that_matters() {
        let by_nozzle = solve([7, 1, 1, 7, 1, 1, 7, 1, 1], 1);
        assert_eq!((by_nozzle.base, by_nozzle.rules.len()), (None, 1));
        assert_eq!(by_nozzle.rules[0].0[NOZZLE], [0]);
        assert!(by_nozzle.rules[0].0[PRINTER].is_empty());
        let by_printer = solve([1, 1, 1, 7, 7, 7, 7, 7, 7], 1);
        assert_eq!((by_printer.base, by_printer.rules.len()), (None, 1));
        assert_eq!(by_printer.rules[0].0[PRINTER], [1, 2]);
    }

    #[test]
    fn combines_facts_only_where_needed() {
        // The small nozzle differs everywhere, and in one printer it differs more.
        let solution = solve([7, 1, 1, 8, 1, 1, 7, 1, 1], 1);
        assert_eq!(solution.rules.len(), 2, "{solution:?}");
        assert_eq!(class_of(&solution.rules[0].0), 1 << NOZZLE);
        assert_eq!(class_of(&solution.rules[1].0), 1 << NOZZLE | 1 << PRINTER);
    }

    #[test]
    fn conditions_match_nothing_forbidden() {
        let place = |printer, nozzle| {
            let mut place = [0; DIMS];
            (place[PRINTER], place[NOZZLE]) = (printer, nozzle);
            place
        };
        let needed = [place(0, 0), place(0, 1), place(1, 1), place(2, 0), place(2, 1)];
        let forbidden = [place(1, 0)];
        let scopes = cover(&needed, &forbidden, 1 << NOZZLE | 1 << PRINTER);
        assert_eq!(scopes.len(), 2, "{scopes:?}");
        assert!(needed.iter().all(|place| scopes.iter().any(|scope| matches(scope, place))));
        assert!(!scopes.iter().any(|scope| matches(scope, &forbidden[0])));
    }
}
