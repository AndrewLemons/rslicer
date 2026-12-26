//! What a sliced plate comes to: its time, its material, where the time goes, and what would save some of it.

use std::sync::{Arc, Weak};

use rslicer_config::enums::PrintSequence;
use rslicer_config::{DynamicConfig, Lookup, OptionId, keys};
use rslicer_model::{Document, Object, ObjectId, PlateId, Shared};
use rslicer_render::{Feature, Kind};

use super::catalogue::{catalogue, read};
use super::resolved::Resolved;
use super::settings_list::{Target, write};
use super::workspace::{Workspace, counted};
use crate::engine::slice::{PREVIEW, STEPS};
use crate::engine::{Engine, FilamentUse, Severity, SliceRequest, Sliced};

/// Where the time goes, in four parts.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Bucket {
    /// With everything that is only done for them.
    FilamentChanges,
    Walls,
    Infill,
    Other,
}

impl Bucket {
    pub const ALL: [Self; 4] = [Self::FilamentChanges, Self::Walls, Self::Infill, Self::Other];

    pub fn label(self) -> &'static str {
        match self {
            Self::FilamentChanges => "Filament changes",
            Self::Walls => "Walls",
            Self::Infill => "Infill and surfaces",
            Self::Other => "Supports, travel, other",
        }
    }

    fn of(feature: Feature) -> Self {
        use Feature::*;
        match feature {
            OuterWall | InnerWall | OverhangWall => Self::Walls,
            SparseInfill | SolidInfill | TopSurface | BottomSurface | Ironing | Bridge | InternalBridge
            | GapInfill => Self::Infill,
            PrimeTower => Self::FilamentChanges,
            Unknown | Skirt | Brim | Support | SupportInterface | SupportTransition | Custom | Mixed => {
                Self::Other
            }
        }
    }
}

/// What a row of the legend is about.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Subject {
    Feature(Feature),
    /// Something else than lines.
    Kind(Kind),
    /// Heating, probing and other times without moves.
    Waiting,
}

#[derive(Clone, PartialEq, Debug)]
pub struct LegendRow {
    pub subject: Subject,
    pub label: String,
    pub seconds: f32,
    /// Of the time of the whole print, from 0 to 1.
    pub share: f32,
}

