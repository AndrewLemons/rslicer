//! Tables that follow the printers: what is true for all of them, then what is different on each.
//!
//! The way of `tables` finds the fewest statements. Where many printers differ in many settings, these end up under dozens
//! of overlapping lists of printers, and nobody can say what applies to one of them. Here printers for which a preset says
//! the same form a class, and classes get tables of their own. Only what several classes have in common to a large extent
//! is moved to a table for them together. This repeats some values, and people can read it.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::bases::{Plain, solve_all};
use super::factor::{Column, DIMS, PRINTER, Place, Places, Prices, Scope, Solution, project};
use super::tables::Tables;
use super::values::{ValueId, Values};

/// How many settings may be repeated to save a table.
pub const PRICE_OF_TABLE: f32 = 10.0;

/// A setting with what it should be and what it is without this preset.
pub struct Task {
    pub option: usize,
    pub wanted: Column,
    pub inherited: Column,
}

/// Printers for which a preset says the same.
struct Class {
    printers: BTreeSet<u16>,
    /// What is different from other printers, under conditions on the other facts.
    solutions: BTreeMap<usize, Solution>,
}

/// The settings of a table, without the printers it is for.
type Said = BTreeMap<usize, ValueId>;

/// Settings under conditions on printers, one class of them after the other.
pub fn arrange(
    values: &Values,
    places: &Places,
    tasks: &[Task],
    groups: &[BTreeSet<u16>],
) -> BTreeMap<usize, Solution> {
    // Printers that agree in all settings, whatever is said about them.
    let mut alike: BTreeMap<Vec<(Place, Vec<(ValueId, ValueId)>)>, Vec<u16>> = BTreeMap::new();
    for (printer, own) in &places.by_printer {
        let key = own.iter().map(|place| {
            let i = *place as usize;
            let values = tasks.iter().map(|task| (task.wanted.at(i), task.inherited.at(i)));
            (without_printer(&places.places[i]), values.collect())
        });
        alike.entry(key.collect()).or_default().push(*printer);
    }
    // By the first printer, with the places of that one.
    let mut alike: Vec<_> = alike.into_values().collect();
    alike.sort_unstable();
    let samples: Vec<Sample> = alike.iter().map(|printers| Sample::new(places, printers[0])).collect();

    let general: Vec<Solution> = tasks.iter().map(|task| for_all(values, places, &samples, task)).collect();
    let current: Vec<Column> = (general.iter().zip(tasks))
        .map(|(solution, task)| solution.apply(&places.places, &task.inherited))
        .collect();

    let mut classes: Vec<Class> = Vec::new();
    // Those with the most nozzles know best what depends on them.
    let mut order: Vec<usize> = (0..samples.len()).collect();
    order.sort_by_key(|i| std::cmp::Reverse(samples[*i].positions.len()));
    for index in order {
        let sample = &samples[index];
        let says_the_same = |class: &&mut Class| {
            tasks.iter().enumerate().all(|(i, task)| {
                let (wanted, current) = (sample.of(&task.wanted), sample.of(&current[i]));
                match class.solutions.get(&task.option) {
                    Some(solution) => solution.apply(&sample.places.places, &current) == wanted,
                    None => wanted == current,
                }
            })
        };
        if let Some(class) = classes.iter_mut().find(says_the_same) {
            class.printers.extend(&alike[index]);
            continue;
        }
        let own: Vec<_> = tasks
            .iter()
            .enumerate()
            .map(|(i, task)| Task {
                option: task.option,
                wanted: sample.of(&task.wanted),
                inherited: sample.of(&current[i]),
            })
            .collect();
        let solutions = solve_all(values, &sample.places, &own, &[]);
        classes.push(Class { printers: alike[index].iter().copied().collect(), solutions });
    }

    let mut out: BTreeMap<usize, Solution> = BTreeMap::new();
    for (task, solution) in tasks.iter().zip(general) {
        if solution.base.is_some() || !solution.rules.is_empty() {
            out.insert(task.option, solution);
        }
    }
    let known: BTreeSet<u16> = places.by_printer.keys().copied().collect();
    for (mut scope, printers, said) in share(values, classes) {
        scope[PRINTER] = name_groups(printers, &known, groups);
        for (option, value) in said {
            out.entry(option).or_default().rules.push((scope.clone(), value));
        }
    }
    let mut tables = Tables::new(values, &places.places, &[]);
    for task in tasks {
        if let Some(solution) = out.get(&task.option) {
            tables.add(task.option, &task.wanted, &task.inherited, solution);
        }
    }
    tables.finish_quickly()
}
fn without_printer(place: &Place) -> Place {
    project(place, !(1 << PRINTER))
}

/// The places of one printer.
struct Sample {
    places: Places,
    /// Where they are among those of all printers.
    positions: Vec<usize>,
}

impl Sample {
    fn new(places: &Places, printer: u16) -> Self {
        let positions: Vec<_> = places.by_printer[&printer].iter().map(|i| *i as usize).collect();
        let own = positions.iter().map(|i| without_printer(&places.places[*i]));
        Self { places: Places::new(own.collect()), positions }
    }

    fn of(&self, column: &Column) -> Column {
        Column::new(self.positions.iter().map(|i| column.at(*i)).collect())
    }
}

