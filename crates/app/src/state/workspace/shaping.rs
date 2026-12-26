//! Changing meshes: repair, fewer triangles, joining and subtracting. All of it happens on workers.

use rslicer_mesh::{BooleanOp, Monitor, RepairReport, Simplify};
use rslicer_model::edit::EditError;

use super::objects::copies_of;
use super::*;
use crate::engine::with_monitor;

/// What a worker made of some objects.
pub(super) struct Shaped {
    label: &'static str,
    /// See [`History::edit`].
    tag: Option<u64>,
    /// The objects as they were, to notice if they changed since.
    from: Vec<Arc<Object>>,
    made: Result<Made, EngineError>,
}

pub(super) struct Made {
    /// For each object, what takes its place.
    pub objects: Vec<Vec<Object>>,
    /// Goes instead of these copies of the objects.
    pub joined: Option<(Vec<InstanceId>, Object)>,
    pub note: Option<(NoteKind, String)>,
}

impl Made {
    fn objects(objects: Vec<Vec<Object>>) -> Self {
        Self { objects, joined: None, note: None }
    }
}

/// How far to simplify.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Thinning {
    /// Down to a part of the triangles, instead of up to a deviation.
    pub by_count: bool,
    /// In mm.
    pub deviation: f64,
    pub percent: f64,
}

/// What to do with the solids or objects that are selected.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Fusion {
    pub op: BooleanOp,
    /// The one that the others are taken from, by position.
    pub base: usize,
}

impl Default for Fusion {
    fn default() -> Self {
        Self { op: BooleanOp::Union, base: 0 }
    }
}

/// An object being simplified. The document follows the settings, and the object as it was is kept until the tool closes.
pub struct Draft {
    pub object: ObjectId,
    original: Arc<Object>,
    /// As this last left it.
    current: Arc<Object>,
    pub thinning: Thinning,
    tag: u64,
}

impl Draft {
    /// Triangles before and now.
    pub fn triangles(&self) -> [usize; 2] {
        [&self.original, &self.current].map(|object| triangles(object))
    }

    /// What was painted on the object belongs to triangles that are gone.
    pub fn loses_paint(&self) -> bool {
        self.original.solids().any(|part| part.paint.all().iter().any(|paint| !paint.is_empty()))
    }
}

fn triangles(object: &Object) -> usize {
    object.solids().map(|p| p.mesh.triangles().len()).sum()
}

impl From<EditError> for EngineError {
    fn from(error: EditError) -> Self {
        if let EditError::Mesh(rslicer_mesh::MeshError::Cancelled) = error {
            return crate::jobs::Cancelled.into();
        }
        Self::Other(sentence(error.to_string()))
    }
}

impl Workspace {
    /// Runs an operation on objects as they are now.
    pub(super) fn shape(
        &mut self,
        label: &'static str,
        doing: &str,
        tag: Option<u64>,
        objects: &[ObjectId],
        work: impl FnOnce(&[Arc<Object>], Monitor) -> Result<Made, EditError> + Send + 'static,
    ) {
        let from: Vec<_> = objects.iter().filter_map(|id| self.document().object(*id).cloned()).collect();
        if from.is_empty() {
            return;
        }
        let engine = self.engine.clone();
        self.jobs.start(JobKey::Shape, doing, move |ctx| {
            let made = engine.guarded(ctx, |ctx| {
                let made = with_monitor(ctx, |monitor| work(&from, monitor))?;
                for part in made.objects.iter().flatten().flat_map(|o| &o.parts) {
                    ctx.check()?;
                    part.mesh.hull();
                    crate::state::picking::warm(&part.mesh);
                }
                Ok(made)
            });
            Done::Shaped(Shaped { label, tag, from, made })
        });
    }

    pub(super) fn shaped(&mut self, Shaped { label, tag, from, made }: Shaped) {
        let made = match made {
            Ok(made) => made,
            Err(EngineError::Cancelled(_)) => return,
            Err(error) => return self.fail(error.to_string()),
        };
        let is_current =
            |old: &Arc<Object>| self.document().object(old.id).is_some_and(|o| Arc::ptr_eq(o, old));
        if !from.iter().all(is_current) {
            return self.fail(format!("{label}: the model changed in the meantime. Try again."));
        }
        if let Some((kind, text)) = made.note {
            self.note(kind, text, None);
        }
        if made.objects.is_empty() && made.joined.is_none() {
            return;
        }
        let ids = self.edit(label, tag, |d| {
            let mut ids: Vec<ObjectId> = Vec::new();
            for (old, new) in from.iter().zip(made.objects) {
                ids.extend(d.replace_object(old.id, new));
            }
            if let Some((gone, object)) = made.joined {
                d.remove_instances(|copy| gone.contains(&copy.id));
                let copies = copies_of(d, [object]);
                ids.extend(copies.first().and_then(|id| Some(d.instance(*id)?.0.id)));
            }
            ids
        });
        let copies = ids.iter().filter_map(|id| self.document().object(*id));
        let copies: Vec<_> = copies.flat_map(|o| o.instances.iter().map(|c| c.id)).collect();
        self.select(copies, false);
        if let Some(draft) = &mut self.draft
            && tag == Some(draft.tag)
            && let Some(object) = self.history.present().object(draft.object)
        {
            draft.current = object.clone();
        }
    }

