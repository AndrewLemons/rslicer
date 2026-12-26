//! Finds presets to inherit from: what several others have in common.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::arrange::{Task, arrange, price};
use super::factor::{
    Class, Column, DIMS, PRINTER, Place, Places, Prices, Scope, Solution, class_of, project,
};
use super::tables::Tables;
use super::values::{ValueId, Values};

/// A preset under construction.
pub struct Node {
    pub id: String,
    pub name: String,
    pub parent: Option<usize>,
    /// Whether it can be chosen itself, and is only here because others extend it.
    pub is_choice: bool,
    /// For bases, the settings that they state.
    pub solutions: BTreeMap<usize, Solution>,
}

/// A preset that can be chosen: what it must result in, and what it gets from its parents so far.
pub struct Leaf {
    pub places: Places,
    pub wanted: Vec<Column>,
    pub inherited: Vec<Column>,
    /// Position among the bases.
    pub parent: Option<usize>,
}

/// Settings count by their size, conditions with a fixed price on top.
pub struct Plain<'a>(pub &'a Values);

/// So much that it is only done where nothing else is possible: the format has no word for "not set".
const UNSET: f32 = 1e4;

impl Prices for Plain<'_> {
    fn value(&self, value: ValueId) -> f32 {
        if self.0.is_nil(value) { UNSET } else { self.0.weight(value) }
    }

    fn scope(&self, scope: &Scope) -> f32 {
        0.5 + 0.1 * class_of(scope).count_ones() as f32
    }

    fn are_flat(&self) -> bool {
        true
    }
}

/// Conditions that other settings of the preset use as well are cheap.
pub struct Shared<'a> {
    pub values: &'a Values,
    pub uses: HashMap<Scope, usize>,
}

impl Prices for Shared<'_> {
    fn value(&self, value: ValueId) -> f32 {
        Plain(self.values).value(value)
    }

    fn scope(&self, scope: &Scope) -> f32 {
        2.5 / (1.0 + self.uses.get(scope).copied().unwrap_or(0) as f32)
    }
}

/// A set of all facts.
pub const ALL_FACTS: Class = (1 << DIMS) - 1;

/// Conditions in presets that many inherit are hard to keep in mind, so they must save this much each. Where only some
/// facts may be used at all, everybody inherits it.
const RULE_OF_BRAND: f32 = 1.0;
const RULE_OF_ALL: f32 = 4.0;

/// How many presets have to agree on a value in some place before their base states it.
const VOTES_OF_BRAND: u32 = 2;
const VOTES_OF_ALL: u32 = 6;

/// Settings that a base must save to be worth another file and another place to look.
const LEAST_GAIN: f32 = 12.0;

/// A base has to be a bit better than its children stating a value themselves.
const MARGIN: f32 = 0.5;

/// How much longer a preset may be if every printer has its place in it.
const FOR_ORDER: f32 = 1.3;

pub struct Builder<'a> {
    pub values: &'a Values,
    pub leaves: Vec<Leaf>,
    pub bases: Vec<Node>,
    /// What applies if no preset says anything.
    pub defaults: Vec<Column>,
    /// Settings that every preset states itself, because people look for them there.
    pub own: Vec<usize>,
    /// Sets of printers that conditions can name as one, the widest first.
    pub groups: Vec<BTreeSet<u16>>,
}

/// The settings of a base for a group of leaves, and what it saves.
pub struct Proposal {
    pub solutions: BTreeMap<usize, Solution>,
    pub gain: f32,
}