/// What to say about a setting without a word about printers, so that the least is left to say about each.
fn for_all(values: &Values, places: &Places, samples: &[Sample], task: &Task) -> Solution {
    let prices = Plain(values);
    let left = |solution: &Solution, limit: f32| {
        let current = solution.apply(&places.places, &task.inherited);
        let mut sum = 0.0;
        for sample in samples {
            sum += sample.places.solve(&sample.of(&task.wanted), &sample.of(&current), &prices).cost;
            if sum >= limit {
                break;
            }
        }
        sum
    };
    let mut best = Solution::default();
    let mut least = left(&best, f32::MAX);

    // The most common value, and the most common one for each nozzle.
    let mut votes: BTreeMap<ValueId, usize> = BTreeMap::new();
    let mut by_place: BTreeMap<Place, (BTreeMap<ValueId, usize>, ValueId)> = BTreeMap::new();
    for sample in samples {
        for (place, i) in sample.places.places.iter().zip(&sample.positions) {
            let value = task.wanted.at(*i);
            *votes.entry(value).or_default() += 1;
            let (votes, _) =
                by_place.entry(*place).or_insert_with(|| (BTreeMap::new(), task.inherited.at(*i)));
            *votes.entry(value).or_default() += 1;
        }
    }
    let most = |votes: &BTreeMap<ValueId, usize>| {
        let most = votes.iter().rev().max_by_key(|(_, count)| **count);
        most.map_or(0, |(value, _)| *value)
    };
    let mut candidates = Vec::new();
    let mut common: Vec<_> = votes.iter().map(|(value, count)| (usize::MAX - count, *value)).collect();
    common.sort_unstable();
    for (_, value) in common.into_iter().take(2).filter(|(_, value)| !values.is_nil(*value)) {
        candidates.push(Solution { base: Some(value), rules: Vec::new(), cost: prices.value(value) });
    }
    let general = Places::new(by_place.keys().copied().collect());
    let wanted = Column::new(by_place.values().map(|(votes, _)| most(votes)).collect());
    if matches!(wanted, Column::Each(_)) {
        let inherited = Column::new(by_place.values().map(|(_, inherited)| *inherited).collect());
        candidates.push(general.solve(&wanted, &inherited, &prices));
    }
    for candidate in candidates {
        let cost = candidate.cost + left(&candidate, least - candidate.cost);
        if cost < least {
            (best, least) = (candidate, cost);
        }
    }
    best
}

/// Moves what classes have in common to tables for several of them, where that is much.
fn share(values: &Values, classes: Vec<Class>) -> Vec<(Scope, BTreeSet<u16>, Said)> {
    // By the conditions on other facts, what each class says.
    let mut said: BTreeMap<Scope, BTreeMap<usize, Said>> = BTreeMap::new();
    for (index, class) in classes.iter().enumerate() {
        for (option, solution) in &class.solutions {
            let base = solution.base.map(|value| (Scope::default(), value));
            for (scope, value) in base.into_iter().chain(solution.rules.iter().cloned()) {
                said.entry(scope).or_default().entry(index).or_default().insert(*option, value);
            }
        }
    }
    let size = |said: &Said| said.values().map(|value| values.weight(*value)).sum::<f32>();
    let mut tables = Vec::new();
    for (scope, mut rows) in said {
        loop {
            let mut best: Option<(f32, Vec<usize>, Said)> = None;
            let own: Vec<_> = rows.iter().collect();
            for (i, (_, first)) in own.iter().enumerate() {
                for (_, second) in &own[i + 1..] {
                    let common: Said = first
                        .iter()
                        .filter(|(option, value)| second.get(*option) == Some(*value))
                        .map(|(option, value)| (*option, *value))
                        .collect();
                    if common.is_empty() || best.as_ref().is_some_and(|(_, _, said)| *said == common) {
                        continue;
                    }
                    let has_all =
                        |said: &Said| common.iter().all(|(option, value)| said.get(option) == Some(value));
                    let users: Vec<_> = own.iter().filter(|(_, said)| has_all(said)).collect();
                    let emptied = users.iter().filter(|(_, said)| said.len() == common.len()).count();
                    let gain =
                        (users.len() - 1) as f32 * size(&common) + (emptied as f32 - 1.0) * PRICE_OF_TABLE;
                    if gain > best.as_ref().map_or(0.0, |(gain, ..)| *gain) {
                        best = Some((gain, users.iter().map(|(class, _)| **class).collect(), common));
                    }
                }
            }
            let Some((_, users, common)) = best else { break };
            for user in &users {
                let left = rows.get_mut(user).expect("it says something");
                left.retain(|option, _| !common.contains_key(option));
            }
            rows.retain(|_, said| !said.is_empty());
            let printers = users.iter().flat_map(|class| &classes[*class].printers).copied().collect();
            tables.push((scope.clone(), printers, common));
        }
        tables.extend(rows.into_iter().map(|(i, said)| (scope.clone(), classes[i].printers.clone(), said)));
    }
    tables
}

/// Adds the rest of a named group of printers if the preset does not know them.
fn name_groups(mut printers: BTreeSet<u16>, known: &BTreeSet<u16>, groups: &[BTreeSet<u16>]) -> Vec<u16> {
    for group in groups {
        let common = group.intersection(&printers).count();
        let is_free = group.iter().all(|printer| printers.contains(printer) || !known.contains(printer));
        if is_free && common >= 2 && common * 2 >= group.len() {
            printers.extend(group);
        }
    }
    printers.into_iter().collect()
}

/// What the tables of a preset cost, by the measure with which they are shared.
pub fn price(values: &Values, solutions: &BTreeMap<usize, Solution>) -> f32 {
    let mut scopes: HashMap<&[Vec<u16>; DIMS], ()> = HashMap::new();
    let mut sum = 0.0;
    for solution in solutions.values() {
        sum += solution.base.map_or(0.0, |value| values.weight(value));
        for (scope, value) in &solution.rules {
            sum += values.weight(*value);
            scopes.insert(scope, ());
        }
    }
    sum + scopes.len() as f32 * PRICE_OF_TABLE
}
