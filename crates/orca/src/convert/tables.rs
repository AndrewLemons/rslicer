//! Brings the conditions of a whole preset together: the fewest `[[when]]` tables that still give every value.
//!
//! The solver looks at one setting at a time and only names what it has to. Often a wider condition does as well,
//! because the other places have the value anyway or get it from a later table. So conditions are widened until they
//! say something wrong, and tables whose settings all fit into others go away.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::arrange::PRICE_OF_TABLE;
use super::factor::{
    Column, DIMS, PRINTER, Place, Scope, Solution, class_of, is_sayable, matches, rank, said,
};
use super::values::{ValueId, Values};

/// A set of places.
type Bits = Box<[u64]>;

/// Position in [`Tables::scopes`].
type ScopeId = usize;

struct Setting {
    option: usize,
    base: Option<ValueId>,
    /// In the order in which they apply.
    rules: Vec<(ScopeId, ValueId)>,
    /// Where each of the wanted values is right.
    right: BTreeMap<ValueId, Bits>,
    /// Where the value is right that applies without rules.
    rest: Bits,
    /// Where the inherited value is right.
    inherited: Bits,
}

/// What a setting states: its value, and rules in the order in which they apply.
type Statements = (Option<ValueId>, Vec<(ScopeId, ValueId)>);

pub struct Tables<'a> {
    values: &'a Values,
    places: &'a [Place],
    /// Sets of printers that have a name of their own, the widest first.
    groups: &'a [BTreeSet<u16>],
    /// All conditions that were ever tried, with the places that they match.
    scopes: Vec<(Scope, Bits)>,
    known: HashMap<Scope, ScopeId>,
    settings: Vec<Setting>,
}

fn bits(len: usize, is_set: impl Fn(usize) -> bool) -> Bits {
    let mut bits = vec![0u64; len.div_ceil(64)].into_boxed_slice();
    (0..len).filter(|i| is_set(*i)).for_each(|i| bits[i / 64] |= 1 << (i % 64));
    bits
}

impl<'a> Tables<'a> {
    pub fn new(values: &'a Values, places: &'a [Place], groups: &'a [BTreeSet<u16>]) -> Self {
        Self { values, places, groups, scopes: Vec::new(), known: HashMap::new(), settings: Vec::new() }
    }

    /// Adds a setting whose solution turns the inherited values into the wanted ones.
    pub fn add(&mut self, option: usize, wanted: &Column, inherited: &Column, solution: &Solution) {
        let len = self.places.len();
        let is_right = |value: ValueId| bits(len, |i| wanted.at(i) == value);
        let mut right = BTreeMap::new();
        for value in (0..len).map(|i| wanted.at(i)).chain(solution.rules.iter().map(|(_, value)| *value)) {
            right.entry(value).or_insert_with(|| is_right(value));
        }
        let inherited = bits(len, |i| wanted.at(i) == inherited.at(i));
        let rest = solution.base.map_or_else(|| inherited.clone(), is_right);
        let rules = solution.rules.iter().map(|(scope, value)| (self.scope(scope.clone()), *value));
        let mut rules: Vec<_> = rules.collect();
        self.sort(&mut rules);
        // The order depends on which facts are named, so these may not do.
        let mut plain: Vec<_> =
            solution.rules.iter().map(|(scope, value)| (self.scope(said(scope)), *value)).collect();
        self.sort(&mut plain);
        let mut setting = Setting { option, base: solution.base, rules, right, rest, inherited };
        debug_assert!(self.is_right(&setting, &setting.rules));
        if self.is_right(&setting, &plain) {
            setting.rules = plain;
        }
        self.settings.push(setting);
    }

    fn scope(&mut self, scope: Scope) -> ScopeId {
        if let Some(id) = self.known.get(&scope) {
            return *id;
        }
        let mask = bits(self.places.len(), |i| matches(&scope, &self.places[i]));
        self.scopes.push((scope.clone(), mask));
        self.known.insert(scope, self.scopes.len() - 1);
        self.scopes.len() - 1
    }

    fn sort(&self, rules: &mut [(ScopeId, ValueId)]) {
        rules.sort_by_key(|(id, _)| self.key(*id));
    }

    /// The order of tables in a file.
    fn key(&self, id: ScopeId) -> ((bool, u32, u8), &Scope) {
        let scope = &self.scopes[id].0;
        (rank(class_of(scope)), scope)
    }

