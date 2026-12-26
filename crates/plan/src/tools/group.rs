//! Which nozzle prints each filament, on printers that feed many filaments to a few nozzles.
//!
//! A filament that has a nozzle to itself is never flushed, so a good grouping saves much filament and time. The score
//! of a grouping is the time that it costs: that of flushing, and of loading and unloading filaments. The cost of a set
//! of filaments on a nozzle does not depend on the other nozzles, so it is computed once and groupings are sums of such
//! costs. With few filaments all groupings are tried; with many, moving and swapping filaments improves several first
//! guesses until nothing gets better.
//!
//! Groupings that are nearly as good as the best are kept, and the one that fits what is loaded in the printer wins.
//!
//! The reference clusters with k-medoids for as long as a clock allows, so its result depends on the machine.

use std::collections::HashMap;
use std::sync::Arc;

use rslicer_config::color::{Lab, Rgb};
use rslicer_config::enums::NozzleVolumeType;
use rslicer_print::ToolId;

use super::order::{ChangeCosts, Needs, least_waste, order};

/// Seconds to flush a mm³, from a density of 1.26 g/cm³ at 180 s per 1000 mm³, doubled for the filament it wastes.
const SECONDS_PER_MM3: f64 = 1.26 * 180.0 * 2.0 / 1000.0;
/// What it is worth, in seconds, to have at least half of the filaments on the main extruder.
const MAIN_EXTRUDER_BONUS: f64 = 10.0;
/// Colours further apart than this do not pass for each other.
const SIMILAR_COLOR: f32 = 20.0;
/// Up to this many groupings, all of them are tried.
const TRY_ALL: usize = 20_000;

/// A nozzle, of which an extruder may have several that it switches between.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Nozzle {
    /// The extruder.
    pub tool: ToolId,
    pub volume: NozzleVolumeType,
}

/// What grouping has to know about a filament of the project.
#[derive(Clone, Debug, PartialEq)]
pub struct Filament {
    pub color: Rgb,
    /// Such as `PLA`.
    pub kind: Arc<str>,
    /// The `filament_id` of its preset, which tells apart products of the same type.
    pub id: Arc<str>,
    pub is_support: bool,
    /// It prints support and nothing else.
    pub only_supports: bool,
    /// Extruders that must not print it, one bit for each.
    pub avoid_tools: u32,
    pub avoid_volumes: Vec<NozzleVolumeType>,
    /// The type of nozzle that the user wants for it.
    pub volume: Option<NozzleVolumeType>,
}

/// A filament in the printer.
#[derive(Clone, Debug, PartialEq)]
pub struct Loaded {
    pub color: Rgb,
    pub kind: Arc<str>,
    /// As in the settings: the id of Orca, not what the printer calls it.
    pub id: Arc<str>,
    pub is_support: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Extruder {
    /// What changes on this extruder's nozzles cost.
    pub costs: ChangeCosts,
    /// How many filaments can feed it.
    pub capacity: usize,
    /// It prints support better than it prints objects, as Bowden extruders do next to a direct drive.
    pub prefers_support: bool,
    /// The filaments that the printer has for it. Empty if that is unknown.
    pub loaded: Vec<Loaded>,
}

/// The seconds that a filament change takes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ChangeTime {
    pub load: f64,
    pub unload: f64,
}

#[derive(Clone, Copy)]
pub struct Grouping<'a> {
    pub layers: &'a [Needs],
    pub filaments: &'a [Filament],
    pub extruders: &'a [Extruder],
    pub nozzles: &'a [Nozzle],
    /// The main extruder.
    pub main: ToolId,
    pub time: ChangeTime,
    /// Every filament can feed every extruder, so what the printer has loaded where does not matter.
    pub has_switcher: bool,
    /// The filament in each nozzle at the start. Empty if they are clean.
    pub in_nozzles: &'a [Option<u16>],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum GroupError {
    #[error("the printer reports no filaments to match")]
    NothingLoaded,
    #[error("extruder {} has too few nozzles for its filaments", .0.0 + 1)]
    TooFewNozzles(ToolId),
}

/// For each filament, an index into the nozzles. Filaments that are not used get the main extruder's first.
pub type NozzleMap = Vec<u8>;

/// Filaments as bits, by their index among those used.
type Set = u64;

