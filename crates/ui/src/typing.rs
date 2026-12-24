//! What is typed counts before anything that is done next.
//!
//! Fields hand over their text when they lose the focus. A click on a button, or a shortcut, would act before that, on the
//! old value: buttons may be drawn earlier in a frame than the field, and shortcuts leave the focus where it is. So the
//! first such event ends the typing, and arrives itself one frame later.

use egui::{Context, Event, Id, Key, Modifiers, RawInput, Rect};

#[derive(Default)]
pub(crate) struct FinishTyping {
    held: Vec<Event>,
}

/// Whether a key does something to the text that is being typed, rather than to the application.
pub fn edits_text(modifiers: Modifiers, key: Key) -> bool {
    let is_edit = matches!(
        key,
        Key::A
            | Key::C
            | Key::V
            | Key::X
            | Key::Y
            | Key::Z
            | Key::Backspace
            | Key::Delete
            | Key::Home
            | Key::End
    ) || matches!(key, Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight);
    !modifiers.command || is_edit
}

/// Takes the focus from a text field, which hands over what was typed while it is drawn next. Returns whether there was
/// one.
pub fn finish_typing(ctx: &Context) -> bool {
    let field = ctx.memory(|m| m.focused()).filter(|_| ctx.text_edit_focused());
    if let Some(field) = field {
        ctx.memory_mut(|m| m.surrender_focus(field));
        ctx.request_repaint();
    }
    field.is_some()
}

/// Text that is not handed over yet, kept under the id of its field.
#[derive(Clone, Default)]
pub struct Draft(pub String);

/// Gives up what is being typed, because what it was for is gone.
pub fn drop_typing(ctx: &Context) {
    finish_typing(ctx);
    ctx.data_mut(|d| {
        d.remove_by_type::<Draft>();
        d.remove_by_type::<crate::widgets::Edit>();
    });
}

fn ends_typing(event: &Event, field: Id, place: Rect) -> bool {
    match event {
        Event::PointerButton { pos, pressed: true, .. } => !place.contains(*pos),
        Event::Key { key, pressed: true, modifiers, .. } => !edits_text(*modifiers, *key),
        Event::AccessKitActionRequest(request) => request.target_node != field.accesskit_id(),
        _ => false,
    }
}

impl egui::Plugin for FinishTyping {
    fn debug_name(&self) -> &'static str {
        "finish typing"
    }

    fn input_hook(&mut self, ctx: &Context, input: &mut RawInput) {
        if !self.held.is_empty() {
            // Not again, even if a field took the focus back.
            input.events.splice(0..0, std::mem::take(&mut self.held));
            return;
        }
        let field = ctx.memory(|m| m.focused()).filter(|_| ctx.text_edit_focused());
        let Some((field, place)) = field.and_then(|id| Some((id, ctx.read_response(id)?.rect))) else {
            return;
        };
        if let Some(at) = input.events.iter().position(|event| ends_typing(event, field, place)) {
            self.held = input.events.split_off(at);
            finish_typing(ctx);
        }
    }
}
