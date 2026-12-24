use std::collections::{HashSet, VecDeque};
use std::sync::Arc;

use crate::{Document, Object, Part};

/// A state that a [`History`] can keep many versions of.
pub trait Snapshot: Clone {
    /// Memory that this state needs and `newer` does not share, in bytes.
    fn weight(&self, newer: &Self) -> usize;

    /// Called on a state that becomes current again after `newer` was.
    fn restore(&mut self, _newer: &Self) {}

    /// Whether [`Snapshot::restore`] would change nothing, which saves a copy.
    fn is_restored(&self, _newer: &Self) -> bool {
        true
    }
}

/// A state with something small beside it, such as the selection.
impl<S: Snapshot, V: Clone> Snapshot for (S, V) {
    fn weight(&self, newer: &Self) -> usize {
        self.0.weight(&newer.0) + size_of::<V>()
    }

    fn restore(&mut self, newer: &Self) {
        self.0.restore(&newer.0);
    }

    fn is_restored(&self, newer: &Self) -> bool {
        self.0.is_restored(&newer.0)
    }
}

/// Undo and redo over snapshots that share memory.
pub struct History<S> {
    present: Arc<S>,
    /// Names the present state; it returns with the state when a change is undone.
    state: u64,
    past: VecDeque<Step<S>>,
    future: Vec<Step<S>>,
    /// Edits with the same tag in a row are one step.
    open: Option<u64>,
    revision: u64,
    saved: Option<u64>,
    /// Limits for the past: number of steps and bytes.
    pub max_steps: usize,
    pub max_memory: usize,
}

/// A state and the edit between it and the state next to it on the way to the present.
struct Step<S> {
    label: String,
    snapshot: Arc<S>,
    state: u64,
    weight: usize,
}

impl<S: Snapshot> History<S> {
    /// Starts with a saved state.
    pub fn new(present: S) -> Self {
        Self {
            present: Arc::new(present),
            state: 0,
            past: VecDeque::new(),
            future: Vec::new(),
            open: None,
            revision: 0,
            saved: Some(0),
            max_steps: 1000,
            max_memory: 1 << 30,
        }
    }

    pub fn present(&self) -> &Arc<S> {
        &self.present
    }

    /// Changes with every edit, undo and redo.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Identifies the present state, also after going back to it. Remember it when saving starts, for
    /// [`History::mark_saved`].
    pub fn state(&self) -> u64 {
        self.state
    }

    pub fn mark_saved(&mut self, state: u64) {
        self.saved = Some(state);
    }

    pub fn is_modified(&self) -> bool {
        self.saved != Some(self.state)
    }

    /// Changes the present. `tag` joins it to the previous edit if that had the same tag, as during a drag.
    pub fn edit<R>(&mut self, label: &str, tag: Option<u64>, change: impl FnOnce(&mut S) -> R) -> R {
        let joins = tag.is_some() && tag == self.open;
        let before = (!joins).then(|| self.present.clone());
        let result = change(Arc::make_mut(&mut self.present));
        self.revision += 1;
        if let Some(before) = before {
            let weight = before.weight(&self.present);
            self.past.push_back(Step {
                label: label.to_owned(),
                snapshot: before,
                state: self.state,
                weight,
            });
            self.trim();
        }
        self.state = self.revision;
        self.future.clear();
        self.open = tag;
        result
    }

    /// Changes the present without a step of its own, for things that undo should not visit, like a selection.
    pub fn amend<R>(&mut self, change: impl FnOnce(&mut S) -> R) -> R {
        change(Arc::make_mut(&mut self.present))
    }

    /// Forgets the oldest steps until the limits are met. The latest step always stays.
    fn trim(&mut self) {
        let mut weight: usize = self.past.iter().map(|step| step.weight).sum();
        while self.past.len() > 1 && (self.past.len() > self.max_steps || weight > self.max_memory) {
            weight -= self.past.pop_front().map_or(0, |step| step.weight);
        }
    }

    /// The tag that would join the next edit to the last one.
    pub fn open_tag(&self) -> Option<u64> {
        self.open
    }

    /// Ends a run of joined edits.
    pub fn seal(&mut self) {
        self.open = None;
    }

    /// What undo would undo, latest first.
    pub fn undo_labels(&self) -> impl Iterator<Item = &str> {
        self.past.iter().rev().map(|step| step.label.as_str())
    }

    /// What redo would redo, next first.
    pub fn redo_labels(&self) -> impl Iterator<Item = &str> {
        self.future.iter().rev().map(|step| step.label.as_str())
    }

    pub fn undo(&mut self) -> bool {
        let Some(step) = self.past.pop_back() else { return false };
        let step = self.switch(step);
        self.future.push(step);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(step) = self.future.pop() else { return false };
        let step = self.switch(step);
        self.past.push_back(step);
        true
    }

    /// Makes a step's state the present and returns the step in the other direction.
    fn switch(&mut self, mut step: Step<S>) -> Step<S> {
        if !step.snapshot.is_restored(&self.present) {
            Arc::make_mut(&mut step.snapshot).restore(&self.present);
        }
        std::mem::swap(&mut self.present, &mut step.snapshot);
        std::mem::swap(&mut self.state, &mut step.state);
        step.weight = step.snapshot.weight(&self.present);
        self.open = None;
        self.revision += 1;
        step
    }
}

impl Snapshot for Document {
    fn weight(&self, newer: &Self) -> usize {
        // Meshes and painting move between objects, so all that is still in use has to be known.
        let kept: HashSet<u64> = if self.objects.is_same(&newer.objects) {
            HashSet::new()
        } else {
            newer
                .objects
                .iter()
                .flat_map(|o| o.parts.iter())
                .flat_map(|p| blocks(p))
                .map(|(key, _)| key)
                .collect()
        };
        let is_gone = |o: &&Arc<Object>| !newer.objects.get(o.id).is_some_and(|n| Arc::ptr_eq(n, o));
        let mut weight = size_of::<Self>();
        if self.objects.is_same(&newer.objects) {
            return weight;
        }
        for object in self.objects.iter().filter(is_gone) {
            weight += size_of::<Object>() + size_of_val(&**object.layer_heights);
            for part in &object.parts {
                weight += size_of::<Part>();
                weight +=
                    blocks(part).filter(|(key, _)| !kept.contains(key)).map(|(_, size)| size).sum::<usize>();
            }
        }
        weight
    }

    fn restore(&mut self, newer: &Self) {
        self.reserve_ids(newer);
    }

    fn is_restored(&self, newer: &Self) -> bool {
        self.has_reserved_ids(newer)
    }
}

/// The large blocks of memory of a part.
fn blocks(part: &Part) -> impl Iterator<Item = (u64, usize)> {
    let mesh = &part.mesh;
    let size = size_of_val(mesh.vertices()) + size_of_val(mesh.triangles());
    let paint = part.paint.all().map(|p| (p.version(), p.memory()));
    std::iter::once((mesh.version(), size)).chain(paint)
}
