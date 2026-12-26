//! Scores one print against another along the rows of the table in docs/PARITY.md.

use std::collections::BTreeMap;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::gcode::{Extrusion, Layer, PURGE, Point, Print, State};
use crate::raster::{Bitmap, Bounds, RESOLUTION};
use crate::{bridges, cooling, holding};

/// How many of the worst places each row lists.
const WORST: usize = 5;

/// A feature that only one side has on a layer counts from this volume in mm³. Less is a speck of a line, about 1 mm
/// long, that rounding makes or drops.
const SPECK: f64 = 0.1;

pub const SPARSE: &str = "Sparse infill";
/// Within this distance of what surrounds it, in mm, the ends of sparse infill are joined. Which neighbours get joined is
/// often a tie, and the reference's own function decides otherwise when its lines come in another order.
const JOINS: f64 = 0.6;
/// How much sparse volumes may differ on a layer whose joins are not compared.
const JOINED_VOLUME: f64 = 0.04;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    /// Shown for information; no target.
    Info,
    Pass,
    /// Outside the target, but allowed to differ (ties, better solutions).
    Warn,
    Fail,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Row {
    pub name: String,
    pub value: String,
    pub target: String,
    pub status: Status,
    /// Where the biggest differences are.
    pub worst: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Report {
    pub rows: Vec<Row>,
    /// Index of the layer with the least overlap.
    pub worst_layer: usize,
}

impl Report {
    pub fn status(&self) -> Status {
        self.rows.iter().map(|r| r.status).max().unwrap_or(Status::Fail)
    }

    /// Turns failures of the named rows into warnings.
    pub fn excuse(&mut self, names: &[String]) {
        for row in self.rows.iter_mut().filter(|r| r.status == Status::Fail && names.contains(&r.name)) {
            row.status = Status::Warn;
        }
    }

    pub fn row(&self, name: &str) -> Option<&Row> {
        self.rows.iter().find(|r| r.name == name)
    }
}

pub fn row(name: &str, value: String, target: &str, status: Status, worst: Vec<String>) -> Row {
    Row { name: name.into(), value, target: target.into(), status, worst }
}

pub fn check(ok: bool) -> Status {
    if ok { Status::Pass } else { Status::Fail }
}

/// Sorts descending by severity and keeps the first few descriptions.
pub fn worst(mut items: Vec<(f64, String)>) -> Vec<String> {
    items.sort_by(|a, b| b.0.total_cmp(&a.0));
    items.into_iter().take(WORST).map(|(_, text)| text).collect()
}

/// What one feature does on one layer.
#[derive(Default)]
struct Group<'a> {
    moves: Vec<&'a Extrusion>,
    volume: f64,
    length: f64,
    width: f64,
    height: f64,
}

fn group<'a>(print: &'a Print, layer: &'a Layer) -> BTreeMap<&'a str, Group<'a>> {
    let mut groups: BTreeMap<&str, Group> = BTreeMap::new();
    for e in &layer.extrusions {
        let g = groups.entry(print.feature(e.feature)).or_default();
        let length = e.length();
        g.moves.push(e);
        g.volume += e.volume;
        g.length += length;
        g.width += e.width * length;
        g.height += e.height * length;
    }
    for g in groups.values_mut().filter(|g| g.length > 0.0) {
        g.width /= g.length;
        g.height /= g.length;
    }
    if layer.purge_volume > 0.0 {
        groups
            .insert(PURGE, Group { volume: layer.purge_volume, width: 1.0, height: 1.0, ..Group::default() });
    }
    groups
}

/// Pairs layers by index when the counts agree, otherwise by height.
pub fn pair_layers(a: &Print, b: &Print) -> Vec<(usize, usize)> {
    if a.layers.len() == b.layers.len() {
        return (0..a.layers.len()).map(|i| (i, i)).collect();
    }
    let (mut i, mut j, mut pairs) = (0, 0, Vec::new());
    while i < a.layers.len() && j < b.layers.len() {
        let dz = a.layers[i].z - b.layers[j].z;
        if dz.abs() < 0.02 {
            pairs.push((i, j));
            i += 1;
            j += 1;
        } else if dz < 0.0 {
            i += 1;
        } else {
            j += 1;
        }
    }
    pairs
}