    /// Whether these rules give a setting the wanted value everywhere.
    fn is_right(&self, setting: &Setting, rules: &[(ScopeId, ValueId)]) -> bool {
        self.are_right(setting, &setting.rest, rules)
    }

    /// The same, with the places where it is right what applies without rules.
    fn are_right(&self, setting: &Setting, rest: &Bits, rules: &[(ScopeId, ValueId)]) -> bool {
        (0..self.places.len().div_ceil(64)).all(|word| {
            let mut left = !0;
            let mut wrong = 0;
            for (scope, value) in rules.iter().rev() {
                let mask = self.scopes[*scope].1[word];
                wrong |= left & mask & !setting.right[value][word];
                left &= !mask;
            }
            let all = match self.places.len() - word * 64 {
                len @ 0..64 => (1 << len) - 1,
                _ => !0,
            };
            (wrong | left & !rest[word]) & all == 0
        })
    }

    /// The rules of a setting with another condition or none in place of one, if they still give the right values.
    fn replaced(
        &self,
        setting: usize,
        from: ScopeId,
        to: Option<ScopeId>,
    ) -> Option<Vec<(ScopeId, ValueId)>> {
        let setting = &self.settings[setting];
        let mut rules = setting.rules.clone();
        let position = rules.iter().position(|(scope, _)| *scope == from)?;
        let (_, value) = rules.remove(position);
        if let Some(to) = to {
            match rules.iter().find(|(scope, _)| *scope == to) {
                // A table holds one value for a setting.
                Some((_, other)) if *other != value => return None,
                Some(_) => {}
                None => rules.push((to, value)),
            }
            self.sort(&mut rules);
        }
        self.is_right(setting, &rules).then_some(rules)
    }

    /// Makes every condition as general as it can be.
    fn widen(&mut self) {
        for index in 0..self.settings.len() {
            let mut position = 0;
            while position < self.settings[index].rules.len() {
                let scope = self.settings[index].rules[position].0;
                let wider = self.wider(scope).into_iter().map(|wider| Some(self.scope(wider)));
                let candidates: Vec<_> = std::iter::once(None).chain(wider).collect();
                match candidates.into_iter().find_map(|wider| self.replaced(index, scope, wider)) {
                    Some(rules) => {
                        self.settings[index].rules = rules;
                        position = 0;
                    }
                    None => position += 1,
                }
            }
        }
    }

    /// Conditions without one of the facts, and with named groups of printers in place of most of their members.
    fn wider(&self, scope: ScopeId) -> Vec<Scope> {
        let scope = &self.scopes[scope].0;
        let mut found = Vec::new();
        if class_of(scope).count_ones() > 1 {
            for dim in (0..DIMS).filter(|dim| !scope[*dim].is_empty()) {
                let mut wider = scope.clone();
                wider[dim].clear();
                found.push(wider);
            }
        }
        found.retain(|wider| is_sayable(wider, self.places));
        found.iter_mut().for_each(|wider| *wider = said(wider));
        for group in self.groups {
            let common = scope[PRINTER].iter().filter(|printer| group.contains(printer)).count();
            if common >= 2 && common < group.len() && common * 2 >= group.len() {
                let mut wider = scope.clone();
                wider[PRINTER].extend(group);
                wider[PRINTER].sort_unstable();
                wider[PRINTER].dedup();
                found.push(wider);
            }
        }
        found
    }

    /// The settings of a table.
    fn users(&self, scope: ScopeId) -> Vec<usize> {
        let uses = |index: &usize| self.settings[*index].rules.iter().any(|(other, _)| *other == scope);
        (0..self.settings.len()).filter(uses).collect()
    }

    fn used_scopes(&self) -> Vec<ScopeId> {
        let used: BTreeSet<_> =
            self.settings.iter().flat_map(|setting| &setting.rules).map(|(scope, _)| *scope).collect();
        let mut used: Vec<_> = used.into_iter().collect();
        used.sort_by_key(|id| self.key(*id));
        used
    }

    /// Moves settings from tables to others, if each has one that it fits into.
    fn dissolve(&mut self, scope: ScopeId, others: &[ScopeId]) -> bool {
        let mut moved = Vec::new();
        for user in self.users(scope) {
            let Some(rules) = others.iter().find_map(|other| self.replaced(user, scope, Some(*other))) else {
                return false;
            };
            moved.push((user, rules));
        }
        moved.into_iter().for_each(|(user, rules)| self.settings[user].rules = rules);
        true
    }

