//! Giving commands other keys, in the list of shortcuts or in the command palette.

use super::command::Command;
use super::workspace::Workspace;

/// The next keys that are pressed are for a command, and run none.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Recording {
    pub command: Command,
    /// Keys that another command has, and which one. The user decides who gets them.
    pub conflict: Option<(String, Command)>,
}

impl Workspace {
    pub fn recording(&self) -> Option<&Recording> {
        self.recording.as_ref()
    }

    pub fn begin_recording(&mut self, command: Command) {
        self.recording = Some(Recording { command, conflict: None });
    }

    pub fn stop_recording(&mut self) {
        self.recording = None;
    }

    /// The keys were pressed. Those that nobody has belong to the command now.
    pub fn record(&mut self, keys: &str) {
        let Some(Recording { command, .. }) = self.recording else { return };
        match self.shortcuts.owner(keys, command) {
            Some(owner) => {
                self.recording = Some(Recording { command, conflict: Some((keys.to_owned(), owner)) });
            }
            None => {
                self.bind(command, keys);
                self.recording = None;
            }
        }
    }

    /// Takes the keys from the command that has them.
    pub fn reassign(&mut self) {
        if let Some(Recording { command, conflict: Some((keys, _)) }) = self.recording.take() {
            self.bind(command, &keys);
        }
    }

    /// The usual keys, or none if there are none. Whoever has them now loses them.
    pub fn reset_shortcut(&mut self, command: Command) {
        self.bind(command, command.default_keys());
    }

    pub fn clear_shortcut(&mut self, command: Command) {
        self.bind(command, "");
    }

    pub fn restore_shortcuts(&mut self) {
        self.shortcuts.reset();
        self.prefs.shortcuts.clear();
    }

    fn bind(&mut self, command: Command, keys: &str) {
        self.shortcuts.bind(command, keys);
        self.prefs.shortcuts.clone_from(self.shortcuts.custom());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::workspace::tests::workspace;

    #[test]
    fn keys_of_another_command_are_only_taken_on_request() {
        let mut w = workspace();
        w.begin_recording(Command::Arrange);
        w.record("cmd+D");
        let conflict = w.recording().unwrap().conflict.clone();
        assert_eq!(conflict, Some(("cmd+D".into(), Command::Duplicate)));
        assert_eq!(w.shortcuts.keys(Command::Arrange), "A", "nothing happened yet");
        w.record("cmd+J");
        assert!(w.recording().is_none());
        assert_eq!(w.shortcuts.keys(Command::Arrange), "cmd+J");

        w.begin_recording(Command::Arrange);
        w.record("cmd+D");
        w.reassign();
        assert_eq!(w.shortcuts.keys(Command::Duplicate), "");
        assert_eq!(w.prefs.shortcuts.len(), 2);
        w.reset_shortcut(Command::Duplicate);
        assert_eq!((w.shortcuts.keys(Command::Duplicate), w.shortcuts.keys(Command::Arrange)), ("cmd+D", ""));
        w.restore_shortcuts();
        assert_eq!(w.shortcuts.keys(Command::Arrange), "A");
        assert!(w.prefs.shortcuts.is_empty());
    }

    #[test]
    fn its_own_keys_are_no_conflict() {
        let mut w = workspace();
        w.begin_recording(Command::Arrange);
        w.record("A");
        assert!(w.recording().is_none() && w.prefs.shortcuts.is_empty());
    }
}