const SPEED: &str = "Speed";
/// State values compared as length-weighted distributions: name, getter, absolute scale (0 = relative), tolerance.
type Quantity = (&'static str, fn(&State) -> f64, f64, f64);
const QUANTITIES: [Quantity; 5] = [
    (SPEED, |s| s.speed, 0.0, 0.02),
    ("Acceleration", |s| s.accel, 0.0, 0.01),
    ("Jerk", |s| s.jerk, 0.0, 0.01),
    ("Fan", |s| s.fan, 255.0, 0.01),
    ("Nozzle temperature", |s| s.nozzle_temp, 0.0, 0.002),
];

#[derive(Default)]
struct Spread {
    weight: f64,
    sum: f64,
    places: Vec<(f64, String)>,
}

impl Spread {
    fn add(&mut self, weight: f64, difference: f64, describe: impl FnOnce() -> String) {
        self.weight += weight;
        self.sum += weight * difference;
        if difference > 1e-3 {
            self.places.push((difference * weight, describe()));
        }
    }

    fn merge(&mut self, other: Spread) {
        self.weight += other.weight;
        self.sum += other.sum;
        self.places.extend(other.places);
    }

    fn mean(&self) -> f64 {
        if self.weight > 0.0 { self.sum / self.weight } else { 0.0 }
    }
}

#[derive(Default)]
struct LayerScore {
    feature_mismatch: Vec<(f64, String)>,
    /// Features that only one side has, but no more than a [`SPECK`].
    specks: usize,
    groups: usize,
    bad_volume: Vec<(f64, String)>,
    volume: f64,
    bad_volume_sum: f64,
    matched: u64,
    pixels: u64,
    feature_matched: u64,
    feature_pixels: u64,
    feature_places: Vec<(f64, String)>,
    /// The joins of sparse infill are left out of the coverage.
    without_joins: bool,
    directions: Spread,
    quantities: [Spread; QUANTITIES.len()],
    travel_speed: Spread,
    command_difference: usize,
    command_places: Vec<(f64, String)>,
    seams: usize,
    seams_matched: usize,
    /// Reference, then candidate.
    retractions: [(usize, f64); 2],
    travel: [f64; 2],
}

impl LayerScore {
    /// Takes the pixels that match and all of them, for one feature.
    fn cover_feature(&mut self, (matched, pixels): (u64, u64), place: impl Fn() -> String) {
        self.feature_matched += matched;
        self.feature_pixels += pixels;
        if pixels > 0 && (matched as f64) < 0.97 * pixels as f64 {
            let share = matched as f64 / pixels as f64 * 100.0;
            self.feature_places.push(((pixels - matched) as f64, format!("{}: {share:.1}%", place())));
        }
    }
}

/// The reference ends a vase with a layer of its own that does not rise: the last ring once more, with less and less
/// plastic. rslicer prints the same ring as part of the last layer. Returns the print with the two layers as one.
fn with_closing_ring_joined(print: &Print) -> Option<Print> {
    const NEAR: f64 = 0.01;
    let [.., below, ring] = &print.layers[..] else { return None };
    let is_near = |a: Point, b: Point| a.distance(b) < NEAR;
    let retraces =
        |e: &Extrusion| below.extrusions.iter().any(|b| is_near(b.from, e.from) && is_near(b.to, e.to));
    let length = |layer: &Layer| layer.extrusions.iter().map(Extrusion::length).sum::<f64>();
    let is_ring = (ring.z - below.z).abs() < 1e-6
        && ring.extrusions.iter().all(retraces)
        // The last piece gets no plastic at all.
        && length(ring) > 0.9 * length(below)
        && length(ring) < length(below) + NEAR;
    if !is_ring {
        return None;
    }
    let mut print = print.clone();
    let ring = print.layers.pop()?;
    let last = print.layers.last_mut()?;
    last.extrusions.extend(ring.extrusions);
    last.travels.extend(ring.travels);
    last.retractions.extend(ring.retractions);
    last.commands.extend(ring.commands);
    last.purge_volume += ring.purge_volume;
    last.time += ring.time;
    Some(print)
}

pub fn compare(reference: &Print, candidate: &Print) -> Report {
    let joined = with_closing_ring_joined(reference);
    let reference = joined.as_ref().unwrap_or(reference);
    let pairs = pair_layers(reference, candidate);
    let is_lightning =
        |p: &Print| p.config.get("sparse_infill_pattern").is_some_and(|v| v.contains("lightning"));
    let rules = Rules {
        joins_may_differ: !is_lightning(reference) && !is_lightning(candidate),
        organic: holding::is_organic(reference),
        speeds_may_differ: false,
        bridge_turned: false,
    };
    let [their_spans, our_spans] = [reference, candidate].map(bridges::measure);
    let turned = bridges::affected_by_turns(reference, candidate, &pairs, &their_spans, &our_spans);
    let [their_cooling, our_cooling] = [reference, candidate].map(cooling::measure);
    let is_rushed = |i: usize, j: usize| their_cooling[i].is_shorter_than(&our_cooling[j]);
    let mut scores: Vec<LayerScore> = pairs
        .par_iter()
        .zip(&turned)
        .map(|(&(i, j), &bridge_turned)| {
            let rules = Rules { speeds_may_differ: is_rushed(i, j), bridge_turned, ..rules };
            compare_layer(i, reference, &reference.layers[i], candidate, &candidate.layers[j], rules)
        })
        .collect();
    let rushed = pairs.iter().filter(|&&(i, j)| is_rushed(i, j)).count();
    let mut rows = vec![layer_row(reference, candidate, &pairs)];

    let groups: usize = scores.iter().map(|s| s.groups).sum();
    let mismatched: Vec<_> =
        scores.iter_mut().flat_map(|s| std::mem::take(&mut s.feature_mismatch)).collect();
    let specks: usize = scores.iter().map(|s| s.specks).sum();
    let turned = turned.iter().filter(|t| **t).count();
    let turned = match turned {
        0 => String::new(),
        n => format!(", infill of {n} layers left out for a turned bridge"),
    };
    rows.push(row(
        "Feature sets",
        format!("{} of {groups} missing or extra, {specks} specks ignored{turned}", mismatched.len()),
        "0",
        check(mismatched.is_empty()),
        worst(mismatched),
    ));

    let bad: Vec<_> = scores.iter_mut().flat_map(|s| std::mem::take(&mut s.bad_volume)).collect();
    let share = scores.iter().map(|s| s.bad_volume_sum).sum::<f64>()
        / scores.iter().map(|s| s.volume).sum::<f64>().max(1e-9);
    rows.push(row(
        "Volume",
        format!("{} of {groups} off, holding {:.2}% of plastic{turned}", bad.len(), share * 100.0),
        "≤ 1% of plastic in layer features off by > 1%",
        check(share <= 0.01),
        worst(bad),
    ));

    let overlap = |s: &LayerScore| if s.pixels == 0 { 1.0 } else { s.matched as f64 / s.pixels as f64 };
    let total = |f: fn(&LayerScore) -> u64| scores.iter().map(f).sum::<u64>().max(1) as f64;
    let mean = total(|s| s.matched) / total(|s| s.pixels);
    let below = scores.iter().filter(|s| overlap(s) < 0.99).count();
    let least = (0..scores.len()).min_by(|&a, &b| overlap(&scores[a]).total_cmp(&overlap(&scores[b])));
    let places = scores
        .iter()
        .zip(&pairs)
        .filter(|(s, _)| overlap(s) < 0.99)
        .map(|(s, &(i, _))| (1.0 - overlap(s), format!("layer {i}: {:.2}%", overlap(s) * 100.0)))
        .collect();
    let without_joins = scores.iter().filter(|s| s.without_joins).count();
    let note = if without_joins > 0 {
        format!(", {without_joins} without the joins of sparse infill")
    } else {
        String::new()
    };
    rows.push(row(
        "Coverage",
        format!("{:.2}%, {below} of {} layers under 99%{note}{turned}", mean * 100.0, scores.len()),
        "≥ 99% per layer, in ≥ 99% of layers",
        check(!scores.is_empty() && below as f64 <= scores.len() as f64 * 0.01),
        worst(places),
    ));

    let placed = total(|s| s.feature_matched) / total(|s| s.feature_pixels);
    rows.push(row(
        "Coverage by feature",
        format!("{:.2}%", placed * 100.0),
        "≥ 97%",
        check(placed >= 0.97),
        worst(scores.iter_mut().flat_map(|s| std::mem::take(&mut s.feature_places)).collect()),
    ));

    if rules.organic {
        rows.push(holding::row(reference, candidate));
    }

    let mut directions = Spread::default();
    let mut quantities: [Spread; QUANTITIES.len()] = Default::default();
    let mut travel_speed = Spread::default();
    for score in &mut scores {
        directions.merge(std::mem::take(&mut score.directions));
        travel_speed.merge(std::mem::take(&mut score.travel_speed));
        for (sum, part) in quantities.iter_mut().zip(std::mem::take(&mut score.quantities)) {
            sum.merge(part);
        }
    }
    rows.extend(bridges::span_row(&their_spans, &our_spans, &pairs));
    rows.push(row(
        "Line directions",
        format!("{:.2}% alike{turned}", (1.0 - directions.mean()) * 100.0),
        "≥ 95%",
        check(directions.mean() <= 0.05),
        worst(directions.places),
    ));
    for ((name, _, _, tolerance), spread) in QUANTITIES.iter().zip(quantities) {
        let difference = spread.mean();
        let note = match *name {
            SPEED if rushed > 0 => format!(", without {rushed} layers that the reference cools too briefly"),
            _ => String::new(),
        };
        rows.push(row(
            name,
            format!("{:.2}% off{note}", difference * 100.0),
            &format!("≤ {}%", tolerance * 100.0),
            check(difference <= *tolerance),
            worst(spread.places),
        ));
    }
    rows.push(cooling::time_row(&our_cooling));
    rows.push(row(
        "Travel speed",
        format!("{:.2}% off", travel_speed.mean() * 100.0),
        "≤ 2%",
        check(travel_speed.mean() <= 0.02),
        worst(travel_speed.places),
    ));

    let sum = |side: usize| {
        scores.iter().fold((0, 0.0, 0.0), |(n, mm, travel), s| {
            (n + s.retractions[side].0, mm + s.retractions[side].1, travel + s.travel[side])
        })
    };
    let (ref_count, ref_mm, ref_travel) = sum(0);
    let (count, mm, travel) = sum(1);
    let average = |mm: f64, n: usize| if n == 0 { 0.0 } else { mm / n as f64 };
    let same_length =
        (average(mm, count) - average(ref_mm, ref_count)).abs() <= 0.02 * average(ref_mm, ref_count) + 0.005;
    rows.push(row(
        "Retractions",
        format!(
            "{count} vs {ref_count}, {:.3} vs {:.3} mm each",
            average(mm, count),
            average(ref_mm, ref_count)
        ),
        "same length; count not over by > 5%",
        if !same_length || (count == 0) != (ref_count == 0) {
            Status::Fail
        } else if count as f64 > ref_count as f64 * 1.05 + 2.0 {
            Status::Warn
        } else {
            Status::Pass
        },
        vec![],
    ));
    rows.push(row(
        "Travel distance",
        format!("{travel:.0} vs {ref_travel:.0} mm ({:+.1}%)", percent(travel, ref_travel)),
        "not over by > 5%",
        if travel > ref_travel * 1.05 + 10.0 { Status::Warn } else { Status::Pass },
        vec![],
    ));

    let (seams, matched): (usize, usize) =
        scores.iter().fold((0, 0), |(n, m), s| (n + s.seams, m + s.seams_matched));
    let share = if seams == 0 { 1.0 } else { matched as f64 / seams as f64 };
    rows.push(row(
        "Seams",
        format!("{:.1}% of {seams} within 1 mm", share * 100.0),
        "≥ 90%",
        if share >= 0.9 { Status::Pass } else { Status::Warn },
        vec![],
    ));

    let [theirs, ours] = [reference, candidate]
        .map(|p| if rules.organic { p.volume - holding::support_volume(p) } else { p.volume });
    let show = if rules.organic {
        |v: f64| format!("{:.2} cm³ without support", v / 1000.0)
    } else {
        |v: f64| format!("{:.2} cm³", v / 1000.0)
    };
    rows.push(total_row("Filament", theirs, ours, 0.005, show));
    rows.push(match (reference.time, candidate.time) {
        (Some(a), Some(b)) => total_row("Time", a, b, 0.02, |v| format!("{v:.0} s")),
        (a, b) => {
            row("Time", format!("{b:?} vs {a:?}"), "within 2%", check(a.is_none() && b.is_none()), vec![])
        }
    });

    rows.push(code_row("Start G-code", &reference.start_gcode, &candidate.start_gcode));
    rows.push(code_row("End G-code", &reference.end_gcode, &candidate.end_gcode));
    let differences: usize = scores.iter().map(|s| s.command_difference).sum();
    rows.push(row(
        "Layer commands",
        format!("{differences} missing or extra"),
        "0",
        check(differences == 0),
        worst(scores.iter_mut().flat_map(|s| std::mem::take(&mut s.command_places)).collect()),
    ));
    rows.push(config_row(reference, candidate));
    rows.push(row(
        "G-code lines",
        format!(
            "{} vs {} ({:+.1}%)",
            candidate.lines,
            reference.lines,
            percent(candidate.lines as f64, reference.lines as f64)
        ),
        "",
        Status::Info,
        vec![],
    ));
    Report { rows, worst_layer: least.map_or(0, |k| pairs[k].0) }
}

fn percent(value: f64, reference: f64) -> f64 {
    if reference == 0.0 { 0.0 } else { (value / reference - 1.0) * 100.0 }
}

fn total_row(name: &str, reference: f64, value: f64, tolerance: f64, show: fn(f64) -> String) -> Row {
    row(
        name,
        format!("{} vs {} ({:+.2}%)", show(value), show(reference), percent(value, reference)),
        &format!("within {}%", tolerance * 100.0),
        check((value - reference).abs() <= tolerance * reference),
        vec![],
    )
}

fn layer_row(a: &Print, b: &Print, pairs: &[(usize, usize)]) -> Row {
    let moved: Vec<_> = pairs
        .iter()
        .filter_map(|&(i, j)| {
            let (p, q) = (&a.layers[i], &b.layers[j]);
            let off = (p.z - q.z).abs().max((p.height - q.height).abs());
            (off > 0.0015)
                .then(|| (off, format!("layer {i}: z {} h {} vs z {} h {}", q.z, q.height, p.z, p.height)))
        })
        .collect();
    row(
        "Layers",
        format!("{} vs {}, {} at another height", b.layers.len(), a.layers.len(), moved.len()),
        "same count and heights",
        check(a.layers.len() == b.layers.len() && moved.is_empty() && !a.layers.is_empty()),
        worst(moved),
    )
}

/// What is compared in another way.
#[derive(Clone, Copy)]
struct Rules {
    joins_may_differ: bool,
    /// Branches may be elsewhere, so the row about support judges its volume and place.
    organic: bool,
    /// The reference gives the layer less time to cool than it needs.
    speeds_may_differ: bool,
    /// A bridge over infill runs another way here or just below, which moves its ends and what lies above.
    bridge_turned: bool,
}

/// Coverage of a layer without the joins of sparse infill, for all features and for sparse infill, each as matched and
/// all pixels. `rest` is what else each side prints.
fn coverage_without_joins(sparse: &[Bitmap; 2], rest: &[Bitmap; 2]) -> [(u64, u64); 2] {
    let zone = rest[0].grown((JOINS / RESOLUTION).round() as usize);
    let compare = |whole: [&Bitmap; 2], counted: [&Bitmap; 2]| {
        let matched = counted[0].matched(whole[1]) + counted[1].matched(whole[0]);
        (matched, counted[0].count() + counted[1].count())
    };
    let inner = sparse.each_ref().map(|s| {
        let mut inner = s.clone();
        inner.remove(&zone);
        inner
    });
    let with_rest = |s: &[Bitmap; 2]| {
        let mut both = s.clone();
        both.iter_mut().zip(rest).for_each(|(b, r)| b.merge(r));
        both
    };
    let (all, counted) = (with_rest(sparse), with_rest(&inner));
    [compare(all.each_ref(), counted.each_ref()), compare(sparse.each_ref(), inner.each_ref())]
}

fn compare_layer(index: usize, a: &Print, la: &Layer, b: &Print, lb: &Layer, rules: Rules) -> LayerScore {
    let mut score = LayerScore::default();
    let (ga, gb) = (group(a, la), group(b, lb));
    let empty = Group::default();
    let bounds = Bounds::of(la.extrusions.iter().chain(&lb.extrusions));
    let mut bitmaps = bounds.map(|b| std::array::from_fn::<_, 4, _>(|_| Bitmap::new(b, RESOLUTION)));

    let mut names: Vec<&str> = ga.keys().chain(gb.keys()).copied().collect();
    names.sort_unstable();
    names.dedup();
    // For each side, and whether its joins may be others.
    let mut sparse: Option<([Bitmap; 2], bool)> = None;
    for name in names {
        let by_quality = rules.organic && holding::is_support(name);
        let (x, y) = (ga.get(name).unwrap_or(&empty), gb.get(name).unwrap_or(&empty));
        let place = || format!("layer {index} {name}");
        let is_left_out = rules.bridge_turned && bridges::MOVED_BY_TURNS.contains(&name);
        score.groups += 1;
        let one_width =
            if x.length > 0.0 { x.width * x.width * x.height } else { y.width * y.width * y.height };
        let off = (x.volume - y.volume).abs();
        let volume = x.volume.max(y.volume);
        score.volume += volume;
        let off = if by_quality || is_left_out { 0.0 } else { off };
        let one_sided = (x.volume == 0.0) != (y.volume == 0.0);
        let paths = |g: &Group| g.moves.iter().filter(|e| e.starts_path).count();
        let joins_may_differ = rules.joins_may_differ
            && name == SPARSE
            && off <= JOINED_VOLUME * x.volume
            && paths(y) <= paths(x);
        if one_sided && volume < SPECK {
            score.specks += 1;
        } else if one_sided || !joins_may_differ && off > (0.01 * x.volume).max(one_width) {
            if one_sided && !is_left_out {
                let what = if x.volume == 0.0 { "extra" } else { "missing" };
                score.feature_mismatch.push((volume, format!("{}: {what}, {volume:.2} mm³", place())));
            }
            if !is_left_out {
                score.bad_volume_sum += volume;
                let change = percent(y.volume, x.volume);
                let change = format!("{}: {:.2} vs {:.2} mm³ ({change:+.1}%)", place(), y.volume, x.volume);
                score.bad_volume.push((off, change));
            }
        }

        if let Some([all_a, all_b, fa, fb]) = bitmaps.as_mut().filter(|_| !by_quality && !is_left_out) {
            fa.clear();
            fb.clear();
            x.moves.iter().for_each(|e| fa.draw(e));
            y.moves.iter().for_each(|e| fb.draw(e));
            if name == SPARSE {
                sparse = Some(([fa.clone(), fb.clone()], joins_may_differ));
            } else {
                all_a.merge(fa);
                all_b.merge(fb);
                score.cover_feature(fa.overlap(fb), place);
            }
        }

        if !is_left_out && (x.length > 0.0 || y.length > 0.0) {
            let (difference, weight) = direction_difference(&x.moves, &y.moves);
            score
                .directions
                .add(weight, difference, || format!("{}: {:.0}% alike", place(), (1.0 - difference) * 100.0));
        }
        if x.length > 0.0 && y.length > 0.0 {
            for ((quantity, get, scale, _), spread) in QUANTITIES.iter().zip(&mut score.quantities) {
                if rules.speeds_may_differ && *quantity == SPEED {
                    continue;
                }
                let samples =
                    |g: &Group| g.moves.iter().map(|e| (get(&e.state), e.length())).collect::<Vec<_>>();
                let (difference, ma, mb) = distribution_difference(samples(x), samples(y), *scale);
                spread.add(x.length, difference, || format!("{}: mean {mb:.1} vs {ma:.1}", place()));
            }
        }
    }
    if let Some([all_a, all_b, ..]) = &mut bitmaps {
        let rest = sparse.is_some().then(|| [all_a.clone(), all_b.clone()]);
        if let Some(([a, b], _)) = &sparse {
            all_a.merge(a);
            all_b.merge(b);
        }
        let mut all = all_a.overlap(all_b);
        if let (Some((sparse, may_differ)), Some(rest)) = (&sparse, &rest) {
            let mut own = sparse[0].overlap(&sparse[1]);
            let is_off = |(matched, pixels): (u64, u64)| (matched as f64) < 0.99 * pixels as f64;
            if *may_differ && (is_off(all) || is_off(own)) {
                [all, own] = coverage_without_joins(sparse, rest);
                score.without_joins = true;
            }
            score.cover_feature(own, || format!("layer {index} {SPARSE}"));
        }
        (score.matched, score.pixels) = all;
    }

    let travels =
        |l: &Layer| l.travels.iter().map(|t| (t.state.speed, t.from.distance(t.to))).collect::<Vec<_>>();
    if !la.travels.is_empty() && !lb.travels.is_empty() {
        let (difference, ma, mb) = distribution_difference(travels(la), travels(lb), 0.0);
        score.travel_speed.add(1.0, difference, || format!("layer {index}: mean {mb:.1} vs {ma:.1}"));
    }
    for (side, layer) in [la, lb].into_iter().enumerate() {
        score.retractions[side] = (layer.retractions.len(), layer.retractions.iter().sum());
        score.travel[side] = layer.travels.iter().map(|t| t.from.distance(t.to)).sum();
    }

    for (commands, what) in unmatched(&la.commands, &lb.commands).into_iter().zip(["missing", "extra"]) {
        score.command_difference += commands.len();
        let mut counts: BTreeMap<&str, u32> = BTreeMap::new();
        commands.into_iter().for_each(|command| *counts.entry(command).or_default() += 1);
        for (command, count) in counts {
            score
                .command_places
                .push((f64::from(count), format!("layer {index}: {what} {count}× {command}")));
        }
    }

    let seams = |print: &Print, layer: &Layer| -> Vec<Point> {
        let outer = |e: &&Extrusion| e.starts_path && print.feature(e.feature) == "Outer wall";
        layer.extrusions.iter().filter(outer).map(|e| e.from).collect()
    };
    let (sa, sb) = (seams(a, la), seams(b, lb));
    score.seams = sa.len();
    score.seams_matched = sa.iter().filter(|p| sb.iter().any(|q| p.distance(*q) <= 1.0)).count();
    score
}

/// How differently two sets of moves are oriented, counting missing length as different, and their mean length.
pub fn direction_difference(a: &[&Extrusion], b: &[&Extrusion]) -> (f64, f64) {
    const BINS: usize = 12;
    let histogram = |moves: &[&Extrusion]| {
        let mut bins = [0.0; BINS];
        for e in moves {
            let angle = (e.to.y - e.from.y).atan2(e.to.x - e.from.x);
            let position = (angle / std::f64::consts::PI * BINS as f64).rem_euclid(BINS as f64);
            // Share between neighbouring bins, so an angle on a boundary does not flip.
            let (low, part) = (position.floor() as usize % BINS, position.fract());
            bins[low] += e.length() * (1.0 - part);
            bins[(low + 1) % BINS] += e.length() * part;
        }
        bins
    };
    let (ha, hb) = (histogram(a), histogram(b));
    let common: f64 = ha.iter().zip(&hb).map(|(x, y)| x.min(*y)).sum();
    let (la, lb): (f64, f64) = (ha.iter().sum(), hb.iter().sum());
    let largest = la.max(lb);
    if largest == 0.0 { (0.0, 0.0) } else { (1.0 - common / largest, (la + lb) / 2.0) }
}

/// Earth mover's distance between two weighted samples relative to the first one's mean (or `scale`), and both means.
fn distribution_difference(mut a: Vec<(f64, f64)>, mut b: Vec<(f64, f64)>, scale: f64) -> (f64, f64, f64) {
    let total = |s: &[(f64, f64)]| s.iter().map(|(_, w)| w).sum::<f64>().max(1e-12);
    let mean = |s: &[(f64, f64)]| s.iter().map(|(v, w)| v * w).sum::<f64>() / total(s);
    let (ta, tb, ma, mb) = (total(&a), total(&b), mean(&a), mean(&b));
    a.sort_by(|x, y| x.0.total_cmp(&y.0));
    b.sort_by(|x, y| x.0.total_cmp(&y.0));
    let (mut i, mut j, mut ca, mut cb, mut distance) = (0, 0, 0.0, 0.0, 0.0);
    let mut previous = f64::NAN;
    while i < a.len() || j < b.len() {
        let next = a.get(i).map_or(f64::INFINITY, |s| s.0).min(b.get(j).map_or(f64::INFINITY, |s| s.0));
        if previous.is_finite() {
            distance += (next - previous) * f64::abs(ca / ta - cb / tb);
        }
        while i < a.len() && a[i].0 <= next {
            ca += a[i].1;
            i += 1;
        }
        while j < b.len() && b[j].0 <= next {
            cb += b[j].1;
            j += 1;
        }
        previous = next;
    }
    let scale = if scale > 0.0 { scale } else { ma.abs() };
    let relative = if distance < 1e-9 {
        0.0
    } else if scale > 0.0 {
        distance / scale
    } else {
        1.0
    };
    (relative.min(1.0), ma, mb)
}

/// How much numbers in commands may differ, if at least one of them has a fraction. Whole numbers are temperatures, tools,
/// fan speeds and the like, and have to be the same.
const NUMBER_TOLERANCE: f64 = 0.05;

/// A piece of a command.
#[derive(Debug, PartialEq)]
enum Piece<'a> {
    Text(&'a str),
    Number { value: f64, is_whole: bool },
}

/// Splits a word where numbers begin and end, as in `POLYGON=[[1.5,2],[3,4]]`.
fn pieces(word: &str) -> Vec<Piece<'_>> {
    let bytes = word.as_bytes();
    let digit = |i: usize| bytes.get(i).is_some_and(u8::is_ascii_digit);
    let digits = |mut i: usize| {
        while digit(i) {
            i += 1;
        }
        i
    };
    let (mut out, mut text, mut i) = (Vec::new(), 0, 0);
    while i < bytes.len() {
        let start = i + usize::from(bytes[i] == b'-');
        let has_point = |i: usize| bytes.get(i) == Some(&b'.') && digit(i + 1);
        if !digit(start) && !has_point(start) {
            i += 1;
            continue;
        }
        let mut end = digits(start);
        let mut is_whole = true;
        if has_point(end) {
            (end, is_whole) = (digits(end + 1), false);
        }
        // As in 4.5e-07, which is how the reference writes some zeros.
        if bytes.get(end) == Some(&b'e') && bytes.get(end + 1) == Some(&b'-') && digit(end + 2) {
            (end, is_whole) = (digits(end + 2), false);
        }
        if text < i {
            out.push(Piece::Text(&word[text..i]));
        }
        out.push(Piece::Number { value: word[i..end].parse().unwrap_or(f64::NAN), is_whole });
        (text, i) = (end, end);
    }
    if text < bytes.len() {
        out.push(Piece::Text(&word[text..]));
    }
    out
}

