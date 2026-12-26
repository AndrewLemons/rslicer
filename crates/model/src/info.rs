use std::sync::Arc;

/// What a project carries besides the things to print.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Info {
    /// Title, author, licence and the like, by the names that project files use, in the order of the file.
    pub metadata: Vec<(String, String)>,
    /// Presets of the author as OrcaSlicer and Bambu Studio store them, from files of these programs. Those of our own files
    /// are in [`Document::library`](crate::Document::library).
    pub presets: Vec<EmbeddedPreset>,
    /// Other files: pictures and documents about the model, and entries that this version does not know.
    pub files: Vec<Attachment>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PresetKind {
    Printer,
    Process,
    Filament,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EmbeddedPreset {
    pub kind: PresetKind,
    /// The preset file, in JSON.
    pub json: Arc<str>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Attachment {
    /// Relative to the root of the project file, with `/` between folders.
    pub path: String,
    pub data: Arc<[u8]>,
}

impl Info {
    pub fn get(&self, name: &str) -> Option<&str> {
        self.metadata.iter().find(|(n, _)| n == name).map(|(_, value)| value.as_str())
    }

    /// Sets an entry, or removes it if the value is empty.
    pub fn set(&mut self, name: &str, value: impl Into<String>) {
        let value = value.into();
        match self.metadata.iter_mut().find(|(n, _)| n == name) {
            _ if value.is_empty() => self.metadata.retain(|(n, _)| n != name),
            Some((_, old)) => *old = value,
            None => self.metadata.push((name.to_owned(), value)),
        }
    }
}
