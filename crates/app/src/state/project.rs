//! What the application adds to a document: colours of filaments, and settings of presets where the panel looks for them.

use rslicer_config::{DynamicConfig, Lookup, OptionId, PresetKind, Value, color::parse_color, keys};
use rslicer_model::{Color, Document, Setup};
use rslicer_presets::{Composition, Part};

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

pub fn color(document: &Document, slot: usize) -> [u8; 3] {
    let Color([r, g, b, _]) = document.color(slot).unwrap_or(Color::rgb(128, 128, 128));
    [r, g, b]
}

pub fn set_color(document: &mut Document, slot: usize, [r, g, b]: [u8; 3]) {
    document.set_color(slot, Color::rgb(r, g, b));
}

/// The colour a slot starts with: that of the filament, if its preset says so.
pub fn first_color(slot: usize, filament: Option<&Part>) -> [u8; 3] {
    let colors = filament.map(|part| part.settings.get_or_default(keys::DEFAULT_FILAMENT_COLOUR));
    match colors.iter().flat_map(|colors| colors.first()).find(|color| !color.is_empty()) {
        Some(color) => parse_color(color),
        None => FILAMENT_COLORS[slot % FILAMENT_COLORS.len()],
    }
}

/// Makes changes of presets of what a project sets above all presets, so that there is one place to see and to revert them.
/// What does not go with the filaments stays where it is.
pub fn gather_changes(setup: &mut Setup, composition: &Composition) {
    let ids: Vec<OptionId> = setup.project.ids().collect();
    // Colours and the like belong to the slots of the project, although Orca writes some of them into filaments.
    for id in ids.into_iter().filter(|id| !id.name().starts_with("project.")) {
        let Some(value) = setup.project.value(id).cloned() else { continue };
        let is_taken = if id.is_in(PresetKind::Process) {
            setup.process.edits.set_value(id, value).is_ok()
        } else if id.is_in(PresetKind::Printer) {
            setup.printer.edits.set_value(id, value).is_ok()
        } else if id.is_in(PresetKind::Filament) {
            let counts: Vec<usize> = composition.filaments.iter().map(|part| part.places.len()).collect();
            match shares(id, &value, &counts) {
                Some(shares) => {
                    let mut edits: Vec<DynamicConfig> =
                        setup.filaments.iter().map(|filament| filament.edits.clone()).collect();
                    let is_set =
                        edits.iter_mut().zip(shares).all(|(edits, share)| edits.set_value(id, share).is_ok());
                    if is_set {
                        setup.filaments.iter_mut().zip(edits).for_each(|(filament, edits)| {
                            filament.edits = edits;
                        });
                    }
                    is_set
                }
                None => false,
            }
        } else {
            false
        };
        if is_taken {
            setup.project.remove(id);
        }
    }
}

/// The part of a list that belongs to each filament. `counts` says how many slots each has.
fn shares(id: OptionId, value: &Value, counts: &[usize]) -> Option<Vec<Value>> {
    let len = match value.list_len() {
        Some(len) if id.def().per.is_some() => len,
        // One value for all. A list as a whole can only be told apart if there is one filament.
        None => return Some(vec![value.clone(); counts.len()]),
        Some(_) if counts.len() == 1 => return Some(vec![value.clone()]),
        Some(_) => return None,
    };
    if len == 1 {
        return Some(vec![value.clone(); counts.len()]);
    }
    if len == counts.len() {
        return Some((0..len).map(|i| value.select([i])).collect());
    }
    if len != counts.iter().sum::<usize>() {
        return None;
    }
    let mut start = 0;
    let share = |count: &usize| {
        start += count;
        value.select(start - count..start)
    };
    Some(counts.iter().map(share).collect())
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::Arc;

    use glam::{DAffine3, DVec3};
    use rslicer_config::text;
    use rslicer_model::{Instance, Object, Part};
    use rslicer_presets::{Kind, Libraries, PresetKey};

    use super::*;
    use crate::state::resolved::Resolved;

    pub(crate) const X1C: &str = "rslicer:bambu/x1-carbon";
    pub(crate) const P1S: &str = "rslicer:bambu/p1s";
    pub(crate) const A1: &str = "rslicer:bambu/a1";

    pub(crate) fn key(text: &str) -> PresetKey {
        crate::state::prefs::parse_key(text).unwrap_or_else(|| panic!("{text}"))
    }

    pub(crate) fn libraries() -> Libraries {
        let mut libraries = Libraries::new();
        libraries.insert(rslicer_library::official());
        libraries
    }

    /// An empty project for a printer.
    pub(crate) fn project_for(printer: &str) -> Document {
        let libraries = libraries();
        let mut document = Document::default();
        assert!(libraries.find(Kind::Printer, &key(printer)).is_some(), "{printer}");
        document.set_setup(libraries.start(key(printer).into()).unwrap());
        document
    }

    /// A 20 mm cube at (100, 100) for a Bambu Lab X1 Carbon.
    pub(crate) fn project() -> Document {
        let mut document = project_for(X1C);
        add_cube(&mut document, "Cube", DVec3::new(100.0, 100.0, 0.0));
        document
    }

    pub(crate) fn resolved(document: &Document) -> Arc<Resolved> {
        let resolved = Resolved::new(document, &libraries());
        assert_eq!(resolved.failure, None);
        Arc::new(resolved)
    }

    pub(crate) fn add_cube(document: &mut Document, name: &str, at: DVec3) {
        let mesh = rslicer_mesh::shapes::cuboid(20.0, 20.0, 20.0);
        let mut object = Object::new(name, [Part::new(name, mesh)]);
        let plate = document.plates[0].id;
        object.instances.push(Instance::new(plate, DAffine3::from_translation(at)));
        document.insert(object);
    }

    #[test]
    fn what_a_project_sets_above_its_presets_becomes_changes_of_them() {
        let mut document = project();
        let second = document.setup.as_ref().unwrap().filaments[0].clone();
        document.add_choice(second, Color::rgb(1, 2, 3));
        let flow = keys::FILAMENT_FLOW_RATIO.id;
        let mut setup = Setup::clone(document.setup.as_ref().unwrap());
        let mut set = |id: OptionId, text: &str| setup.project.set_text(id, text).unwrap();
        set(keys::WALL_LOOPS.id, "7");
        set(flow, "0.9,0.95");
        document.set_setup(setup);
        let before = resolved(&document);
        let mut setup = Setup::clone(document.setup.as_ref().unwrap());
        gather_changes(&mut setup, before.composition.as_ref().unwrap());
        assert_eq!(setup.process.edits.get(keys::WALL_LOOPS), Some(7));
        let of = |slot: usize| text::format_value(setup.filaments[slot].edits.value(flow).unwrap());
        assert_eq!((of(0), of(1)), ("0.9".into(), "0.95".into()));
        assert!(!setup.project.contains(flow) && !setup.project.contains(keys::WALL_LOOPS.id));
        document.set_setup(setup);
        assert_eq!(*resolved(&document).config, *before.config, "nothing changes about the print");
    }
}