impl Builder<'_> {
    /// The best base for the leaves, which must all have the same parent, with conditions on these facts only.
    pub fn propose(&self, group: &[usize], facts: Class) -> Proposal {
        let mut proposal = Proposal { solutions: BTreeMap::new(), gain: 0.0 };
        if group.len() < 2 {
            return proposal;
        }
        let prices = Plain(self.values);
        let mut union: Option<Union> = None;
        for option in (0..self.leaves[group[0]].wanted.len()).filter(|option| !self.own.contains(option)) {
            let concerned = group.iter().filter(|leaf| {
                let leaf = &self.leaves[**leaf];
                leaf.wanted[option] != leaf.inherited[option]
            });
            if concerned.count() < 2 {
                continue;
            }
            let cost = |inherited: &dyn Fn(usize, &Leaf) -> Column, limit: f32| {
                let mut sum = 0.0;
                for (position, leaf) in group.iter().enumerate() {
                    let leaf = &self.leaves[*leaf];
                    sum += leaf.places.solve(&leaf.wanted[option], &inherited(position, leaf), &prices).cost;
                    if sum >= limit {
                        break;
                    }
                }
                sum
            };
            let before = cost(&|_, leaf| leaf.inherited[option].clone(), f32::MAX);
            let mut best = (before - MARGIN, None);

            // One value for all.
            let mut votes: BTreeMap<ValueId, usize> = BTreeMap::new();
            for leaf in group {
                *votes.entry(most_common(&self.leaves[*leaf], option)).or_default() += 1;
            }
            let mut votes: Vec<_> = votes.into_iter().map(|(value, count)| (count, value)).collect();
            votes.sort_unstable_by_key(|(count, value)| (usize::MAX - count, *value));
            for (count, value) in votes.iter().take(2) {
                if *count < 2 || self.values.is_nil(*value) {
                    continue;
                }
                let own = prices.value(*value);
                let total = own + cost(&|_, _| Column::Same(*value), best.0 - own);
                if total < best.0 {
                    best = (total, Some(Solution { base: Some(*value), rules: Vec::new(), cost: own }));
                }
            }

            // Values that depend on the place.
            let varied =
                group.iter().filter(|leaf| matches!(self.leaves[**leaf].wanted[option], Column::Each(_)));
            if varied.count() >= 2 {
                let union = union.get_or_insert_with(|| Union::new(&self.leaves, group, facts));
                let (rule, least) = match facts {
                    ALL_FACTS => (RULE_OF_BRAND, VOTES_OF_BRAND),
                    _ => (RULE_OF_ALL, VOTES_OF_ALL),
                };
                let wanted = union.majority(&self.leaves, group, option, self.values, least);
                let inherited = union.inherited(&self.leaves, group, option);
                let solution = union.places.solve(&wanted, &inherited, &prices);
                let own = solution.cost + solution.rules.len() as f32 * rule;
                if own < best.0 {
                    let total = own
                        + cost(
                            &|_, leaf| solution.apply(&leaf.places.places, &leaf.inherited[option]),
                            best.0 - own,
                        );
                    if total < best.0 {
                        best = (total, Some(solution));
                    }
                }
            }
            if let (total, Some(solution)) = best {
                proposal.gain += before - total;
                proposal.solutions.insert(option, solution);
            }
        }
        proposal
    }

    /// Adds a base for the group if it earns its place, and returns whether it did.
    pub fn add(
        &mut self,
        group: &[usize],
        id: String,
        name: String,
        mut proposal: Proposal,
        facts: Class,
    ) -> bool {
        if proposal.gain < LEAST_GAIN {
            return false;
        }
        let union = Union::new(&self.leaves, group, facts);
        let mut tables = Tables::new(self.values, &union.places.places, &self.groups);
        let mut tasks = Vec::new();
        for (option, solution) in &proposal.solutions {
            let inherited = union.inherited(&self.leaves, group, *option);
            let wanted = solution.apply(&union.places.places, &inherited);
            tables.add(*option, &wanted, &inherited, solution);
            tasks.push(Task { option: *option, wanted, inherited });
        }
        let solutions = tables.finish();
        proposal.solutions = self.best(solutions, &union.places, &tasks);
        let parent = self.leaves[group[0]].parent;
        for leaf in group {
            let leaf = &mut self.leaves[*leaf];
            debug_assert_eq!(leaf.parent, parent);
            leaf.parent = Some(self.bases.len());
            for (option, solution) in &proposal.solutions {
                leaf.inherited[*option] = solution.apply(&leaf.places.places, &leaf.inherited[*option]);
            }
        }
        self.bases.push(Node { id, name, parent, is_choice: false, solutions: proposal.solutions });
        true
    }

    /// What a leaf has to state itself if its parent states this in addition.
    pub fn cost_with(&self, leaf: usize, solutions: &BTreeMap<usize, Solution>) -> f32 {
        let leaf = &self.leaves[leaf];
        let inherited = |option: usize| match solutions.get(&option) {
            Some(solution) => solution.apply(&leaf.places.places, &leaf.inherited[option]),
            None => leaf.inherited[option].clone(),
        };
        self.cost(leaf, inherited)
    }

    /// What a leaf has to state itself under another parent.
    pub fn cost_under(&self, leaf: usize, parent: usize) -> f32 {
        let inherited = self.inherited(leaf, parent);
        self.cost(&self.leaves[leaf], |option| inherited[option].clone())
    }

    fn cost(&self, leaf: &Leaf, inherited: impl Fn(usize) -> Column) -> f32 {
        let prices = Plain(self.values);
        let cost = |(option, wanted)| leaf.places.solve(wanted, &inherited(option), &prices).cost;
        leaf.wanted.iter().enumerate().map(cost).sum()
    }

    /// What a leaf inherits from a base.
    fn inherited(&self, leaf: usize, parent: usize) -> Vec<Column> {
        let mut line: Vec<_> = std::iter::successors(Some(parent), |base| self.bases[*base].parent).collect();
        line.reverse();
        let places = &self.leaves[leaf].places.places;
        let mut inherited = self.defaults.clone();
        for (option, solution) in line.into_iter().flat_map(|base| &self.bases[base].solutions) {
            inherited[*option] = solution.apply(places, &inherited[*option]);
        }
        inherited
    }

    pub fn set_parent(&mut self, leaf: usize, parent: usize) {
        self.leaves[leaf].inherited = self.inherited(leaf, parent);
        self.leaves[leaf].parent = Some(parent);
    }

    /// Makes a leaf one that others can extend.
    pub fn publish(&mut self, leaf: usize, id: String) -> usize {
        let leaf = &self.leaves[leaf];
        let solutions = self.finish(leaf);
        self.bases.push(Node { id, name: String::new(), parent: leaf.parent, is_choice: true, solutions });
        self.bases.len() - 1
    }

    /// The settings that a leaf states itself.
    pub fn finish(&self, leaf: &Leaf) -> BTreeMap<usize, Solution> {
        let tasks = (0..leaf.wanted.len()).filter(|option| leaf.wanted[*option] != leaf.inherited[*option]);
        let tasks = tasks.map(|option| Task {
            option,
            wanted: leaf.wanted[option].clone(),
            inherited: leaf.inherited[option].clone(),
        });
        let tasks: Vec<_> = tasks.collect();
        self.best(solve_all(self.values, &leaf.places, &tasks, &self.groups), &leaf.places, &tasks)
    }

    /// The given solutions, or others that follow the printers if these are easier to read.
    fn best(
        &self,
        solutions: BTreeMap<usize, Solution>,
        places: &Places,
        tasks: &[Task],
    ) -> BTreeMap<usize, Solution> {
        let scopes: BTreeSet<_> =
            solutions.values().flat_map(|solution| &solution.rules).map(|(scope, _)| scope).collect();
        if scopes.iter().filter(|scope| !scope[PRINTER].is_empty()).count() < 2 {
            return solutions;
        }
        let other = arrange(self.values, places, tasks, &self.groups);
        if price(self.values, &other) < price(self.values, &solutions) * FOR_ORDER {
            other
        } else {
            solutions
        }
    }
}

