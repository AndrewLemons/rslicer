//! The Tab key goes through controls as they are read.
//!
//! egui takes the order in which controls are drawn. Rows that are filled from their right end, so that what is at the left
//! gets the rest of the room, would be gone through backwards. Here every run of controls beside each other goes from left to
//! right, and everything else stays as it is drawn.

use egui::{Id, Key, Rect, Ui};

#[derive(Default)]
pub(crate) struct ReadingOrder;

/// `drawn` with each row from left to right. A row is made of controls that follow each other at the same height.
fn read(drawn: impl Iterator<Item = (Id, Rect)>) -> Vec<Id> {
    let mut all: Vec<(Id, Rect)> = drawn.collect();
    let mut start = 0;
    while start < all.len() {
        let first = all[start].1;
        let is_beside = |one: &(Id, Rect)| {
            let common = first.y_range().intersection(one.1.y_range()).span();
            // Something tall, such as the edge of a panel, is beside everything.
            common > 0.5 * first.height().max(one.1.height()).min(2.0 * first.height().min(one.1.height()))
        };
        let end = start + all[start..].iter().take_while(|one| is_beside(one)).count().max(1);
        all[start..end].sort_by(|(_, a), (_, b)| a.left().total_cmp(&b.left()));
        start = end;
    }
    all.into_iter().map(|(id, _)| id).collect()
}

impl egui::Plugin for ReadingOrder {
    fn debug_name(&self) -> &'static str {
        "reading order"
    }

    /// Whoever asks first gets the focus first, so all that were there in the last frame ask again in their order.
    fn on_begin_pass(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx();
        if !ctx.input(|i| i.key_pressed(Key::Tab)) {
            return;
        }
        // Nothing below a dialog takes the focus.
        let layers: Vec<_> =
            ctx.memory(|m| m.layer_ids().filter(|layer| m.allows_interaction(*layer)).collect());
        let mut order = Vec::new();
        for layer in layers {
            let ids = ctx.viewport(|viewport| {
                let all = viewport.prev_pass.widgets.get_layer(layer);
                let all = all.filter(|widget| widget.enabled && widget.sense.is_focusable());
                read(all.map(|widget| (widget.id, widget.rect)))
            });
            order.extend(ids.into_iter().map(|id| (id, layer)));
        }
        ctx.memory_mut(|m| {
            // After the last one it goes on with the first.
            let first = order.first().copied();
            for (id, layer) in order.into_iter().chain(first) {
                m.interested_in_focus(id, layer);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use egui::{Event, Modifiers, RawInput, Sense, pos2, vec2};

    use super::*;

    /// Two buttons that are drawn from the right, one below, and something tall beside all of them.
    fn frame(ctx: &egui::Context, key: Option<Modifiers>) -> Option<Id> {
        let event = |modifiers| Event::Key {
            key: Key::Tab,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        let input = RawInput { events: key.map(event).into_iter().collect(), ..RawInput::default() };
        let output = ctx.run_ui(input, |ui| {
            for (name, x, y, height) in [
                ("c", 60.0, 0.0, 24.0),
                ("b", 30.0, 2.0, 20.0),
                ("d", 0.0, 40.0, 24.0),
                ("e", 90.0, 0.0, 200.0),
            ] {
                let rect = Rect::from_min_size(pos2(x, y), vec2(24.0, height));
                ui.interact(rect, Id::unique(name), Sense::click());
            }
        });
        output.drop_without_applying_deltas();
        ctx.memory(|m| m.focused())
    }

    #[test]
    fn rows_are_read_from_the_left_whatever_is_drawn_first() {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        frame(&ctx, None);
        for expected in ["b", "c", "d", "e", "b"] {
            assert_eq!(frame(&ctx, Some(Modifiers::NONE)), Some(Id::unique(expected)));
        }
        frame(&ctx, Some(Modifiers::NONE));
        for expected in ["b", "e"] {
            frame(&ctx, Some(Modifiers::SHIFT));
            assert_eq!(frame(&ctx, None), Some(Id::unique(expected)), "backwards");
        }
    }
}