    /// The selected objects, or all on the plate.
    fn chosen_objects(&self) -> Vec<ObjectId> {
        let chosen = self.selected_objects();
        if chosen.is_empty() {
            self.document()
                .on_plate(self.plate)
                .map(|(o, _)| o.id)
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect()
        } else {
            chosen
        }
    }

    pub fn repair(&mut self) {
        let objects = self.chosen_objects();
        self.shape("Repair", "Repairing", None, &objects, |objects, monitor| {
            let mut total = RepairReport::default();
            let mut made = Vec::new();
            let mut is_changed = false;
            for object in objects {
                let (object, reports) = match edit::repair(object, monitor)? {
                    Some(repaired) => {
                        is_changed = true;
                        repaired
                    }
                    None => (Object::clone(object), Vec::new()),
                };
                for (_, report) in reports {
                    total.welded_vertices += report.welded_vertices;
                    total.removed_triangles += report.removed_triangles;
                    total.flipped_triangles += report.flipped_triangles;
                    total.split_edges += report.split_edges;
                    total.filled_holes += report.filled_holes;
                    total.removed_shells += report.removed_shells;
                    total.reversed_shells += report.reversed_shells;
                }
                made.push(vec![object]);
            }
            if !is_changed {
                let note = Some((NoteKind::Info, "Nothing to repair: every surface is closed".into()));
                return Ok(Made { objects: Vec::new(), joined: None, note });
            }
            let note = Some((NoteKind::Success, repaired(&total)));
            Ok(Made { objects: made, joined: None, note })
        });
    }

    /// Cuts the negative parts out of the solids of objects.
    pub(super) fn carve(&mut self) {
        let objects = self.selected_objects();
        self.shape("Apply cut-outs", "Cutting out", None, &objects, |objects, monitor| {
            let carve = |object: &Arc<Object>| -> Result<_, EditError> {
                Ok(vec![edit::carve(object, monitor)?.unwrap_or_else(|| Object::clone(object))])
            };
            Ok(Made::objects(objects.iter().map(carve).collect::<Result<_, _>>()?))
        });
    }

    /// The things [`Workspace::combine`] can put together, by name: the solids of the one selected object, or else the
    /// selected objects.
    pub fn combinable(&self) -> Vec<String> {
        match self.selected_objects()[..] {
            [id] => {
                let solids = self.document().object(id).into_iter().flat_map(|o| o.solids());
                solids.map(|p| p.name.clone()).collect()
            }
            ref ids => ids.iter().filter_map(|id| Some(self.document().object(*id)?.name.clone())).collect(),
        }
    }

    pub fn fusion(&self) -> Fusion {
        let base = self.fusion.base.min(self.combinable().len().saturating_sub(1));
        Fusion { base, ..self.fusion }
    }

    pub fn set_fusion(&mut self, fusion: Fusion) {
        self.fusion = fusion;
    }

    /// Does what was chosen, and puts the tool away.
    pub fn fuse(&mut self) {
        let Fusion { op, base } = self.fusion();
        self.combine(op, base);
        self.put_tool_away();
    }

    /// Makes one body of several. For a difference, the others are taken away from `base`.
    pub fn combine(&mut self, op: BooleanOp, base: usize) {
        let ids = self.selected_objects();
        let label = match op {
            BooleanOp::Union => "Join",
            BooleanOp::Difference => "Subtract",
            BooleanOp::Intersection => "Keep the overlap",
        };
        let split = |mut all: Vec<PartId>, base: usize| {
            let base = all.remove(base.min(all.len() - 1));
            (vec![base], all)
        };
        if let [_] = ids[..] {
            self.shape(label, "Combining", None, &ids, move |objects, monitor| {
                let solids: Vec<_> = objects[0].solids().map(|p| p.id).collect();
                if solids.len() < 2 {
                    return Err(EditError::NothingToCombine);
                }
                let (first, second) = split(solids, base);
                let object = edit::boolean(&objects[0], op, &first, &second, monitor)?;
                Ok(Made::objects(vec![vec![object]]))
            });
            return;
        }
        // One copy of each: places are relative to plates, so only those on one plate can meet.
        let copies: Vec<InstanceId> = ids
            .iter()
            .filter_map(|id| {
                let mut copies = self.document().object(*id)?.instances.iter();
                Some(
                    copies.find(|c| self.selection.copies.contains(&c.id) && c.plate == Some(self.plate))?.id,
                )
            })
            .collect();
        if copies.len() < ids.len() {
            return self.fail("Only what is on the same plate can be combined.");
        }
        self.shape(label, "Combining", None, &ids, move |objects, monitor| {
            let mut placed: Vec<(&Object, &Instance)> = objects
                .iter()
                .zip(&copies)
                .filter_map(|(object, id)| Some((&**object, &**object.instances.get(*id)?)))
                .collect();
            if base < placed.len() {
                placed.swap(0, base);
            }
            let Some((name, count)) = placed.first().map(|(o, _)| (o.name.clone(), o.solids().count()))
            else {
                return Err(EditError::NothingToCombine);
            };
            // The first solids are those of the base, since parts keep their order.
            // In a document of its own, parts get numbers.
            let mut scratch = Document::default();
            let whole = scratch.insert(edit::assemble(&name, &placed)?);
            let whole = scratch.object(whole).ok_or(EditError::NothingToCombine)?;
            let mut first: Vec<_> = whole.solids().map(|p| p.id).collect();
            let second = first.split_off(count.min(first.len()));
            let object = edit::boolean(whole, op, &first, &second, monitor)?;
            Ok(Made { objects: Vec::new(), joined: Some((copies, object)), note: None })
        });
    }