impl Grouping<'_> {
    /// The filaments that the layers need, sorted. Printers do not have more than 64.
    fn used(&self) -> Vec<u16> {
        let mut used: Vec<u16> = self.layers.iter().flat_map(|l| &l.filaments).copied().collect();
        used.sort_unstable();
        used.dedup();
        used.retain(|f| usize::from(*f) < self.filaments.len());
        used.truncate(64);
        used
    }

    fn main_nozzle(&self) -> u8 {
        self.nozzles.iter().position(|n| n.tool == self.main).unwrap_or(0) as u8
    }

    fn loaded_in(&self, nozzle: usize) -> Option<u16> {
        self.in_nozzles.get(nozzle).copied().flatten()
    }

    /// The nozzles that may print a filament. If all are forbidden, the caller has to complain, and any will do here.
    fn allowed(&self, filament: u16) -> Vec<u8> {
        let filament = &self.filaments[usize::from(filament)];
        let is_allowed = |nozzle: &Nozzle| {
            filament.avoid_tools & 1 << nozzle.tool.0 == 0
                && !filament.avoid_volumes.contains(&nozzle.volume)
                && filament.volume.is_none_or(|v| v == nozzle.volume)
        };
        let all = 0..self.nozzles.len() as u8;
        // The main extruder first: of equally good groupings, the first is taken.
        let (main, others): (Vec<u8>, Vec<u8>) =
            all.partition(|n| self.nozzles[usize::from(*n)].tool == self.main);
        let sorted = || main.iter().chain(&others).copied();
        let allowed: Vec<u8> = sorted().filter(|n| is_allowed(&self.nozzles[usize::from(*n)])).collect();
        if allowed.is_empty() { sorted().collect() } else { allowed }
    }

    /// The grouping that takes the least filament and time.
    ///
    /// Orca: FilamentGroup.cpp::FilamentGroup::calc_filament_group_for_flush and
    /// ToolOrdering.cpp::apply_master_extruder_preference
    pub fn for_flush(&self) -> NozzleMap {
        let used = self.used();
        let allowed: Vec<_> = used.iter().map(|f| self.allowed(*f)).collect();
        let candidates = Search::new(self, &used, allowed.clone()).run();
        let Some(best) = self.closest_to_loaded(&used, &candidates) else {
            return vec![self.main_nozzle(); self.filaments.len()];
        };
        let result = match self.swapped(&used, &allowed, best) {
            Some(swapped) => {
                self.closest_to_loaded(&used, &[swapped, best.clone()]).cloned().unwrap_or_default()
            }
            None => best.clone(),
        };
        self.expand(&used, &result)
    }

    fn expand(&self, used: &[u16], nozzles: &[u8]) -> NozzleMap {
        let mut map = vec![self.main_nozzle(); self.filaments.len()];
        for (filament, nozzle) in used.iter().zip(nozzles) {
            map[usize::from(*filament)] = *nozzle;
        }
        map
    }

    /// Printing on the main extruder is preferred, so with two extruders, it gets the larger group unless that costs
    /// much. (The reference swaps them at any cost.)
    fn swapped(&self, used: &[u16], allowed: &[Vec<u8>], map: &[u8]) -> Option<Vec<u8>> {
        if self.extruders.len() != 2 || self.main.index() > 1 {
            return None;
        }
        let tool = |i: usize| self.nozzles[usize::from(map[i])].tool;
        let on_main = (0..used.len()).filter(|i| tool(*i) == self.main).count();
        let on_other = used.len() - on_main;
        if on_other <= on_main {
            return None;
        }
        let is_well_placed_support = |i: usize| {
            self.extruders[tool(i).index()].prefers_support
                && self.filaments[usize::from(used[i])].only_supports
        };
        if (0..used.len()).any(is_well_placed_support) {
            return None;
        }
        let capacity = |is_main: bool| {
            self.extruders[if is_main { self.main.index() } else { 1 - self.main.index() }].capacity
        };
        let fits = on_main <= capacity(true) && on_other <= capacity(false);
        if fits && (on_other > capacity(true) || on_main > capacity(false)) {
            return None;
        }
        let on_other_tool = |i: usize| {
            let others = allowed[i].iter().copied();
            others.filter(|n| self.nozzles[usize::from(*n)].tool != tool(i)).collect::<Vec<_>>()
        };
        let swapped: Vec<_> = (0..used.len()).map(on_other_tool).collect();
        if swapped.iter().any(Vec::is_empty) {
            return None;
        }
        let swapped = Search::new(self, used, swapped).run().into_iter().next()?;
        let mut search = Search::new(self, used, Vec::new());
        let (cost, least) = (search.seconds(&swapped), search.seconds(map));
        (cost - least <= search.tolerance(least)).then_some(swapped)
    }

    /// The first of the groupings for which the printer has the best filaments loaded.
    ///
    /// Orca: FilamentGroup.cpp::select_best_group_for_ams
    fn closest_to_loaded<'m>(&self, used: &[u16], maps: &'m [Vec<u8>]) -> Option<&'m Vec<u8>> {
        const MISSING: u32 = 9999;
        if self.has_switcher || self.extruders.iter().all(|e| e.loaded.is_empty()) {
            return maps.first();
        }
        // For each filament and extruder.
        let costs: Vec<Vec<u32>> = used
            .iter()
            .map(|f| {
                let filament = &self.filaments[usize::from(*f)];
                let color = Lab::new(filament.color);
                let cost = |extruder: &Extruder| {
                    let same = extruder
                        .loaded
                        .iter()
                        .filter(|l| l.kind == filament.kind && l.is_support == filament.is_support);
                    let distances = same.map(|l| color.distance(&Lab::new(l.color)));
                    distances.filter(|d| *d <= SIMILAR_COLOR).map(|d| d as u32).min().unwrap_or(MISSING)
                };
                self.extruders.iter().map(cost).collect()
            })
            .collect();
        maps.iter().min_by_key(|map| -> u32 {
            let tools = map.iter().map(|n| self.nozzles[usize::from(*n)].tool.index());
            tools.zip(&costs).map(|(tool, costs)| costs[tool]).sum()
        })
    }

    /// The grouping that follows what the printer has loaded: every filament goes to the extruder with the most
    /// similar one.
    ///
    /// Orca: FilamentGroup.cpp::FilamentGroup::calc_filament_group_for_match, calc_filament_group_for_match_multi_nozzle
    pub fn for_match(&self) -> Result<NozzleMap, GroupError> {
        let used = self.used();
        let slots: Vec<(usize, &Loaded)> = self
            .extruders
            .iter()
            .enumerate()
            .flat_map(|(i, e)| e.loaded.iter().map(move |l| (i, l)))
            .collect();
        if slots.is_empty() {
            return Err(GroupError::NothingLoaded);
        }

        let mut count = vec![0usize; self.extruders.len()];
        let mut allowed = Vec::with_capacity(used.len());
        for f in &used {
            let filament = &self.filaments[usize::from(*f)];
            let nozzles = self.allowed(*f);
            let color = Lab::new(filament.color);
            let is_printable =
                |tool: usize| nozzles.iter().any(|n| self.nozzles[usize::from(*n)].tool.index() == tool);
            let same_support = |l: &Loaded| l.is_support == filament.is_support;
            // A slot of another type is better than none.
            let limits: [&dyn Fn(usize, &Loaded) -> bool; 3] = [
                &|tool, l| is_printable(tool) && l.kind == filament.kind && same_support(l),
                &|tool, _| is_printable(tool),
                &|_, _| true,
            ];
            let cost = |tool: usize, l: &Loaded| {
                let distance = (color.distance(&Lab::new(l.color)) * 100.0).round() as u32;
                let misplaced = filament.only_supports && !self.extruders[tool].prefers_support;
                (distance, misplaced, l.id != filament.id, count[tool])
            };
            let best = limits.iter().find_map(|limit| {
                let fitting = slots.iter().filter(|(tool, l)| limit(*tool, l));
                fitting.min_by_key(|(tool, l)| cost(*tool, l)).map(|(tool, _)| *tool)
            });
            let best = best.unwrap_or(self.main.index());
            count[best] += 1;
            let on_best: Vec<u8> = nozzles
                .iter()
                .copied()
                .filter(|n| self.nozzles[usize::from(*n)].tool.index() == best)
                .collect();
            allowed.push(if on_best.is_empty() { nozzles } else { on_best });
        }
        let best = Search { ignore_capacity: true, ..Search::new(self, &used, allowed) }.run();
        Ok(self.expand(&used, &best[0]))
    }

    /// The best nozzles when the extruder of each filament is given.
    ///
    /// Orca: FilamentGroup.cpp::calc_filament_group_for_manual_multi_nozzle
    pub fn for_tools(&self, tool: impl Fn(u16) -> ToolId) -> Result<NozzleMap, GroupError> {
        let used = self.used();
        let mut allowed = Vec::with_capacity(used.len());
        for f in &used {
            let volume = self.filaments[usize::from(*f)].volume;
            let on_tool = (0..self.nozzles.len() as u8).filter(|n| {
                let nozzle = &self.nozzles[usize::from(*n)];
                nozzle.tool == tool(*f) && volume.is_none_or(|v| v == nozzle.volume)
            });
            let on_tool: Vec<u8> = on_tool.collect();
            if on_tool.is_empty() {
                return Err(GroupError::TooFewNozzles(tool(*f)));
            }
            allowed.push(on_tool);
        }
        let best = Search { ignore_capacity: true, ..Search::new(self, &used, allowed) }.run();
        Ok(self.expand(&used, best.first().map_or(&[], |b| b)))
    }

    /// The nozzles that the user picked: filaments of the same extruder, type of nozzle and number share one.
    ///
    /// Orca: MultiNozzleUtils.cpp::LayeredNozzleGroupResult::create
    pub fn for_nozzles(
        &self,
        tool: impl Fn(u16) -> ToolId,
        number: impl Fn(u16) -> i32,
    ) -> Result<NozzleMap, GroupError> {
        let mut taken: Vec<Option<(ToolId, Option<NozzleVolumeType>, i32)>> = vec![None; self.nozzles.len()];
        let used = self.used();
        let mut map = Vec::with_capacity(used.len());
        for f in &used {
            let (tool, volume) = (tool(*f), self.filaments[usize::from(*f)].volume);
            let key = Some((tool, volume, number(*f)));
            let fits = |n: &Nozzle| n.tool == tool && volume.is_none_or(|v| v == n.volume);
            let nozzle = taken
                .iter()
                .position(|t| *t == key)
                .or_else(|| (0..taken.len()).find(|n| taken[*n].is_none() && fits(&self.nozzles[*n])))
                .ok_or(GroupError::TooFewNozzles(tool))?;
            taken[nozzle] = key;
            map.push(nozzle as u8);
        }
        Ok(self.expand(&used, &map))
    }

    /// The seconds that a grouping costs. For tests and statistics.
    pub fn seconds(&self, map: &[u8]) -> f64 {
        let used = self.used();
        let nozzles: Vec<u8> = used.iter().map(|f| map[usize::from(*f)]).collect();
        Search::new(self, &used, Vec::new()).seconds(&nozzles)
    }
}

