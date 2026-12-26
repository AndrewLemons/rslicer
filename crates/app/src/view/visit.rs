//! Keyboard focus follows what opens and closes.

use egui::{Id, Response, Ui};

/// Takes the focus into a page or sheet when it opens, and back to where it was when it closes.
#[derive(Default)]
pub struct Visit {
    /// What is open, and the button that leads out of it.
    open: Option<(Id, Id)>,
    /// What had the focus before.
    before: Option<Id>,
}

impl Visit {
    /// Call it once `page` is drawn. `focused` is what had the focus before that, and `way_out` closes the page.
    pub fn enter(&mut self, ui: &Ui, page: Id, focused: Option<Id>, way_out: &Response) {
        if self.open.is_some_and(|(open, _)| open == page) {
            return;
        }
        if self.open.is_none() {
            self.before = focused;
        }
        // Unless a field in it has asked for the focus already.
        if ui.memory(|m| m.focused()) == focused {
            way_out.request_focus();
        }
        self.open = Some((page, way_out.id));
    }

    /// Call it while nothing is open.
    pub fn leave(&mut self, ui: &Ui) {
        let Some((_, way_out)) = self.open.take() else { return };
        let before = self.before.take().filter(|id| ui.ctx().read_response(*id).is_some());
        ui.memory_mut(|m| match (m.focused(), before) {
            (Some(now), Some(before)) if now == way_out => m.request_focus(before),
            (None, Some(before)) => m.request_focus(before),
            (Some(now), None) if now == way_out => m.surrender_focus(way_out),
            _ => {}
        });
    }
}