/// Compares commands word by word.
fn same_command(a: &str, b: &str) -> bool {
    let same_piece = |(a, b): (&Piece, &Piece)| match (a, b) {
        (Piece::Number { value: x, is_whole: p }, Piece::Number { value: y, is_whole: q }) => {
            // The last term is for the rounding of the subtraction.
            x == y || !(*p && *q) && (x - y).abs() <= NUMBER_TOLERANCE + 1e-9
        }
        (a, b) => a == b,
    };
    let same_word = |(a, b): (&str, &str)| {
        a == b || {
            let (a, b) = (pieces(a), pieces(b));
            a.len() == b.len() && a.iter().zip(&b).all(same_piece)
        }
    };
    let words = |c: &'_ str| c.split_ascii_whitespace().count();
    a == b
        || words(a) == words(b) && a.split_ascii_whitespace().zip(b.split_ascii_whitespace()).all(same_word)
}

/// The commands that only one side has, in any order: those that are missing, and those that are extra.
fn unmatched<'a>(reference: &'a [String], candidate: &'a [String]) -> [Vec<&'a str>; 2] {
    let mut extra: Vec<&str> = candidate.iter().map(String::as_str).collect();
    let mut missing: Vec<&str> = reference.iter().map(String::as_str).collect();
    // Exact matches first, so that a similar command does not take their place.
    for same in [|a: &str, b: &str| a == b, same_command] {
        missing.retain(|a| match extra.iter().position(|b| same(a, b)) {
            Some(at) => {
                extra.remove(at);
                false
            }
            None => true,
        });
    }
    [missing, extra]
}