/// A change of settings that would save time.
#[derive(Clone, PartialEq, Debug)]
pub struct Suggestion {
    /// *Printing one object at a time saves about 58 min*.
    pub text: String,
    /// About how much, in seconds.
    pub seconds: f32,
    /// What it changes for the whole print.
    pub edits: Vec<(OptionId, &'static str)>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Summary {
    /// Including heating and preparation.
    pub seconds: f32,
    pub layers: usize,
    pub grams: f32,
    pub meters: f32,
    /// Part of `grams` that does not end up in the objects.
    pub wasted_grams: f32,
    /// `None` as long as no filament in use has a price.
    pub cost: Option<f32>,
    pub filaments: Vec<FilamentUse>,
    pub changes: u32,
    /// The parts that take any time, with their seconds. Together they are the whole.
    pub buckets: Vec<(Bucket, f32)>,
    /// Everything that is there, what takes longest first.
    pub rows: Vec<LegendRow>,
    /// How many of `rows` take 1% of the time or more. The others fold into *n more*.
    pub main_rows: usize,
    /// At most two, the one that saves most first. None for what is out of date, and for files.
    pub suggestions: Vec<Suggestion>,
    /// The project changed since.
    pub is_stale: bool,
}

/// Less than this share of the time folds away.
const SMALL: f32 = 0.01;
/// Nobody changes a setting for less, in seconds and as a share of the print.
const WORTH: (f32, f32) = (60.0, 0.03);
/// Infill above this seldom makes a part stronger, in percent.
const DENSE: f64 = 40.0;
const ENOUGH: (f64, &str) = (25.0, "25%");

impl Summary {
    fn new(sliced: &Sliced) -> Self {
        let sum = |of: fn(&FilamentUse) -> f32| sliced.filaments.iter().map(of).sum::<f32>();
        let path = &sliced.toolpath;
        let mut spent = [0.0_f32; 4];
        for feature in Feature::ALL {
            spent[Bucket::of(feature) as usize] += path.usage(feature).seconds;
        }
        spent[Bucket::FilamentChanges as usize] = sliced.changing;
        // All that is left: travel, heating, and what the times of the parts leave out.
        let known: f32 = Bucket::ALL[..3].iter().map(|bucket| spent[*bucket as usize]).sum();
        spent[Bucket::Other as usize] = (sliced.seconds - known).max(0.0);
        let buckets = Bucket::ALL.map(|bucket| (bucket, spent[bucket as usize]));

        let row = |subject, label: String, seconds: f32| LegendRow {
            subject,
            label,
            seconds,
            share: seconds / sliced.seconds.max(0.01),
        };
        // What a file does before the first layer takes time, but has no volume.
        let is_there =
            |feature: &Feature| path.usage(*feature).volume > 0.0 || path.usage(*feature).seconds >= 0.5;
        let features = Feature::ALL.into_iter().filter(is_there);
        let features =
            features.map(|one| row(Subject::Feature(one), one.label().to_owned(), path.usage(one).seconds));
        let elsewhere = |kind: Kind| path.kind_seconds(kind) - sliced.changing_moves[kind as usize];
        let is_done = |kind: &Kind| path.has_kind(*kind) && (*kind != Kind::ToolChange || sliced.changes > 0);
        let kinds = Kind::ALL.into_iter().skip(1).filter(is_done);
        let kinds = kinds.map(|kind| {
            let label = match (kind, sliced.changes) {
                (Kind::ToolChange, 1) => "1 change".into(),
                (Kind::ToolChange, changes @ 2..) => format!("{changes} changes"),
                _ => kind.label().to_owned(),
            };
            // What is done for a change counts there and nowhere else, so that the rows make up the whole.
            let seconds = match kind {
                Kind::ToolChange => sliced.changing - path.usage(Feature::PrimeTower).seconds,
                _ => elsewhere(kind),
            };
            row(Subject::Kind(kind), label, seconds.max(0.0))
        });
        // Loading the first filament is no change.
        let waiting = sliced.waiting() + elsewhere(Kind::ToolChange).max(0.0);
        let waiting = row(Subject::Waiting, "Heating and waiting".into(), waiting);
        let mut rows: Vec<LegendRow> =
            features.chain(kinds).chain((waiting.seconds >= 0.5).then_some(waiting)).collect();
        rows.sort_by(|a, b| b.seconds.total_cmp(&a.seconds));
        let main_rows = rows.partition_point(|row| row.share >= SMALL);

        let cost = sum(|used| used.cost);
        Self {
            seconds: sliced.seconds,
            layers: path.layers().len(),
            grams: sum(|used| used.grams),
            meters: sum(|used| used.meters),
            wasted_grams: sum(|used| used.wasted_grams),
            cost: (cost > 0.0).then_some(cost),
            filaments: sliced.filaments.clone(),
            changes: sliced.changes,
            buckets: buckets.into_iter().filter(|(_, seconds)| *seconds >= 0.5).collect(),
            rows,
            main_rows,
            suggestions: Vec::new(),
            is_stale: false,
        }
    }

