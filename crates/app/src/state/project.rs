//! What is saved and what undo covers: the document, and the presets it is printed with.

use std::sync::Arc;

use rslicer_config::DynamicConfig;
use rslicer_model::{Color, Document, Profile, Setup, Shared, Snapshot};
use rslicer_presets::{Choice, Preset, Selection};

/// Colours for new filament slots, apart in hue and lightness.
pub const FILAMENT_COLORS: [[u8; 3]; 8] = [
    [0xE9, 0xE6, 0xDC],
    [0xD9, 0x5B, 0x2B],
    [0x2E, 0x6F, 0x9E],
    [0x2B, 0x2B, 0x2B],
    [0xE3, 0xB5, 0x2C],
    [0x4B, 0x8F, 0x63],
    [0x9C, 0x5B, 0x8E],
    [0x8C, 0x93, 0x95],
];

/// Cheap to clone. `presets` decide what the document's setup says; [`Project::sync`] carries changes over.
#[derive(Clone, Debug)]
pub struct Project {
    pub document: Document,
    pub presets: Selection,
    /// The values of the presets in use, shared between all versions of the document.
    bases: Vec<(Arc<Preset>, Shared<DynamicConfig>)>,
}

impl Snapshot for Project {
    fn weight(&self, newer: &Self) -> usize {
        // Edits of presets are a handful of values.
        self.document.weight(&newer.document) + 1024
    }

    fn restore(&mut self, newer: &Self) {
        self.document.restore(&newer.document);
    }

    fn is_restored(&self, newer: &Self) -> bool {
        self.document.is_restored(&newer.document)
    }
}

impl Project {
    pub fn new(presets: Selection) -> Self {
        let mut project = Self { document: Document::default(), presets, bases: Vec::new() };
        project.sync();
        project
    }

    /// A document from a file, with the presets that its settings were taken apart into.
    pub fn with(document: Document, presets: Selection) -> Self {
        let mut project = Self { document, presets, bases: Vec::new() };
        project.sync();
        project
    }

    /// Makes the document's setup follow the presets.
    pub fn sync(&mut self) {
        let old = std::mem::take(&mut self.bases);
        let mut bases: Vec<(Arc<Preset>, Shared<DynamicConfig>)> = Vec::new();
        let mut profile = |choice: &Choice| {
            let same = |(preset, _): &&(Arc<Preset>, _)| Arc::ptr_eq(preset, &choice.preset);
            let known = bases.iter().find(same).or_else(|| old.iter().find(same)).cloned();
            let base =
                known.unwrap_or_else(|| (choice.preset.clone(), Shared::new(choice.preset.config.clone())));
            let mut profile = Profile::new(choice.preset.name.clone(), base.1.clone());
            profile.changes = choice.edits.clone();
            bases.push(base);
            profile
        };
        let setup = Setup {
            printer: profile(&self.presets.printer),
            process: profile(&self.presets.process),
            filaments: self.presets.filaments.iter().map(&mut profile).collect(),
            project: self.presets.project.clone(),
        };
        self.bases = bases;
        if *self.document.setup != setup {
            self.document.set_setup(setup);
        }
    }

    pub fn add_filament(&mut self, filament: Choice) {
        let color = FILAMENT_COLORS[self.presets.filaments.len() % FILAMENT_COLORS.len()];
        self.presets.add_filament_with_color(filament, &hex(color));
        self.sync();
    }

    /// Removes a slot. What used it falls back to the first filament. The last one stays.
    pub fn remove_filament(&mut self, slot: usize) -> bool {
        if !self.document.remove_filament(slot, None) {
            return false;
        }
        self.presets.remove_filament(slot);
        self.sync();
        true
    }

    pub fn set_color(&mut self, slot: usize, color: [u8; 3]) {
        self.presets.set_color(slot, &hex(color));
        self.sync();
    }

    pub fn color(&self, slot: usize) -> [u8; 3] {
        let Color([r, g, b, _]) = self.document.setup.color(slot).unwrap_or(Color::rgb(128, 128, 128));
        [r, g, b]
    }
}

pub fn hex([r, g, b]: [u8; 3]) -> String {
    format!("#{r:02X}{g:02X}{b:02X}")
}

#[cfg(test)]
pub(crate) mod tests {
    use glam::{DAffine3, DVec3};
    use rslicer_model::{Instance, Object, Part};
    use rslicer_presets::{Catalog, Kind, Library};

    use super::*;

    pub(crate) const PRINTER: &str = "Bambu Lab X1 Carbon 0.4 nozzle";

    /// A 20 mm cube at (100, 100) for a Bambu Lab X1 Carbon.
    pub(crate) fn project() -> Project {
        let catalog = Catalog::new(Library::embedded());
        let printer = catalog.find(Kind::Printer, PRINTER).unwrap().preset().unwrap();
        let mut project = Project::new(catalog.start(printer).unwrap());
        add_cube(&mut project.document, "Cube", DVec3::new(100.0, 100.0, 0.0));
        project
    }

    pub(crate) fn add_cube(document: &mut Document, name: &str, at: DVec3) {
        let mesh = rslicer_mesh::shapes::cuboid(20.0, 20.0, 20.0);
        let mut object = Object::new(name, [Part::new(name, mesh)]);
        let plate = document.plates[0].id;
        object.instances.push(Instance::new(plate, DAffine3::from_translation(at)));
        document.insert(object);
    }

    #[test]
    fn the_document_follows_the_presets() {
        let mut project = project();
        let plate = project.document.plates[0].id;
        assert_eq!(&*project.document.setup.printer.name, PRINTER);
        let before = project.document.fingerprint(plate);
        let loops = rslicer_config::OptionId::from_key("wall_loops").unwrap();
        project.presets.process.set(loops, rslicer_config::Value::Int(7)).unwrap();
        project.sync();
        assert_ne!(project.document.fingerprint(plate), before);
        project.presets.process.revert(loops);
        project.sync();
        assert_eq!(project.document.fingerprint(plate), before);
    }

    #[test]
    fn versions_share_the_values_of_presets() {
        let mut project = project();
        let old = project.clone();
        project.set_color(0, [1, 2, 3]);
        assert_eq!(project.color(0), [1, 2, 3]);
        assert!(project.document.setup.process.base.is_same(&old.document.setup.process.base));
    }
}