fn code_row(name: &str, reference: &[String], candidate: &[String]) -> Row {
    let (a, b) = (reference, candidate);
    let same: Vec<Vec<bool>> = a.iter().map(|x| b.iter().map(|y| same_command(x, y)).collect()).collect();
    // Longest common subsequence, from the back so the walk below runs forwards.
    let mut table = vec![vec![0u32; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            table[i][j] =
                if same[i][j] { table[i + 1][j + 1] + 1 } else { table[i + 1][j].max(table[i][j + 1]) };
        }
    }
    let (mut i, mut j, mut changes) = (0, 0, Vec::new());
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && same[i][j] {
            i += 1;
            j += 1;
        } else if j == b.len() || (i < a.len() && table[i + 1][j] >= table[i][j + 1]) {
            changes.push(format!("missing {}", a[i]));
            i += 1;
        } else {
            changes.push(format!("extra {}", b[j]));
            j += 1;
        }
    }
    let count = changes.len();
    changes.truncate(2 * WORST);
    row(name, format!("{count} of {} lines differ", a.len()), "0", check(count == 0), changes)
}

/// Settings that the config block need not agree on, and why.
const IGNORED_SETTINGS: [(&str, &str); 6] = [
    (
        "flashforge_serial_number",
        "identifies the user's printer, so rslicer keeps it out of files; empty here",
    ),
    ("plugins", "Orca's plugin system is out of scope; always empty"),
    ("print_plugin_config_overrides", "as above"),
    ("printer_plugin_config_overrides", "as above"),
    ("slicing_pipeline_plugin", "as above"),
    ("flush_volumes_vector", "the reference's command line leaves it at eight values; nothing reads it"),
];