/// How good a grouping is; less is better.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Score {
    /// Violated wishes, which outweigh any cost.
    offences: u32,
    seconds: f64,
}

impl Score {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.offences.cmp(&other.offences).then(self.seconds.total_cmp(&other.seconds))
    }
}

struct Search<'a> {
    problem: &'a Grouping<'a>,
    used: &'a [u16],
    /// The nozzles for each filament.
    allowed: Vec<Vec<u8>>,
    ignore_capacity: bool,
    /// The layers without repetitions that cost nothing, with filaments as indices into `used`.
    layers: Vec<Needs>,
    costs: Vec<ChangeCosts>,
    /// Nozzles that can stand in for each other have the number of the first of them.
    twins: Vec<u8>,
    known: HashMap<(u8, Vec<Set>), f64>,
    walks: HashMap<(u8, Set, Option<u16>), Arc<Walk>>,
    found: Vec<(Score, Vec<u8>)>,
}

/// What a nozzle does when it prints a set of filaments.
struct Walk {
    flush: f64,
    /// The first and last filament on each layer that it prints on, and the number of changes in between.
    ends: Vec<Option<(u8, u8, u8)>>,
}

impl<'a> Search<'a> {
    fn new(problem: &'a Grouping<'a>, used: &'a [u16], allowed: Vec<Vec<u8>>) -> Self {
        let place = |f: u16| used.binary_search(&f).ok().map(|i| i as u16);
        let mut layers: Vec<Needs> = Vec::new();
        for needs in problem.layers {
            let mut filaments: Vec<u16> = needs.filaments.iter().filter_map(|f| place(*f)).collect();
            if !needs.is_fixed {
                filaments.sort_unstable();
            }
            let needs = Needs { filaments, is_fixed: needs.is_fixed, before: Vec::new() };
            let repeats = needs.filaments.len() == 1 && layers.last() == Some(&needs);
            if !needs.filaments.is_empty() && !repeats {
                layers.push(needs);
            }
        }
        let costs = problem
            .extruders
            .iter()
            .map(|e| ChangeCosts::new(used.len(), |a, b| e.costs.volume(used[a], used[b])));
        let twins = (0..problem.nozzles.len()).map(|n| {
            let same = |m: usize| {
                problem.nozzles[m] == problem.nozzles[n] && problem.loaded_in(m) == problem.loaded_in(n)
            };
            (0..n).find(|m| same(*m)).unwrap_or(n) as u8
        });
        Self {
            problem,
            used,
            allowed,
            ignore_capacity: false,
            layers,
            costs: costs.collect(),
            twins: twins.collect(),
            known: HashMap::new(),
            walks: HashMap::new(),
            found: Vec::new(),
        }
    }