    /// Part of the whole, from 0 to 1.
    pub fn share(&self, seconds: f32) -> f32 {
        seconds / self.seconds.max(0.01)
    }
}

/// What would save time, only as far as that can be told without slicing.
fn suggestions(engine: &Engine, job: &SliceRequest, sliced: &Sliced) -> Vec<Suggestion> {
    let mut found = Vec::new();
    // Test prints are as they have to be.
    if job.is_trial() {
        return found;
    }
    found.extend(one_by_one(engine, job, sliced));
    let path = &sliced.toolpath;
    let is_same_for_all = |id: OptionId| {
        let objects = job.document.on_plate(job.plate).map(|(object, _)| object);
        objects.into_iter().all(|object| {
            let parts = object.parts.iter().all(|part| !part.settings.contains(id));
            let ranges = object.height_ranges.iter().all(|range| !range.settings.contains(id));
            !object.settings.contains(id) && parts && ranges
        })
    };
    // The lines get shorter with the density, and take as long for each millimeter as before.
    let density = keys::SPARSE_INFILL_DENSITY.id;
    let now = job.number(None, density);
    if now > DENSE && now < 100.0 && is_same_for_all(density) {
        let part = (1.0 - ENOUGH.0 / now) as f32;
        // A layer that would be too short for the plastic to cool is printed more slowly instead.
        let shortest = job.number(None, keys::COOLING_MIN_LAYER_TIME) as f32;
        let layers = path.layers().iter().zip(&sliced.infill);
        let seconds = layers.map(|(l, infill)| (infill * part).min(l.seconds - shortest).max(0.0)).sum();
        found.push(Suggestion {
            text: format!("{} infill instead of {now:.0}% saves about {}", ENOUGH.1, duration(seconds)),
            seconds,
            edits: vec![(density, ENOUGH.1)],
        });
    }
    if is_same_for_all(keys::IRONING_TYPE.id) && !job.is_on(None, keys::SUPPORT_IRONING_ENABLED) {
        let seconds = path.usage(Feature::Ironing).seconds;
        found.push(Suggestion {
            text: format!("Leaving out the ironing saves about {}", duration(seconds)),
            seconds,
            edits: vec![(keys::IRONING_TYPE.id, "none")],
        });
    }
    found.retain(|one| one.seconds >= WORTH.0 && one.seconds >= sliced.seconds * WORTH.1);
    found.sort_by(|a, b| b.seconds.total_cmp(&a.seconds));
    found.truncate(2);
    found
}

/// Objects that each have one filament need a change between them only, if they are printed one after the other.
fn one_by_one(engine: &Engine, job: &SliceRequest, sliced: &Sliced) -> Option<Suggestion> {
    let is_in_turn = job.config.get_or_default(keys::SEQUENCE_MODE) == PrintSequence::ByObject;
    if is_in_turn || sliced.changes < 2 {
        return None;
    }
    let changes = changes_one_by_one(&job.document, job)?;
    if changes >= sliced.changes {
        return None;
    }
    let edits = vec![(keys::SEQUENCE_MODE.id, "by_object")];
    // Only if the print head has room, and nothing else speaks against it.
    let mut document = Document::clone(&job.document);
    for (id, value) in &edits {
        write(&mut document, &job.presets, &Target::Print, *id, Some(value), 0).then_some(())?;
    }
    let presets = Resolved::new(&document, &job.presets.libraries);
    let after = SliceRequest::new(Arc::new(document), job.plate, Arc::new(presets));
    if !after.is_by_object() || engine.check(&after).iter().any(|problem| problem.severity == Severity::Error)
    {
        return None;
    }
    let seconds = sliced.changing * (sliced.changes - changes) as f32 / sliced.changes as f32;
    let text = format!("Printing one object at a time saves about {}", duration(seconds));
    Some(Suggestion { text, seconds, edits })
}

/// How often the filament would change. `None` if an object needs several.
fn changes_one_by_one(document: &Document, job: &SliceRequest) -> Option<u32> {
    let mut objects: Vec<ObjectId> = document
        .on_plate(job.plate)
        .filter(|(_, copy)| copy.printable)
        .map(|(object, _)| object.id)
        .collect();
    objects.dedup();
    let filaments = objects.iter().map(|id| {
        let mut alone = document.clone();
        alone.objects.retain(|object| object.id == *id);
        let used = alone.filaments_used_with(&*job.config, job.plate);
        (used.len() == 1).then(|| used.first().copied())?
    });
    let filaments: Vec<usize> = filaments.collect::<Option<_>>()?;
    Some(filaments.windows(2).filter(|pair| pair[0] != pair[1]).count() as u32)
}

/// What a result was made of, to tell later what changed since. It keeps no models alive.
#[derive(Default)]
pub struct Basis {
    config: Option<Shared<DynamicConfig>>,
    objects: Vec<Weak<Object>>,
}

impl Basis {
    pub fn of(document: &Document, presets: &Resolved, plate: PlateId) -> Self {
        let objects = printed(document, plate).iter().map(Arc::downgrade).collect();
        Self { config: Some(presets.config.clone()), objects }
    }