fn config_row(a: &Print, b: &Print) -> Row {
    let same = |x: &str, y: &str| {
        let split = |c: char| c == ',' || c == ';' || c == 'x';
        x == y
            || x.split(split).count() == y.split(split).count()
                && x.split(split).zip(y.split(split)).all(|(p, q)| {
                    let number = |s: &str| s.trim().parse::<f64>().ok();
                    p.trim() == q.trim()
                        || number(p).zip(number(q)).is_some_and(|(p, q)| (p - q).abs() < 1e-4)
                })
    };
    // The reference's command line only knows the id of a filament if the very file names it, not the one that it inherits
    // from. Its window and rslicer always know it.
    let same_ids = |reference: &str, own: &str| {
        let empty = |id: &str| id.is_empty() || id == "\"\"";
        reference.split(';').count() == own.split(';').count()
            && reference.split(';').zip(own.split(';')).all(|(id, own)| empty(id) || id == own)
    };
    let mut keys: Vec<&String> = a.config.keys().chain(b.config.keys()).collect();
    keys.sort_unstable();
    keys.dedup();
    keys.retain(|key| IGNORED_SETTINGS.iter().all(|(ignored, _)| key != ignored));
    let show = |v: &str| v.chars().take(60).collect::<String>();
    let differences: Vec<String> = keys
        .iter()
        .filter_map(|key| match (a.config.get(*key), b.config.get(*key)) {
            (Some(x), Some(y)) if same(x, y) => None,
            (Some(x), Some(y)) if *key == "filament_ids" && same_ids(x, y) => None,
            (Some(x), Some(y)) => Some(format!("{key}: {} vs {}", show(y), show(x))),
            (Some(x), None) => Some(format!("{key}: missing ({})", show(x))),
            (None, _) => Some(format!("{key}: extra")),
        })
        .collect();
    let mut worst = differences.clone();
    worst.truncate(4 * WORST);
    row(
        "Config block",
        format!("{} of {} keys differ", differences.len(), a.config.len()),
        "0",
        check(differences.is_empty()),
        worst,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn print(shift: f64, speed: u32, e: f64) -> Print {
        let mut text = String::from("M83\n");
        for layer in 1..=3 {
            let y = 5.0 + shift;
            text += &format!(
                ";LAYER_CHANGE\n;Z:{0}\n;HEIGHT:0.2\nG1 X0 Y{y} F9000\n;TYPE:Outer wall\nG1 X50 Y{y} E{e} F{speed}\n",
                f64::from(layer) * 0.2
            );
        }
        Print::parse(&text)
    }

    fn status(report: &Report, name: &str) -> Status {
        report.row(name).unwrap().status
    }

    #[test]
    fn identical_prints_pass() {
        let report = compare(&print(0.0, 1800, 1.5), &print(0.0, 1800, 1.5));
        assert_eq!(report.status(), Status::Pass, "{report:#?}");
    }

    #[test]
    fn each_kind_of_difference_fails_its_own_row() {
        let reference = print(0.0, 1800, 1.5);
        let moved = compare(&reference, &print(0.3, 1800, 1.5));
        assert_eq!(status(&moved, "Coverage"), Status::Fail);
        assert_eq!(status(&moved, "Volume"), Status::Pass);
        let slower = compare(&reference, &print(0.0, 1500, 1.5));
        assert_eq!(status(&slower, "Speed"), Status::Fail);
        assert_eq!(status(&slower, "Coverage"), Status::Pass);
        let thicker = compare(&reference, &print(0.0, 1800, 1.6));
        assert_eq!(status(&thicker, "Volume"), Status::Fail);
        assert_eq!(status(&thicker, "Filament"), Status::Fail);
    }

    /// Three layers with a wall, and a line of a feature with some volume on the first.
    fn with_feature(name: &str, volume: f64) -> Print {
        let mut print = print(0.0, 1800, 1.5);
        let area = std::f64::consts::PI * 1.75 * 1.75 / 4.0;
        let line = Print::parse(&format!(
            "M83\n;LAYER_CHANGE\n;Z:0.2\n;HEIGHT:0.2\nG1 X0 Y9 F9000\n;TYPE:{name}\nG1 X1 Y9 E{} F1800\n",
            volume / area
        ));
        let feature = u16::try_from(print.features.len()).unwrap();
        print.features.push(name.into());
        print.layers[0]
            .extrusions
            .extend(line.layers[0].extrusions.iter().map(|e| Extrusion { feature, ..*e }));
        print
    }

    #[test]
    fn only_specks_may_be_missing_or_extra() {
        let plain = print(0.0, 1800, 1.5);
        for (name, volume, expected) in [
            ("Gap infill", 0.04, Status::Pass),
            ("Gap infill", 0.2, Status::Fail),
            ("Brim", 5.0, Status::Fail),
            ("Skirt", 5.0, Status::Fail),
        ] {
            let more = with_feature(name, volume);
            for (report, what) in [(compare(&more, &plain), "missing"), (compare(&plain, &more), "extra")] {
                let row = report.row("Feature sets").unwrap();
                assert_eq!(row.status, expected, "{name}: {row:?}");
                let specks = usize::from(expected == Status::Pass);
                assert!(row.value.ends_with(&format!(", {specks} specks ignored")), "{row:?}");
                assert_eq!(row.worst.len(), 1 - specks, "{row:?}");
                assert!(row.worst.iter().all(|w| w.contains(what)), "{row:?}");
            }
        }
    }

    /// Walls around parallel lines of sparse infill, joined at their ends in turns.
    #[derive(Clone, Copy)]
    struct Infill {
        /// The first two lines are joined at the far end.
        far_first: bool,
        /// A line that is missing.
        without: Option<usize>,
        /// A line that is not joined to the one before it.
        cut: Option<usize>,
        flow: f64,
        pattern: &'static str,
    }

    const JOINED: Infill = Infill { far_first: true, without: None, cut: None, flow: 1.0, pattern: "grid" };

    impl Infill {
        fn print(&self) -> Print {
            let mut text = String::from("M83\n");
            for layer in 1..=3 {
                text += &format!(";LAYER_CHANGE\n;Z:{0:.1}\n;HEIGHT:0.2\n", f64::from(layer) * 0.2);
                text += "G1 X0 Y0 F9000\n;TYPE:Outer wall\n";
                text += "G1 X40 Y0 E1.4 F1800\nG1 X40 Y40 E1.4\nG1 X0 Y40 E1.4\nG1 X0 Y0 E1.4\n";
                text += ";TYPE:Sparse infill\n";
                let mut is_far = !self.far_first;
                for line in (1..=30).filter(|l| Some(*l) != self.without) {
                    let x = 1.25 * line as f64;
                    let (from, to) = if is_far { (39.5, 0.5) } else { (0.5, 39.5) };
                    is_far = !is_far;
                    text += &if line == 1 || self.cut == Some(line) {
                        format!("G1 X{x} Y{from} F9000\n")
                    } else {
                        format!("G1 X{x} Y{from} E{} F1800\n", 0.044 * self.flow)
                    };
                    text += &format!("G1 X{x} Y{to} E{} F1800\n", 1.365 * self.flow);
                }
            }
            let mut print = Print::parse(&text);
            print.config.insert("sparse_infill_pattern".into(), self.pattern.into());
            print
        }
    }

    #[test]
    fn joins_of_sparse_infill_may_differ_but_not_the_lines() {
        let reference = JOINED.print();
        let mirrored = Infill { far_first: false, ..JOINED };
        for (candidate, expected, what) in [
            (JOINED, Status::Pass, "the same"),
            (mirrored, Status::Pass, "other joins"),
            (Infill { flow: 0.97, ..mirrored }, Status::Pass, "a little less"),
            (Infill { without: Some(15), ..mirrored }, Status::Fail, "a missing line"),
            (Infill { cut: Some(15), flow: 0.98, ..mirrored }, Status::Fail, "more paths"),
            (Infill { flow: 0.95, ..mirrored }, Status::Fail, "5% less"),
            (Infill { flow: 1.05, ..mirrored }, Status::Fail, "5% more"),
            (Infill { pattern: "lightning", flow: 0.97, ..mirrored }, Status::Fail, "lightning"),
        ] {
            let report = compare(&reference, &candidate.print());
            let row = report.row("Coverage").unwrap();
            assert_eq!(row.status, expected, "{what}: {row:?}");
            let is_used = !matches!(what, "the same" | "more paths" | "5% less" | "5% more" | "lightning");
            assert_eq!(row.value.contains(", 3 without the joins"), is_used, "{what}: {row:?}");
            let volume = match what {
                "the same" | "other joins" | "a little less" | "a missing line" => Status::Pass,
                _ => Status::Fail,
            };
            assert_eq!(status(&report, "Volume"), volume, "{what}");
        }
        let mut thinner = reference.clone();
        let wall = thinner.features.iter().position(|f| f == "Outer wall").unwrap();
        let walls = thinner
            .layers
            .iter_mut()
            .flat_map(|l| &mut l.extrusions)
            .filter(|e| usize::from(e.feature) == wall);
        walls.for_each(|e| e.volume *= 0.97);
        assert_eq!(status(&compare(&reference, &thinner), "Volume"), Status::Fail);
        // Fewer paths are fine, and an extra line is not.
        let report = compare(&Infill { cut: Some(15), ..JOINED }.print(), &mirrored.print());
        assert_eq!(status(&report, "Coverage"), Status::Pass);
        let report = compare(&Infill { without: Some(15), ..JOINED }.print(), &mirrored.print());
        assert_eq!(status(&report, "Coverage"), Status::Fail);
    }

    #[test]
    fn numbers_with_fractions_may_differ_a_little() {
        for (a, b, expected) in [
            ("M201 X3999.7 Y4000", "M201 X3999.69 Y4000", true),
            ("M74 W0.2", "M74 W0.19", true),
            ("G29 A X133.39 I8", "G29 A X133.34 I8", true),
            ("G29 A X133.39 I8", "G29 A X133.33 I8", false),
            ("M104 S220.0", "M104 S220", true),
            ("M104 S220.04", "M104 S220", true),
            ("M104 S220", "M104 S221", false),
            ("T0", "T1", false),
            ("M106 S25.5", "M107 S25.5", false),
            ("G1 X1.5", "G1 Y1.5", false),
            ("G1 X-0.02", "G1 X0.02", true),
            ("G1 X1.5 Y2.5", "G1 X1.5", false),
            (
                "DEFINE CENTER=0,4.5e-07 POLYGON=[[1.5,2],[3,4]]",
                "DEFINE CENTER=0,0 POLYGON=[[1.51,2],[3,4]]",
                true,
            ),
            ("POLYGON=[[1.5,2],[3,4]]", "POLYGON=[[1.5,2],[3,5]]", false),
            ("POLYGON=[[1.5,2],[3,4]]", "POLYGON=[[1.5,2]]", false),
            ("START NAME=cube_1", "START NAME=cube_2", false),
        ] {
            assert_eq!(same_command(a, b), expected, "{a} | {b}");
            assert_eq!(same_command(b, a), expected, "{b} | {a}");
        }
    }

    #[test]
    fn commands_keep_their_order_and_number() {
        let lines = |text: &str| text.split('|').map(str::to_owned).collect::<Vec<_>>();
        let (code, near) = (lines("M104 S200|G29 X1.52|T1"), lines("M104 S200|G29 X1.5|T1"));
        assert_eq!(code_row("", &code, &near).status, Status::Pass);
        for other in ["G29 X1.5|M104 S200|T1", "M104 S200|G29 X1.5", "M104 S200|G29 X1.5|T1|T1"] {
            assert_eq!(code_row("", &code, &lines(other)).status, Status::Fail, "{other}");
            assert_eq!(code_row("", &lines(other), &code).status, Status::Fail, "{other}");
        }
        let (a, b) = (lines("G4 P1.5|G4 P1.54"), lines("G4 P1.54|G4 P1.58"));
        assert_eq!(unmatched(&a, &b), [vec!["G4 P1.5"], vec!["G4 P1.58"]]);
    }

    #[test]
    fn only_named_settings_are_ignored() {
        let with = |settings: &[(&str, &str)]| {
            let mut print = print(0.0, 1800, 1.5);
            print.config.extend(settings.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())));
            print
        };
        let plain = with(&[]);
        for (key, expected) in [("plugins", Status::Pass), ("wall_loops", Status::Fail)] {
            let more = with(&[(key, "")]);
            assert_eq!(status(&compare(&more, &plain), "Config block"), expected);
            assert_eq!(status(&compare(&plain, &more), "Config block"), expected);
        }
    }

    #[test]
    fn ids_of_filaments_may_only_be_missing_in_the_reference() {
        let with = |ids: &str| {
            let mut print = print(0.0, 1800, 1.5);
            print.config.insert("filament_ids".to_owned(), ids.to_owned());
            print
        };
        let row =
            |reference: &str, ours: &str| status(&compare(&with(reference), &with(ours)), "Config block");
        assert_eq!(row(";OFb", "OFa;OFb"), Status::Pass);
        assert_eq!(row("OFa;OFb", ";OFb"), Status::Fail);
        assert_eq!(row(";OFb", "OFa;OFc"), Status::Fail);
        assert_eq!(row("", "OFa;OFb"), Status::Fail);
    }

    #[test]
    fn only_a_closing_ring_joins_the_layer_below() {
        let vase = |ring: &str| {
            Print::parse(&format!(
                "M83\n;LAYER_CHANGE\n;Z:0.2\n;HEIGHT:0.2\nG1 X0 Y0 F9000\n;TYPE:Outer wall\n\
                 G1 X50 Y0 E1 F1800\nG1 X50 Y50 E1\nG1 X0 Y0 E1\n{ring}"
            ))
        };
        let path = "G1 X50 Y0 E.6\nG1 X50 Y50 E.4\nG1 X0 Y0 E.1\n";
        let ours = vase(path);
        let layer = |z: f64, path: &str| vase(&format!(";LAYER_CHANGE\n;Z:{z}\n;HEIGHT:0.2\n{path}"));
        assert_eq!(status(&compare(&layer(0.2, path), &ours), "Layers"), Status::Pass);
        assert_eq!(status(&compare(&layer(0.2, path), &ours), "Volume"), Status::Pass);
        // Only the reference may do so, and only without rising, and along the same way.
        assert_eq!(status(&compare(&ours, &layer(0.2, path)), "Layers"), Status::Fail);
        assert_eq!(status(&compare(&layer(0.4, path), &ours), "Layers"), Status::Fail);
        assert_eq!(status(&compare(&layer(0.2, &path.replace("50", "49")), &ours), "Layers"), Status::Fail);
        assert_eq!(status(&compare(&layer(0.2, "G1 X50 Y0 E.6\n"), &ours), "Layers"), Status::Fail);
    }

    #[test]
    fn distributions_ignore_order_but_not_values() {
        let a = vec![(10.0, 1.0), (20.0, 1.0)];
        assert_eq!(distribution_difference(a.clone(), vec![(20.0, 2.0), (10.0, 2.0)], 0.0).0, 0.0);
        let (difference, ..) = distribution_difference(a, vec![(15.0, 1.0)], 0.0);
        assert!((difference - 5.0 / 15.0).abs() < 1e-12);
    }
}