/// Settings with few conditions, that are shared by as many of them as possible.
pub fn solve_all(
    values: &Values,
    places: &Places,
    tasks: &[Task],
    groups: &[BTreeSet<u16>],
) -> BTreeMap<usize, Solution> {
    let plain = Plain(values);
    let mut shared = Shared { values, uses: HashMap::new() };
    let mut solutions = Vec::new();
    // The first rounds change which conditions are popular.
    for round in 0..3 {
        let prices: &dyn Prices = if round == 0 { &plain } else { &shared };
        let tasks = tasks.iter().filter(|task| task.wanted != task.inherited);
        solutions =
            tasks.map(|task| (task, places.solve(&task.wanted, &task.inherited, prices))).collect::<Vec<_>>();
        let mut uses = HashMap::new();
        for (scope, _) in solutions.iter().flat_map(|(_, solution)| &solution.rules) {
            *uses.entry(scope.clone()).or_default() += 1;
        }
        shared.uses = uses;
    }
    let mut tables = Tables::new(values, &places.places, groups);
    for (task, solution) in &solutions {
        tables.add(task.option, &task.wanted, &task.inherited, solution);
    }
    tables.finish()
}

fn most_common(leaf: &Leaf, option: usize) -> ValueId {
    match &leaf.wanted[option] {
        Column::Same(value) => *value,
        Column::Each(values) => {
            let mut counts: BTreeMap<ValueId, usize> = BTreeMap::new();
            values.iter().for_each(|value| *counts.entry(*value).or_default() += 1);
            counts.into_iter().rev().max_by_key(|(_, count)| *count).map_or(0, |(value, _)| value)
        }
    }
}