    /// The best groupings, the very best first.
    fn run(mut self) -> Vec<Vec<u8>> {
        if self.used.is_empty() {
            return vec![Vec::new()];
        }
        let combinations = self.allowed.iter().try_fold(1usize, |n, a| n.checked_mul(a.len()));
        // Twins make many of the combinations the same.
        let mut all = Vec::new();
        let is_small = combinations.is_some_and(|n| n <= 1 << 24)
            && self.list(&mut Vec::new(), &mut all)
            && !all.is_empty();
        if is_small {
            for map in all {
                self.try_map(map);
            }
        } else {
            self.improve_guesses();
        }

        let mut found = std::mem::take(&mut self.found);
        // Stable, so that of equally good ones the first remains first.
        found.sort_by(|a, b| a.0.cmp(&b.0));
        let tolerance = self.tolerance(found[0].0.seconds);
        let best = found[0].0;
        found.retain(|(s, _)| s.offences == best.offences && s.seconds - best.seconds <= tolerance);
        found.into_iter().map(|(_, map)| map).collect()
    }

    /// How much worse than the best a grouping may be, in seconds, to be chosen for the filaments that are loaded:
    /// about five changes.
    ///
    /// Orca: FilamentGroup.cpp::update_memoryed_groups
    fn tolerance(&self, best: f64) -> f64 {
        let count = self.used.len() as u16;
        let mut volumes: Vec<f64> = (0..count)
            .flat_map(|a| (a + 1..count).map(move |b| (a, b)))
            .map(|(a, b)| self.costs.iter().map(|c| c.volume(a, b).max(c.volume(b, a))).fold(0.0, f64::max))
            .collect();
        volumes.sort_by(f64::total_cmp);
        let median = volumes.get(volumes.len() / 2).copied().unwrap_or(0.0);
        let one_change = median * SECONDS_PER_MM3 * 1.2;
        (best * 0.01).max(one_change * 5.0).max(60.0)
    }