    /// Each thing that is not as it was, in a few words.
    fn changes(&self, document: &Document, presets: &Resolved, plate: PlateId) -> Vec<String> {
        let mut changes = Vec::new();
        if let Some(before) = &self.config {
            let is_other = |id: OptionId| match (before.value(id), presets.config.value(id)) {
                (Some(a), Some(b)) => !a.is_close(b),
                (a, b) => a.is_some() != b.is_some(),
            };
            let settings = catalogue().settings.iter().filter(|setting| is_other(setting.id));
            changes.extend(settings.map(|setting| setting.title.clone()));
        }
        let now = printed(document, plate);
        for object in &now {
            if self.objects.iter().any(|old| old.as_ptr() == Arc::as_ptr(object)) {
                continue;
            }
            let old = self.objects.iter().filter_map(Weak::upgrade).find(|old| old.id == object.id);
            let what = match old {
                Some(old) if old.instances != object.instances && old.parts == object.parts => "moved",
                Some(old) if old.settings != object.settings => "has other settings",
                Some(_) => "changed",
                // The old one may only be forgotten.
                None if self.objects.len() < now.len() => "added",
                None => "changed",
            };
            changes.push(format!("{} {what}", object.name));
        }
        if now.len() < self.objects.len() {
            changes.push(format!("{} removed", counted(self.objects.len() - now.len(), "object")));
        }
        changes
    }
}

/// The objects of a plate, each once.
fn printed(document: &Document, plate: PlateId) -> Vec<Arc<Object>> {
    let on_plate = document.on_plate(plate).filter(|(_, copy)| copy.printable);
    let mut objects: Vec<Arc<Object>> = on_plate.map(|(object, _)| object.clone()).collect();
    objects.dedup_by_key(|object| object.id);
    objects
}

/// Where the slicer is with one of its steps.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StepState {
    Done,
    Now,
    Ahead,
}