    /// Removes tables that others can stand in for, the smallest first.
    fn merge(&mut self) {
        let mut order = self.used_scopes();
        // The sort keeps the order of the file among equals, and of these the most special ones should go first.
        order.reverse();
        order.sort_by_cached_key(|id| (self.users(*id).len(), Reverse(rank(class_of(&self.scopes[*id].0)))));
        let mut position = 0;
        while position < order.len() {
            let scope = order.remove(position);
            let others: Vec<_> = order.iter().rev().copied().collect();
            if !self.dissolve(scope, &others) {
                order.insert(position, scope);
                position += 1;
            }
        }
    }

    /// Joins tables that differ in one fact, where a condition on either will do for both.
    fn join(&mut self) {
        let mut scopes = self.used_scopes();
        let mut i = 0;
        while i < scopes.len() {
            let mut j = i + 1;
            while j < scopes.len() {
                match self.joined(scopes[i], scopes[j]) {
                    Some(joined) => {
                        scopes.remove(j);
                        scopes[i] = joined;
                        j = i + 1;
                    }
                    None => j += 1,
                }
            }
            i += 1;
        }
    }

    fn joined(&mut self, a: ScopeId, b: ScopeId) -> Option<ScopeId> {
        let (first, second) = (&self.scopes[a].0, &self.scopes[b].0);
        let mut differing = (0..DIMS).filter(|dim| first[*dim] != second[*dim]);
        let dim = differing.next()?;
        if differing.next().is_some() || class_of(first) != class_of(second) {
            return None;
        }
        let mut joined = first.clone();
        joined[dim].extend(&second[dim]);
        joined[dim].sort_unstable();
        joined[dim].dedup();
        if !is_sayable(&joined, self.places) {
            return None;
        }
        let joined = self.scope(joined);
        let mut before = Vec::new();
        for from in [a, b].into_iter().filter(|from| *from != joined) {
            for user in self.users(from) {
                let Some(rules) = self.replaced(user, from, Some(joined)) else {
                    before.into_iter().rev().for_each(|(user, rules)| {
                        let setting: &mut Setting = &mut self.settings[user];
                        setting.rules = rules;
                    });
                    return None;
                };
                before.push((user, std::mem::replace(&mut self.settings[user].rules, rules)));
            }
        }
        Some(joined)
    }

    /// The statements of a setting with these conditions only, which are in the order in which they apply.
    fn express(&self, setting: &Setting, scopes: &[ScopeId]) -> Option<Statements> {
        let len = self.places.len();
        let mut left = bits(len, |_| true);
        // From the last table to the first: one that wants the same everywhere, but for what later ones settle, may say so.
        let mut rules = Vec::new();
        let same = |mask: &[u64], left: &[u64]| {
            let first = mask.iter().zip(left).position(|(mask, left)| mask & left != 0)?;
            let is_right = |right: &Bits| {
                (mask.iter().zip(left).zip(right)).all(|((mask, left), right)| mask & left & !right == 0)
            };
            let near = |right: &Bits| mask[first] & left[first] & right[first] != 0;
            let value = setting.right.iter().find(|(_, right)| near(right) && is_right(right))?.0;
            (!self.values.is_nil(*value)).then_some(*value)
        };
        for scope in scopes.iter().rev() {
            let mask = &self.scopes[*scope].1;
            if let Some(value) = same(mask, &left) {
                rules.push((*scope, value));
                left.iter_mut().zip(mask).for_each(|(left, mask)| *left &= !mask);
            }
        }
        rules.reverse();
        let is_inherited = left.iter().zip(&setting.inherited).all(|(left, right)| left & !right == 0);
        let base = match is_inherited {
            true => None,
            false => Some(same(&bits(len, |_| true), &left)?),
        };
        let rest = base.map_or(&setting.inherited, |base| &setting.right[&base]);
        // Most of these say what is so anyway. Special conditions go first.
        for index in (0..rules.len()).rev() {
            let rule = rules.remove(index);
            if !self.are_right(setting, rest, &rules) {
                rules.insert(index, rule);
            }
        }
        Some((base, rules))
    }

