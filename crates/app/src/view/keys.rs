//! Between egui's keys and the notation of [`Shortcuts`](crate::state::command::Shortcuts): "cmd+shift+S".

use egui::{Context, Event, Key, Modifiers};

fn name(key: Key) -> &'static str {
    match key {
        Key::Backspace | Key::Delete => "delete",
        Key::Comma => ",",
        Key::OpenBracket => "[",
        Key::CloseBracket => "]",
        Key::Questionmark => "?",
        Key::Enter => "enter",
        Key::Period => ".",
        Key::Slash => "/",
        Key::Semicolon => ";",
        Key::Minus => "-",
        Key::Equals => "=",
        key => key.name(),
    }
}

pub fn write(modifiers: Modifiers, key: Key) -> String {
    let mut keys = String::new();
    if modifiers.command {
        keys += "cmd+";
    }
    if modifiers.alt {
        keys += "alt+";
    }
    // "?" is already a shifted key.
    if modifiers.shift && key != Key::Questionmark {
        keys += "shift+";
    }
    keys + name(key)
}

/// Whether a key can be a shortcut. The others move the focus, close things or belong to text.
fn is_free(key: Key) -> bool {
    !matches!(
        key,
        Key::Tab
            | Key::Escape
            | Key::Enter
            | Key::Space
            | Key::ArrowUp
            | Key::ArrowDown
            | Key::ArrowLeft
            | Key::ArrowRight
            | Key::F1
            | Key::F6
    )
}

/// Keys pressed in this frame. While a text field has the focus only those with a modifier count, and not the ones that
/// edit text.
pub fn pressed(ctx: &Context, typing: bool) -> Vec<String> {
    ctx.input(|i| {
        i.events
            .iter()
            .filter_map(|event| match event {
                Event::Key { key, pressed: true, repeat: false, modifiers, .. } if is_free(*key) => {
                    let edits = matches!(key, Key::A | Key::C | Key::V | Key::X | Key::Z | Key::Y);
                    let allowed =
                        !typing || modifiers.command && !edits && write(Modifiers::NONE, *key) != "delete";
                    allowed.then(|| write(*modifiers, *key))
                }
                // The platform layer turns these keys into clipboard events.
                Event::Copy if !typing => Some("cmd+C".into()),
                Event::Paste(_) if !typing => Some("cmd+V".into()),
                _ => None,
            })
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::command::{Command, Shortcuts};

    #[test]
    fn events_find_their_commands() {
        let shortcuts = Shortcuts::new(Default::default());
        let cmd = Modifiers::COMMAND;
        for (modifiers, key, command) in [
            (cmd, Key::S, Command::Save),
            (cmd | Modifiers::SHIFT, Key::S, Command::SaveAs),
            (Modifiers::NONE, Key::Backspace, Command::Delete),
            (Modifiers::SHIFT, Key::Questionmark, Command::Shortcuts),
            (cmd, Key::Comma, Command::Preferences),
            (cmd, Key::Num0, Command::ViewDefault),
            (Modifiers::NONE, Key::CloseBracket, Command::NextPlate),
        ] {
            assert_eq!(shortcuts.command(&write(modifiers, key)), Some(command), "{}", write(modifiers, key));
        }
    }
}
