//! Placing what is on a plate: arranging, filling it with copies and turning objects to their best side.

use rslicer_arrange::orient::Prefer;

use super::*;

/// How plates are arranged and objects turned.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Spread {
    /// Between objects, in mm. `None` for as much as their brims and supports need.
    pub spacing: Option<f64>,
    /// Turns objects where that saves room.
    pub turns: bool,
    /// Turns the long side of objects along Y, for printers that move the bed.
    pub along_y: bool,
    pub prefer: Prefer,
    /// Runs in a row are one step to undo.
    tag: u64,
}

impl Default for Spread {
    fn default() -> Self {
        Self { spacing: None, turns: false, along_y: false, prefer: Prefer::LeastArea, tag: 0 }
    }
}

/// Where a fixed distance starts.
const SPACING: f64 = 5.0;

impl Workspace {
    pub fn spread(&self) -> Spread {
        self.spread
    }

    /// Changes how to arrange or turn the next time.
    pub fn respread(&mut self, change: impl FnOnce(&mut Spread)) {
        change(&mut self.spread);
        self.spread.spacing =
            self.spread.spacing.map(|mm| if mm.is_finite() { mm.max(0.0) } else { SPACING });
    }

    pub fn spread_again(&mut self) {
        match self.tool {
            Tool::Arrange => self.arrange(),
            Tool::Orient => self.orient(),
            _ => {}
        }
    }

    /// Whether the distance between objects follows from what they need, or is the user's.
    pub fn space_by_need(&mut self, is_on: bool) {
        self.respread(|spread| spread.spacing = (!is_on).then_some(SPACING));
    }

    /// Does it, and shows what can be changed about it.
    pub(super) fn open_spread(&mut self, tool: Tool) {
        self.seal();
        self.spread.tag = self.history.revision() | 1 << 61;
        if self.tool != tool {
            self.pick_tool(tool);
        }
        self.spread_again();
    }

    fn spread_tag(&self) -> Option<u64> {
        matches!(self.tool, Tool::Arrange | Tool::Orient).then_some(self.spread.tag)
    }

    /// Whether the plate may not be changed, which the user is told.
    fn is_locked(&mut self) -> bool {
        let is_locked = self.document().plate(self.plate).is_some_and(|plate| plate.locked);
        if is_locked {
            self.fail("This plate is locked.");
        }
        is_locked
    }

    pub(super) fn arrange(&mut self) {
        if self.is_locked() {
            return;
        }
        let (engine, job, spread) = (self.engine.clone(), self.job(self.plate), self.spread);
        self.jobs.start(JobKey::Arrange, "Arranging", move |ctx| {
            let places = engine.guarded(ctx, |ctx| engine::place::arrange(&job, &spread, ctx));
            Done::Arranged(job, places)
        });
    }

    pub(super) fn arranged(&mut self, plate: PlateId, places: &[(InstanceId, DAffine3)]) {
        let total = self.document().on_plate(plate).count();
        let left = total.saturating_sub(places.len());
        self.edit("Arrange", self.spread_tag(), |d| {
            for (id, transform) in places {
                if let Some(copy) = d.instance_mut(*id) {
                    copy.transform = *transform;
                }
            }
        });
        if left > 0 {
            let text = format!("{left} of {total} do not fit on this plate. Move them to another one.");
            self.note(NoteKind::Error, text, None);
        }
    }

    pub(super) fn fill_plate(&mut self) {
        let Some(like) = self.selected().next() else { return };
        if self.is_locked() {
            return;
        }
        let (engine, job, spread) = (self.engine.clone(), self.job(self.plate), self.spread);
        self.jobs.start(JobKey::Arrange, "Filling the plate", move |ctx| {
            let places =
                engine.guarded(ctx, |ctx| engine::place::fill(&job, like, files::MANY_COPIES, &spread, ctx));
            Done::Filled(job, like, places)
        });
    }