    /// Does without tables whose settings can be said with the others at the price of a few more statements.
    fn reduce(&mut self) {
        let weight = |(base, rules): &Statements| {
            let stated = base.iter().chain(rules.iter().map(|(_, value)| value));
            stated.map(|value| self.values.weight(*value)).sum::<f32>()
        };
        loop {
            let mut scopes = self.used_scopes();
            let mut order: Vec<_> = scopes.iter().map(|scope| (self.users(*scope).len(), *scope)).collect();
            order.sort_by_key(|(users, _)| *users);
            let before = order.len();
            for (_, scope) in order {
                let others: Vec<_> = scopes.iter().copied().filter(|other| *other != scope).collect();
                let mut more = 0.0;
                let mut changed = Vec::new();
                for user in self.users(scope) {
                    let setting = &self.settings[user];
                    let Some(new) = self.express(setting, &others) else {
                        more = f32::MAX;
                        break;
                    };
                    more += weight(&new) - weight(&(setting.base, setting.rules.clone()));
                    if more > PRICE_OF_TABLE {
                        break;
                    }
                    changed.push((user, new));
                }
                if more > PRICE_OF_TABLE {
                    continue;
                }
                for (user, (base, rules)) in changed {
                    let setting = &mut self.settings[user];
                    setting.rest = base.map_or(&setting.inherited, |base| &setting.right[&base]).clone();
                    (setting.base, setting.rules) = (base, rules);
                }
                scopes = others;
            }
            if scopes.len() == before {
                return;
            }
        }
    }

    /// The solutions as they are, but for tables that are not worth their while.
    pub fn finish_quickly(mut self) -> BTreeMap<usize, Solution> {
        self.reduce();
        self.solutions()
    }

    pub fn finish(mut self) -> BTreeMap<usize, Solution> {
        self.widen();
        self.merge();
        self.join();
        self.reduce();
        self.solutions()
    }

    fn solutions(self) -> BTreeMap<usize, Solution> {
        let scopes = &self.scopes;
        let solution = |setting: &Setting| {
            let rules = setting.rules.iter().map(|(scope, value)| (scopes[*scope].0.clone(), *value));
            (setting.option, Solution { base: setting.base, rules: rules.collect(), cost: 0.0 })
        };
        self.settings.iter().map(solution).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::factor::NOZZLE;

    fn place(printer: u16, nozzle: u16) -> Place {
        let mut place = [0; DIMS];
        (place[PRINTER], place[NOZZLE]) = (printer, nozzle);
        place
    }

    fn scope(printers: &[u16], nozzles: &[u16]) -> Scope {
        let mut scope = Scope::default();
        (scope[PRINTER], scope[NOZZLE]) = (printers.to_vec(), nozzles.to_vec());
        scope
    }

    fn values() -> Values {
        let mut values = Values::default();
        (0..10).for_each(|i| assert_eq!(values.intern(rslicer_config::Value::Int(i)), i as ValueId));
        values
    }

    #[test]
    fn drops_facts_that_do_not_matter_and_shares_tables() {
        // The first printer only comes with nozzle 0.
        let places = [place(0, 0), place(1, 0), place(1, 1), place(2, 0), place(2, 1)];
        let values = values();
        let mut tables = Tables::new(&values, &places, &[]);
        let inherited = Column::Same(9);
        let first = Solution { base: None, rules: vec![(scope(&[0], &[0]), 5)], cost: 0.0 };
        tables.add(0, &Column::new(vec![5, 9, 9, 9, 9]), &inherited, &first);
        // The inherited value is right for this printer already.
        let second = Solution { base: None, rules: vec![(scope(&[0], &[]), 6)], cost: 0.0 };
        tables.add(1, &Column::new(vec![6, 9, 9, 9, 9]), &inherited, &second);
        let found = tables.finish();
        assert_eq!(found[&0].rules, [(scope(&[0], &[]), 5)]);
        assert_eq!(found[&1].rules, [(scope(&[0], &[]), 6)]);
    }

    #[test]
    fn names_groups_only_where_the_rest_does_not_mind() {
        let places = [place(0, 0), place(1, 0), place(3, 0)];
        let groups = [BTreeSet::from([0, 1, 2, 3]), BTreeSet::from([0, 1, 2])];
        let values = values();
        let mut tables = Tables::new(&values, &places, &groups);
        let solution = Solution { base: None, rules: vec![(scope(&[0, 1], &[]), 5)], cost: 0.0 };
        let wanted = Column::new(vec![5, 5, 9]);
        tables.add(0, &wanted, &Column::Same(9), &solution);
        assert_eq!(tables.finish()[&0].rules, [(scope(&[0, 1, 2], &[]), 5)]);
    }
}
