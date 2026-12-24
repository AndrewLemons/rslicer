use std::sync::Arc;

/// Undo and redo over immutable snapshots. Cloning `T` must be cheap.
pub struct History<T> {
    present: Arc<T>,
    past: Vec<(String, Arc<T>)>,
    future: Vec<(String, Arc<T>)>,
    /// Edits with the same tag in a row are one step.
    open: Option<u64>,
    revision: u64,
}

const DEPTH: usize = 200;

impl<T: Clone> History<T> {
    pub fn new(present: T) -> Self {
        Self { present: Arc::new(present), past: Vec::new(), future: Vec::new(), open: None, revision: 0 }
    }

    pub fn present(&self) -> &Arc<T> {
        &self.present
    }

    /// Changes with every edit, undo and redo.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Changes the present. `tag` joins it to the previous edit if that had the same tag, as during a drag.
    pub fn edit<R>(&mut self, label: &str, tag: Option<u64>, change: impl FnOnce(&mut T) -> R) -> R {
        let before = self.present.clone();
        let result = change(Arc::make_mut(&mut self.present));
        if tag.is_none() || tag != self.open {
            self.past.push((label.to_owned(), before));
            if self.past.len() > DEPTH {
                self.past.remove(0);
            }
        }
        self.future.clear();
        self.open = tag;
        self.revision += 1;
        result
    }

    /// The tag that would join the next edit to the last one.
    pub fn open_tag(&self) -> Option<u64> {
        self.open
    }

    /// Ends a run of joined edits.
    pub fn seal(&mut self) {
        self.open = None;
    }

    /// What undo would undo.
    pub fn undo_label(&self) -> Option<&str> {
        self.past.last().map(|(label, _)| label.as_str())
    }

    pub fn redo_label(&self) -> Option<&str> {
        self.future.last().map(|(label, _)| label.as_str())
    }

    pub fn undo(&mut self) -> bool {
        Self::step(&mut self.past, &mut self.future, &mut self.present, &mut self.open, &mut self.revision)
    }

    pub fn redo(&mut self) -> bool {
        Self::step(&mut self.future, &mut self.past, &mut self.present, &mut self.open, &mut self.revision)
    }

    fn step(
        from: &mut Vec<(String, Arc<T>)>,
        to: &mut Vec<(String, Arc<T>)>,
        present: &mut Arc<T>,
        open: &mut Option<u64>,
        revision: &mut u64,
    ) -> bool {
        let Some((label, snapshot)) = from.pop() else { return false };
        to.push((label, std::mem::replace(present, snapshot)));
        *open = None;
        *revision += 1;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undo_and_redo_walk_the_same_path() {
        let mut h = History::new(0);
        h.edit("One", None, |v| *v = 1);
        h.edit("Two", None, |v| *v = 2);
        assert_eq!(h.undo_label(), Some("Two"));
        assert!(h.undo() && h.undo() && !h.undo());
        assert_eq!((**h.present(), h.redo_label()), (0, Some("One")));
        assert!(h.redo());
        assert_eq!(**h.present(), 1);
        h.edit("Three", None, |v| *v = 3);
        assert!(!h.redo(), "a new edit ends the redo path");
    }

    #[test]
    fn a_drag_is_one_step() {
        let mut h = History::new(0);
        for i in 1..50 {
            h.edit("Move", Some(7), |v| *v = i);
        }
        h.seal();
        h.edit("Move", Some(7), |v| *v = 99);
        assert!(h.undo());
        assert_eq!(**h.present(), 49);
        assert!(h.undo());
        assert_eq!(**h.present(), 0);
    }

    #[test]
    fn unlabelled_growth_is_bounded() {
        let mut h = History::new(0);
        for i in 0..1000 {
            h.edit("Edit", None, |v| *v = i);
        }
        assert_eq!(h.past.len(), DEPTH);
    }
}