    pub(super) fn put_copies(&mut self, like: InstanceId, places: Vec<DAffine3>) {
        let Some((object, copy)) = self.document().instance(like) else { return };
        let (object, copy, count) = (object.id, Instance::clone(copy), places.len());
        if count == 0 {
            return self.note(NoteKind::Info, "There is no room for another copy", None);
        }
        let copies = places.into_iter().map(|transform| Instance { transform, ..copy.clone() });
        let copies: Vec<_> = copies.collect();
        self.edit("Fill plate", None, |d| d.add_instances(object, copies));
        let text = if count == 1 { "Added a copy".into() } else { format!("Added {count} copies") };
        self.note(NoteKind::Info, text, Some(NoteAction::Undo));
    }

    /// Copies of the same object may stand differently, so each is judged by itself.
    fn orient(&mut self) {
        let mut ids: Vec<_> = self.selected().collect();
        if ids.is_empty() {
            ids = self.document().on_plate(self.plate).map(|(_, copy)| copy.id).collect();
        }
        let (engine, job, prefer) = (self.engine.clone(), self.job(self.plate), self.spread.prefer);
        self.jobs.start(JobKey::Orient, "Orienting", move |ctx| {
            let copies = ids.iter().filter_map(|id| job.document.instance(*id));
            let cooling = engine::place::cooling(&job.config);
            let turns = engine.guarded(ctx, |ctx| {
                let turn = |(object, copy): (&Arc<Object>, &Arc<Instance>)| {
                    let angle = job.number(Some(object), keys::SUPPORT_THRESHOLD_ANGLE);
                    Ok((copy.id, engine::place::orient(object, copy, angle, cooling, prefer, ctx)?))
                };
                copies.map(turn).collect()
            });
            Done::Oriented(job, turns)
        });
    }

    pub(super) fn oriented(&mut self, before: &Document, mut turns: Vec<(InstanceId, glam::DQuat)>) {
        let count = turns.len();
        turns.retain(|(id, _)| {
            let same = |old, new| is_unmoved(old, new);
            before.instance(*id).zip(self.document().instance(*id)).is_some_and(|(a, b)| same(a, b))
        });
        if turns.len() < count {
            self.note(NoteKind::Info, "What changed in the meantime was not turned", None);
        }
        if turns.is_empty() {
            return;
        }
        self.edit("Orient", self.spread_tag(), |d| {
            for (id, rotation) in turns {
                d.edit_instances(&[id], |object, copy| {
                    let center = object.bounds(&copy.transform).center();
                    copy.transform = edit::about(center, DMat3::from_quat(rotation)) * copy.transform;
                    object.rest(&mut copy.transform);
                });
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{settle, workspace};
    use super::*;

    #[test]
    fn arranging_again_with_other_wishes_is_one_step() {
        let mut w = workspace();
        w.run(Command::AddCube);
        w.run(Command::AddCube);
        let before = w.document().clone();
        w.run(Command::Arrange);
        assert_eq!(w.tool, Tool::Arrange, "its options are on show");
        settle(&mut w);
        let gap = |w: &Workspace| {
            let all: Vec<_> =
                w.document().instances().map(|(_, copy)| w.world_bounds(copy).center()).collect();
            all[0].distance(all[1])
        };
        let was = w.document().clone();
        w.respread(|spread| spread.spacing = Some(5.0));
        settle(&mut w);
        assert!(Arc::ptr_eq(w.document(), &was), "nothing moves before it is asked for");
        w.spread_again();
        settle(&mut w);
        let near = gap(&w);
        w.respread(|spread| spread.spacing = Some(40.0));
        w.spread_again();
        settle(&mut w);
        assert!((gap(&w) - near - 35.0).abs() < 1.0, "{near} {}", gap(&w));
        w.undo();
        let place = |d: &Document| d.instances().map(|(_, copy)| copy.transform).collect::<Vec<_>>();
        assert_eq!(place(w.document()), place(&before));
        w.run(Command::Arrange);
        assert_eq!(w.tool, Tool::Arrange, "it does it once more instead of closing");
    }

    #[test]
    fn a_fix_opens_no_tool() {
        let mut w = workspace();
        w.run(Command::AddCube);
        w.arrange();
        settle(&mut w);
        assert_eq!(w.tool, Tool::Select);
    }
}