    /// Lists all groupings that differ, or returns `false` if there are too many.
    fn list(&self, map: &mut Vec<u8>, all: &mut Vec<Vec<u8>>) -> bool {
        let Some(allowed) = self.allowed.get(map.len()) else {
            all.push(map.clone());
            return all.len() <= TRY_ALL;
        };
        for nozzle in allowed {
            // Of several unused twins, only the first is worth trying.
            let twin = self.twins[usize::from(*nozzle)];
            let is_unused = |n: u8| !map.contains(&n);
            let mut earlier = allowed.iter().take_while(|n| *n != nozzle);
            if is_unused(*nozzle) && earlier.any(|n| self.twins[usize::from(*n)] == twin && is_unused(*n)) {
                continue;
            }
            map.push(*nozzle);
            let go_on = self.list(map, all);
            map.pop();
            if !go_on {
                return false;
            }
        }
        true
    }

    fn try_map(&mut self, map: Vec<u8>) -> Score {
        let score =
            Score { offences: self.offences(&map), seconds: self.seconds(&map) + self.lopsided(&map) };
        self.found.push((score, map));
        score
    }

    fn tool(&self, nozzle: u8) -> usize {
        self.problem.nozzles[usize::from(nozzle)].tool.index()
    }

    /// Orca: FilamentGroup.cpp::FilamentGroup::calc_group_by_enum
    fn offences(&self, map: &[u8]) -> u32 {
        let extruders = &self.problem.extruders;
        let mut count = vec![0; extruders.len()];
        let mut misplaced = 0;
        for (f, nozzle) in self.used.iter().zip(map) {
            let tool = self.tool(*nozzle);
            count[tool] += 1;
            let only_supports = self.problem.filaments[usize::from(*f)].only_supports;
            misplaced += u32::from(only_supports && !extruders[tool].prefers_support);
        }
        // Where no extruder is better for support, none is worse either.
        if extruders.iter().all(|e| !e.prefers_support) {
            misplaced = 0;
        }
        let is_full = count.iter().zip(extruders.iter()).any(|(n, e)| *n > e.capacity);
        misplaced + if is_full && !self.ignore_capacity { 1000 } else { 0 }
    }

