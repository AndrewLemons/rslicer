//! Filaments for the colours of a model that was just added. The model changes with every choice, so that the viewport shows
//! what comes out.

use super::*;
use crate::engine::{Coloring, Tint};

/// As many colours as a model can be reduced to.
pub const MOST_COLORS: usize = 16;

pub struct Matching {
    pub name: String,
    coloring: Arc<Coloring>,
    /// The filament slot of each colour.
    slots: Vec<usize>,
    pub most: usize,
    /// The objects in the document, in the order of the file.
    objects: Vec<ObjectId>,
}

impl Matching {
    pub(super) fn new(name: String, coloring: Coloring, w: &Workspace) -> Self {
        let slots = coloring.nearest(&w.filament_colors());
        Self { name, coloring: coloring.into(), slots, most: engine::open::FEW_COLORS, objects: Vec::new() }
    }

    pub(super) fn of(self, objects: Vec<ObjectId>) -> Self {
        Self { objects, ..self }
    }

    pub(super) fn objects(&self) -> Vec<Object> {
        self.coloring.apply(&self.slots)
    }

    /// Each colour with its filament slot.
    pub fn colors(&self) -> impl ExactSizeIterator<Item = (Tint, usize)> + '_ {
        self.coloring.colors.iter().copied().zip(self.slots.iter().copied())
    }

    /// Whether the number of colours is a matter of choice.
    pub fn can_vary(&self) -> bool {
        self.coloring.can_vary()
    }
}

impl Workspace {
    pub fn match_color(&mut self, color: usize, slot: usize) {
        self.rematch(|slots, _| slots[color] = slot);
    }

    /// Gives each colour the filament that is most like it.
    pub fn match_nearest(&mut self) {
        let filaments = self.filament_colors();
        self.rematch(|slots, coloring| *slots = coloring.nearest(&filaments));
    }

    /// Adds filaments in the colours of the model, like the first one but for the colour. Colours that are there already are
    /// used.
    pub fn match_new(&mut self) {
        let Some(matching) = &self.matching else { return };
        let mut filaments = self.filament_colors();
        let Some(like) = self.presets().filaments.first().map(|f| f.preset.clone()) else { return };
        let had = filaments.len();
        let mut slots = Vec::new();
        for (tint, nearest) in matching.colors() {
            slots.push(match tint.exact(&filaments[..had]) {
                Some(slot) => slot,
                None if filaments.len() < usize::from(rslicer_mesh::MAX_STATE) => {
                    filaments.push(tint.color);
                    filaments.len() - 1
                }
                None => nearest,
            });
        }
        if filaments.len() > had {
            self.edit_project("Add filaments", None, |project| {
                for color in &filaments[had..] {
                    project.add_filament(like.clone().into());
                    project.set_color(project.presets.filaments.len() - 1, *color);
                }
            });
            self.remember();
        }
        self.rematch(|old, _| *old = slots);
    }

    /// Reduces the model to another number of colours.
    pub fn match_count(&mut self, most: usize) {
        let Some(matching) = &mut self.matching else { return };
        let most = most.clamp(2, MOST_COLORS);
        if matching.most == most || !matching.can_vary() {
            return;
        }
        matching.most = most;
        let coloring = matching.coloring.clone();
        let engine = self.engine.clone();
        self.jobs.start(JobKey::Load, "Finding colours", move |ctx| {
            Done::Recolored(engine.guarded(ctx, |ctx| coloring.with_colors(most, ctx)))
        });
    }

    pub(super) fn recolored(&mut self, coloring: Coloring) {
        let filaments = self.filament_colors();
        if let Some(matching) = &mut self.matching {
            matching.slots = coloring.nearest(&filaments);
            matching.coloring = coloring.into();
            self.rematch(|_, _| {});
        }
    }

    fn rematch(&mut self, change: impl FnOnce(&mut Vec<usize>, &Coloring)) {
        let Some(matching) = &mut self.matching else { return };
        change(&mut matching.slots, &matching.coloring);
        let (painted, ids) = (matching.objects(), matching.objects.clone());
        self.edit("Match colours", None, |d| {
            for (id, from) in ids.into_iter().zip(painted) {
                let Some(object) = d.object_mut(id) else { continue };
                object.set_filament(from.filament());
                let mut parts = from.parts.iter();
                object.parts.edit_where(
                    |_| true,
                    |part| {
                        // Parts may have been added, but only at the end of their kind.
                        let Some(from) = parts.next().filter(|p| p.mesh.is_same(&part.mesh)) else { return };
                        part.set_filament(from.filament());
                        part.paint.color = from.paint.color.clone();
                    },
                );
            }
        });
    }

    /// The panel closes when nothing is left that it is about.
    pub(super) fn sync_matching(&mut self) {
        let document = self.document();
        if self.matching.as_ref().is_some_and(|m| m.objects.iter().all(|id| document.object(*id).is_none())) {
            self.matching = None;
        }
    }
}