/// All places of a group of leaves.
struct Union {
    places: Places,
    /// For each leaf, the positions of its places.
    positions: Vec<Vec<u32>>,
}

impl Union {
    fn new(leaves: &[Leaf], group: &[usize], facts: Class) -> Self {
        let mut known: HashMap<Place, u32> = HashMap::new();
        let mut places = Vec::new();
        let positions = group.iter().map(|leaf| {
            let own = leaves[*leaf].places.places.iter().map(|place| {
                let place = project(place, facts);
                *known.entry(place).or_insert_with(|| {
                    places.push(place);
                    places.len() as u32 - 1
                })
            });
            own.collect()
        });
        let positions = positions.collect();
        Self { places: Places::new(places), positions }
    }

    /// The value that most want in each place. What fewer than `least` presets want is their own business.
    fn majority(
        &self,
        leaves: &[Leaf],
        group: &[usize],
        option: usize,
        values: &Values,
        least: u32,
    ) -> Column {
        struct Vote {
            value: ValueId,
            count: u32,
            leaves: u32,
            last: usize,
        }
        let mut votes: Vec<Vec<Vote>> = Vec::new();
        votes.resize_with(self.places.places.len(), Vec::new);
        for (leaf, positions) in group.iter().zip(&self.positions) {
            for (i, position) in positions.iter().enumerate() {
                let value = leaves[*leaf].wanted[option].at(i);
                let votes = &mut votes[*position as usize];
                match votes.iter_mut().find(|vote| vote.value == value) {
                    Some(vote) => {
                        vote.count += 1;
                        vote.leaves += u32::from(vote.last != *leaf);
                        vote.last = *leaf;
                    }
                    None => votes.push(Vote { value, count: 1, leaves: 1, last: *leaf }),
                }
            }
        }
        let inherited = self.inherited(leaves, group, option);
        // A single preset that does not set a value keeps the base from setting it.
        let winner = |(place, votes): (usize, &Vec<Vote>)| {
            if votes.iter().any(|vote| values.is_nil(vote.value)) {
                return Some(inherited.at(place));
            }
            let shared = votes.iter().filter(|vote| vote.leaves >= least);
            shared.max_by_key(|vote| (vote.count, std::cmp::Reverse(vote.value))).map(|vote| vote.value)
        };
        let winners: Vec<_> = votes.iter().enumerate().map(winner).collect();
        let mut counts: BTreeMap<ValueId, usize> = BTreeMap::new();
        winners.iter().flatten().for_each(|value| *counts.entry(*value).or_default() += 1);
        let Some((common, _)) =
            counts.into_iter().max_by_key(|(value, count)| (*count, std::cmp::Reverse(*value)))
        else {
            return inherited;
        };
        Column::new(winners.into_iter().map(|winner| winner.unwrap_or(common)).collect())
    }

    /// What the parent of the group gives in each place: the same to all.
    fn inherited(&self, leaves: &[Leaf], group: &[usize], option: usize) -> Column {
        let mut values = vec![0; self.places.places.len()];
        for (leaf, positions) in group.iter().zip(&self.positions) {
            for (i, position) in positions.iter().enumerate() {
                values[*position as usize] = leaves[*leaf].inherited[option].at(i);
            }
        }
        Column::new(values)
    }
}