    // ---- Simplifying ----

    /// Starts on the selected object. Returns false if there is none.
    pub(super) fn start_draft(&mut self) -> bool {
        let Some(object) = self.selected_objects().first().and_then(|id| self.document().object(*id)) else {
            return false;
        };
        let size = object.bounds(&DAffine3::IDENTITY).size().max_element();
        // Finer than what a nozzle can show.
        let deviation = (size / 2000.0).clamp(0.01, 0.05);
        let thinning =
            Thinning { by_count: false, deviation: (deviation * 1000.0).round() / 1000.0, percent: 50.0 };
        self.draft = Some(Draft {
            object: object.id,
            original: object.clone(),
            current: object.clone(),
            thinning,
            tag: self.history.revision() | 1 << 63,
        });
        self.thin(thinning);
        true
    }

    /// Simplifies the object again, starting from how it was.
    pub fn thin(&mut self, thinning: Thinning) {
        let Some(draft) = &mut self.draft else { return };
        draft.thinning = thinning;
        let (original, id, tag) = (draft.original.clone(), draft.object, draft.tag);
        self.shape("Simplify", "Simplifying", Some(tag), &[id], move |_, monitor| {
            let mut object = Object::clone(&original);
            for part in original.solids() {
                let limits = if thinning.by_count {
                    let count = part.mesh.triangles().len() as f64 * thinning.percent / 100.0;
                    Simplify { triangles: count as usize, ..Simplify::default() }
                } else {
                    // Parts can be scaled, and errors are of their meshes.
                    let scale = part.transform.matrix3.determinant().abs().cbrt().max(1e-9);
                    Simplify { triangles: 0, max_error: (thinning.deviation / scale).powi(2) as f32 }
                };
                object = edit::simplify(&object, part.id, limits, monitor)?;
            }
            Ok(Made::objects(vec![vec![object]]))
        });
    }

    /// Puts the object back as it was.
    pub fn drop_draft(&mut self) {
        self.jobs.cancel(JobKey::Shape);
        if let Some(draft) = self.draft.take()
            && !Arc::ptr_eq(&draft.original, &draft.current)
        {
            self.edit("Simplify", Some(draft.tag), |d| {
                d.replace_object(draft.object, [Object::clone(&draft.original)]);
            });
        }
        self.tool = Tool::Select;
    }

    /// The tool ends when something else happens to the object.
    pub(super) fn sync_draft(&mut self) {
        let Some(draft) = &self.draft else {
            if self.tool == Tool::Simplify {
                self.start_draft();
            }
            return;
        };
        let object = self.document().object(draft.object);
        if self.tool != Tool::Simplify || !object.is_some_and(|o| Arc::ptr_eq(o, &draft.current)) {
            self.draft = None;
            if self.tool == Tool::Simplify {
                self.tool = Tool::Select;
            }
        }
    }
}

/// What a repair did, in words.
fn repaired(report: &RepairReport) -> String {
    let done = [
        (report.filled_holes, "closed", "hole"),
        (report.welded_vertices, "joined", "loose corner"),
        (report.flipped_triangles, "turned over", "triangle"),
        (report.reversed_shells, "turned", "inside-out shell"),
        (report.removed_triangles, "removed", "needless triangle"),
        (report.removed_shells, "removed", "empty shell"),
        (report.split_edges, "matched", "edge"),
    ];
    let done = done.iter().filter(|(count, ..)| *count > 0);
    let done: Vec<_> = done.map(|(count, did, what)| format!("{did} {}", counted(*count, what))).collect();
    if done.is_empty() { "Repaired".into() } else { sentence(done.join(", ")) }
}