    fn lopsided(&self, map: &[u8]) -> f64 {
        let main = self.problem.main.index();
        let on_main = map.iter().filter(|n| self.tool(**n) == main).count();
        let wanted = self.used.len().div_ceil(2);
        if self.problem.extruders.len() > 1 && on_main < wanted { MAIN_EXTRUDER_BONUS } else { 0.0 }
    }

    fn seconds(&mut self, map: &[u8]) -> f64 {
        (0..self.problem.extruders.len()).map(|tool| self.extruder_seconds(tool, map)).sum()
    }

    fn extruder_seconds(&mut self, tool: usize, map: &[u8]) -> f64 {
        let nozzles =
            (0..self.problem.nozzles.len()).filter(|n| self.problem.nozzles[*n].tool.index() == tool);
        let nozzles: Vec<usize> = nozzles.collect();
        let mut sets: Vec<Set> = nozzles
            .iter()
            .map(|n| {
                map.iter().enumerate().filter(|(_, m)| usize::from(**m) == *n).map(|(i, _)| 1 << i).sum()
            })
            .collect();
        // Twins are exchangeable, so their sets are sorted to be recognized.
        for i in 0..nozzles.len() {
            for j in i + 1..nozzles.len() {
                if self.twins[nozzles[i]] == self.twins[nozzles[j]] && sets[j] > sets[i] {
                    sets.swap(i, j);
                }
            }
        }
        let key = (tool as u8, sets);
        if let Some(seconds) = self.known.get(&key) {
            return *seconds;
        }

        let time = self.problem.time;
        let place = |f: Option<u16>| f.and_then(|f| self.used.binary_search(&f).ok()).map(|f| f as u16);
        let used: Vec<(Set, Option<u16>)> = key
            .1
            .iter()
            .zip(&nozzles)
            .filter(|(set, _)| **set != 0)
            .map(|(set, n)| (*set, place(self.problem.loaded_in(*n))))
            .collect();
        let seconds = match used[..] {
            [] => 0.0,
            [(set, loaded)] => {
                let waste = least_waste(&self.project(set), &self.costs[tool], loaded);
                let changes = f64::from(waste.changes);
                let first = if loaded.is_none() { time.load } else { 0.0 };
                waste.mm3() * SECONDS_PER_MM3 + changes * (time.load + time.unload) + first
            }
            _ => {
                let walks: Vec<_> = used.iter().map(|(set, loaded)| self.walk(tool, *set, *loaded)).collect();
                let flush: f64 = walks.iter().map(|w| w.flush).sum();
                let changes = f64::from(feed_changes(&walks, self.layers.len()));
                flush * SECONDS_PER_MM3 + changes * (time.load + time.unload) + time.load
            }
        };
        self.known.insert(key, seconds);
        seconds
    }

    /// The layers with only the filaments of a set.
    fn project(&self, set: Set) -> Vec<Needs> {
        let mut layers: Vec<Needs> = Vec::with_capacity(self.layers.len());
        for needs in &self.layers {
            let filaments: Vec<u16> = needs.filaments.iter().copied().filter(|f| set & 1 << f != 0).collect();
            layers.push(Needs { filaments, is_fixed: needs.is_fixed, before: Vec::new() });
        }
        layers
    }