/// What the inspector says about the plate in Preview.
#[derive(Clone, PartialEq, Debug)]
pub enum ResultState {
    /// Of a plate, up to date.
    Fresh,
    /// With what changed since.
    Stale(String),
    /// With what is done and the seconds it took so far.
    Slicing { steps: Vec<(&'static str, StepState)>, fraction: f32, seconds: f32 },
    /// Nothing is there, and why.
    Missing(&'static str),
    /// A file that was opened, whatever it is of.
    File,
}

fn steps(now: &str) -> Vec<(&'static str, StepState)> {
    let all = STEPS.map(|(_, title)| title).into_iter().chain([PREVIEW]);
    let all: Vec<&'static str> = all.collect();
    // Before the first word from the slicer, it waits for its turn.
    let at = all.iter().position(|title| *title == now);
    let state = |i: usize| match at {
        Some(at) if i < at => StepState::Done,
        Some(at) if i == at => StepState::Now,
        _ => StepState::Ahead,
    };
    all.iter().enumerate().map(|(i, title)| (*title, state(i))).collect()
}

/// How many changes are named before the rest is counted.
const FEW_CHANGES: usize = 3;

impl Workspace {
    pub fn result_state(&self) -> ResultState {
        let plate = self.plate();
        if self.is_viewing() {
            return ResultState::File;
        }
        if let Some(progress) = self.slicing_progress(plate) {
            return ResultState::Slicing {
                steps: steps(&progress.text),
                fraction: progress.fraction.unwrap_or(0.0),
                seconds: self.slicing_time(plate).unwrap_or_default().as_secs_f32(),
            };
        }
        match self.result(plate) {
            Some(_) if self.is_stale(plate) => ResultState::Stale(self.changed_since(plate)),
            Some(_) => ResultState::Fresh,
            None if !self.has_printable(plate) => {
                ResultState::Missing("There is nothing on this plate to slice.")
            }
            None if self.is_blocked(plate) => {
                ResultState::Missing("Something on this plate has to be put right first.")
            }
            None => ResultState::Missing("Slice the plate to see how long it takes and what it needs."),
        }
    }

    /// What the result is of.
    pub fn result_title(&self) -> String {
        if self.is_viewing() { self.name() } else { self.document().plate_name(self.plate()) }
    }

    /// What makes the result of a plate out of date: "Layer height, Wall loops and 2 more".
    fn changed_since(&self, plate: PlateId) -> String {
        let Some(outcome) = self.result(plate) else { return String::new() };
        let mut changes = outcome.basis.changes(self.document(), self.presets(), plate);
        if changes.is_empty() {
            return "The plate has other settings".into();
        }
        let more = changes.len().saturating_sub(FEW_CHANGES);
        changes.truncate(FEW_CHANGES);
        let text = changes.join(", ");
        if more == 0 { text } else { format!("{text} and {more} more") }
    }

    /// What there is to know about the file on show, as name and value.
    pub fn file_facts(&mut self) -> Vec<(&'static str, String)> {
        let plate = self.plate();
        let Some(summary) = self.summary(plate).filter(|_| self.is_viewing()) else { return Vec::new() };
        let mut facts = Vec::new();
        let model = self.sliced_for();
        if !model.is_empty() {
            facts.push(("Printer", self.model_name(&model)));
        }
        let settings = self.result(plate).and_then(|result| result.sliced.gcode.settings());
        let known = |name: &'static str, id: OptionId| {
            let setting = catalogue().find(id)?;
            let value = settings?.value(id)?;
            Some((name, setting.display(&read(id.def(), value, Default::default()))))
        };
        let nozzle = settings.and_then(|settings| settings.get(keys::NOZZLE_DIAMETER));
        facts.extend(nozzle.and_then(|sizes| Some(("Nozzle", format!("{} mm", sizes.first()?)))));
        facts.extend(known("Layer height", keys::LAYER_HEIGHT.id));
        facts.push(("Layers", summary.layers.to_string()));
        facts.extend(known("Walls", keys::WALL_LOOPS.id));
        facts.extend(known("Infill", keys::SPARSE_INFILL_DENSITY.id));
        if summary.changes > 0 {
            facts.push(("Filament changes", summary.changes.to_string()));
        }
        facts
    }

    /// Of the plate, or of the file on show. Kept until something changes, so it can be asked for in every frame.
    pub fn summary(&mut self, plate: PlateId) -> Option<Arc<Summary>> {
        let sliced = self.result(plate)?.sliced.clone();
        let is_stale = self.is_stale(plate);
        if let Some((of, summary)) = &self.summary
            && Arc::ptr_eq(of, &sliced)
            && summary.is_stale == is_stale
        {
            return Some(summary.clone());
        }
        let mut summary = Summary { is_stale, ..Summary::new(&sliced) };
        if !is_stale && !self.is_viewing() {
            summary.suggestions = suggestions(&self.engine, &self.job(plate), &sliced);
        }
        let summary = Arc::new(summary);
        self.summary = Some((sliced, summary.clone()));
        Some(summary)
    }

    /// Changes what a suggestion says, in one step, and slices again.
    pub fn follow_suggestion(&mut self, suggestion: &Suggestion) {
        let mut document = Document::clone(self.document());
        for (id, value) in &suggestion.edits {
            if !write(&mut document, self.presets(), &Target::Print, *id, Some(value), 0) {
                return self.fail("This cannot be changed for this printer.");
            }
        }
        self.edit("Follow a suggestion", None, |now| *now = document);
        self.slice(self.plate());
    }
}

/// "1 h 24 min", "3 min", "45 s".
pub fn duration(seconds: f32) -> String {
    let total = seconds.max(0.0).round() as u64;
    let (days, hours, minutes) = (total / 86400, total / 3600 % 24, total / 60 % 60);
    match (days, hours, minutes) {
        (0, 0, 0) => format!("{total} s"),
        (0, 0, m) => format!("{m} min"),
        (0, h, m) => format!("{h} h {m:02} min"),
        (d, h, _) => format!("{d} d {h} h"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::command::Command;
    use crate::state::workspace::tests::{settle, workspace};

    fn sliced(w: &mut Workspace) -> Arc<Summary> {
        w.run(Command::Slice);
        settle(w);
        w.summary(w.plate()).expect("sliced")
    }

    #[test]
    fn a_result_says_what_changed_since() {
        let mut w = workspace();
        assert!(
            matches!(w.result_state(), ResultState::Missing(why) if why.contains("nothing on this plate"))
        );
        w.run(Command::AddCube);
        assert!(matches!(w.result_state(), ResultState::Missing(_)));
        w.run(Command::Slice);
        assert!(matches!(w.result_state(), ResultState::Slicing { .. }));
        settle(&mut w);
        assert_eq!(w.result_state(), ResultState::Fresh);
        for (name, value) in [("layer.height", "0.24"), ("wall.loops", "5")] {
            w.set_setting(&Target::Print, name, Some(value), None);
        }
        assert_eq!(w.result_state(), ResultState::Stale("Layer height, Wall loops".into()));
        w.run(Command::SelectAll);
        w.transform_selection("Move", None, false, |placed| {
            glam::DAffine3::from_translation(glam::DVec3::X * 20.0) * placed.transform
        });
        w.run(Command::AddSphere);
        let ResultState::Stale(why) = w.result_state() else { panic!() };
        assert_eq!(why, "Layer height, Wall loops, Cube moved and 1 more");
        for _ in 0..4 {
            w.undo();
        }
        assert_eq!(w.result_state(), ResultState::Fresh, "back to what was sliced");
    }

    #[test]
    fn steps_are_done_in_their_order() {
        let states = |now: &str| steps(now).into_iter().map(|(_, state)| state).collect::<Vec<_>>();
        assert!(states("").iter().all(|state| *state == StepState::Ahead), "it waits for its turn");
        let infill = states("Infill");
        assert_eq!(
            infill[..5],
            [StepState::Done, StepState::Done, StepState::Done, StepState::Now, StepState::Ahead]
        );
        assert_eq!(states(PREVIEW).last(), Some(&StepState::Now));
    }

    #[test]
    fn durations_read_naturally() {
        for (seconds, text) in [
            (12.4, "12 s"),
            (200.0, "3 min"),
            (5400.0, "1 h 30 min"),
            (3660.0, "1 h 01 min"),
            (180_000.0, "2 d 2 h"),
        ] {
            assert_eq!(duration(seconds), text);
        }
    }

    #[test]
    fn the_parts_of_the_time_make_up_the_whole() {
        let mut w = workspace();
        w.run(Command::AddCube);
        let summary = sliced(&mut w);
        assert!(summary.grams > 1.0 && summary.meters > 0.5 && summary.layers == 100 && !summary.is_stale);
        let sum: f32 = summary.buckets.iter().map(|(_, seconds)| seconds).sum();
        assert!((sum - summary.seconds).abs() < 1.0, "{sum} of {}", summary.seconds);
        assert!(summary.buckets.iter().all(|(bucket, _)| *bucket != Bucket::FilamentChanges));
        let rows: f32 = summary.rows.iter().map(|row| row.share).sum();
        assert!((rows - 1.0).abs() < 0.02, "{rows}");
        assert!(summary.rows.is_sorted_by(|a, b| a.seconds >= b.seconds));
        let (main, small) = summary.rows.split_at(summary.main_rows);
        assert!(main.iter().all(|row| row.share >= 0.01) && small.iter().all(|row| row.share < 0.01));
        assert!(summary.suggestions.is_empty(), "{:?}", summary.suggestions);
        assert!(Arc::ptr_eq(&summary, &w.summary(w.plate()).unwrap()), "kept");
        w.set_setting(&Target::Print, "wall.loops", Some("4"), None);
        assert!(w.summary(w.plate()).unwrap().is_stale);
    }

    #[test]
    fn printing_one_object_at_a_time_is_suggested_where_it_saves_changes() {
        let mut w = workspace();
        w.add_filament();
        w.run(Command::AddCube);
        w.run(Command::AddCylinder);
        w.set_filament(1);
        // Far enough apart for the print head.
        let id = w.selected().next().unwrap();
        w.edit("Move", None, |d| {
            d.edit_instances(&[id], |_, copy| {
                copy.transform.translation = glam::DVec3::new(210.0, 210.0, 0.0)
            });
        });
        let other = w.document().objects.iter().flat_map(|o| &o.instances).find(|c| c.id != id).unwrap().id;
        w.edit("Move", None, |d| {
            d.edit_instances(&[other], |_, copy| {
                copy.transform.translation = glam::DVec3::new(40.0, 60.0, 0.0)
            });
        });
        let before = sliced(&mut w);
        assert!(before.changes > 50, "{}", before.changes);
        assert_eq!(before.buckets[0].0, Bucket::FilamentChanges);
        assert!(before.share(before.buckets[0].1) > 0.5, "{:?}", before.buckets);
        let suggestion = &before.suggestions[0];
        assert!(suggestion.text.starts_with("Printing one object at a time saves about "), "{suggestion:?}");
        w.follow_suggestion(suggestion);
        settle(&mut w);
        let after = w.summary(w.plate()).unwrap();
        assert!(!after.is_stale && after.changes < 5);
        // What it promised is about what it does.
        let saved = before.seconds - after.seconds;
        assert!(
            (suggestion.seconds / saved - 1.0).abs() < 0.15,
            "{} promised, {saved} saved",
            suggestion.seconds
        );
        assert!(after.suggestions.is_empty());
        w.undo();
        assert_eq!(w.changes().len(), 0, "one step");

        // Not if one of them needs both filaments, or the print head has no room.
        w.set_setting(
            &Target::Objects(vec![w.document().objects[0].id]),
            "filament_for.inner_wall",
            Some("2"),
            None,
        );
        assert!(changes_one_by_one(w.document(), &w.job(w.plate())).is_none());
        w.undo();
        w.edit("Move", None, |d| {
            d.edit_instances(&[other], |_, copy| {
                copy.transform.translation = glam::DVec3::new(180.0, 210.0, 0.0)
            });
        });
        assert!(sliced(&mut w).suggestions.is_empty());
    }

    #[test]
    fn dense_infill_and_ironing_are_named_with_what_they_cost() {
        let mut w = workspace();
        w.run(Command::AddCube);
        let id = w.selected().next().unwrap();
        w.edit("Scale", None, |d| {
            d.edit_instances(&[id], |_, copy| copy.transform.matrix3 *= 2.5);
        });
        w.set_setting(&Target::Print, "sparse_infill.density", Some("80%"), None);
        w.set_setting(&Target::Print, "ironing.type", Some("solid"), None);
        let before = sliced(&mut w);
        let texts: Vec<&str> = before.suggestions.iter().map(|one| one.text.as_str()).collect();
        let infill = before.suggestions.iter().find(|one| one.text.starts_with("25% infill instead of 80%"));
        let infill = infill.unwrap_or_else(|| panic!("{texts:?}"));
        w.follow_suggestion(infill);
        settle(&mut w);
        let saved = before.seconds - w.summary(w.plate()).unwrap().seconds;
        assert!((infill.seconds / saved - 1.0).abs() < 0.15, "{} promised, {saved} saved", infill.seconds);
    }
}