    fn walk(&mut self, tool: usize, set: Set, loaded: Option<u16>) -> Arc<Walk> {
        if let Some(walk) = self.walks.get(&(tool as u8, set, loaded)) {
            return walk.clone();
        }
        let sequences = order(&self.project(set), &self.costs[tool], loaded);
        let flush = self.costs[tool].along(loaded, sequences.iter().flatten().copied()).mm3();
        let ends = |s: &Vec<u16>| Some((*s.first()? as u8, *s.last()? as u8, (s.len() - 1) as u8));
        let walk = Arc::new(Walk { flush, ends: sequences.iter().map(ends).collect() });
        self.walks.insert((tool as u8, set, loaded), walk.clone());
        walk
    }

    /// For many filaments: starts from several guesses and improves each by moving filaments and swapping pairs, then
    /// shakes the best one up to see whether it settles on something better.
    fn improve_guesses(&mut self) {
        const SHAKES: usize = 12;
        let count = self.used.len();
        let guess = |pick: &dyn Fn(usize, usize) -> usize| -> Vec<u8> {
            self.allowed.iter().enumerate().map(|(i, a)| a[pick(i, a.len())]).collect()
        };
        let guesses = [
            guess(&|_, _| 0),
            guess(&|_, choices| choices - 1),
            guess(&|i, choices| i % choices),
            guess(&|i, choices| i * choices / count),
        ];
        let mut best = guesses.into_iter().map(|g| self.improve(g)).min_by(|a, b| a.0.cmp(&b.0));

        // Xorshift with a fixed seed, so that slicing twice gives the same.
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut random = |below: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 32) as usize % below
        };
        for _ in 0..SHAKES {
            let Some((score, map)) = &best else { break };
            let mut shaken = map.clone();
            for _ in 0..count.div_ceil(4) {
                let i = random(count);
                shaken[i] = self.allowed[i][random(self.allowed[i].len())];
            }
            let other = {
                let score = *score;
                Some(self.improve(shaken)).filter(|o| o.0.cmp(&score).is_lt())
            };
            best = other.or(best);
        }
    }

    /// Changes a grouping as long as that makes it better.
    fn improve(&mut self, mut map: Vec<u8>) -> (Score, Vec<u8>) {
        let count = self.used.len();
        let mut score = self.try_map(map.clone());
        loop {
            let before = score;
            for i in 0..count {
                for choice in 0..self.allowed[i].len() {
                    let nozzle = self.allowed[i][choice];
                    if nozzle != map[i] {
                        let old = std::mem::replace(&mut map[i], nozzle);
                        let other = self.try_map(map.clone());
                        if other.cmp(&score).is_lt() { score = other } else { map[i] = old }
                    }
                }
                for j in i + 1..count {
                    let fits = self.allowed[i].contains(&map[j]) && self.allowed[j].contains(&map[i]);
                    if map[i] != map[j] && fits {
                        map.swap(i, j);
                        let other = self.try_map(map.clone());
                        if other.cmp(&score).is_lt() { score = other } else { map.swap(i, j) }
                    }
                }
            }
            if score.cmp(&before).is_ge() {
                break;
            }
        }
        // Only the good ones matter from here on.
        self.found.sort_by(|a, b| a.0.cmp(&b.0));
        self.found.truncate(TRY_ALL);
        (score, map)
    }
}

/// How often an extruder with several nozzles gets another filament. It goes on with the nozzle of the layer before if
/// that is needed, and then takes the others in turn, as [`interleave`](super::interleave) has them.
fn feed_changes(walks: &[Arc<Walk>], layers: usize) -> u32 {
    let mut changes = 0;
    let mut current: Option<(usize, u8)> = None;
    for layer in 0..layers {
        let start = current.map_or(0, |(nozzle, _)| nozzle);
        for i in 0..walks.len() {
            let nozzle = (start + i) % walks.len();
            let Some((first, last, inner)) = walks[nozzle].ends[layer] else { continue };
            changes += u32::from(inner) + u32::from(current.is_some_and(|(_, f)| f != first));
            current = Some((nozzle, last));
        }
    }
    changes
}

#[cfg(test)]
mod tests;
