use rslicer_ui::{Icon, PaletteItem};

use super::Shell;
use rslicer_model::{ObjectId, PlateId};

use crate::state::catalogue::Scope;
use crate::state::command::Command;
use crate::state::guide;
use crate::state::settings_list::Target;
use crate::state::workspace::{Request, Workspace};

#[derive(Clone, Debug)]
pub enum Destination {
    Command(Command),
    Setting(&'static str),
    Object(ObjectId),
    Plate(PlateId),
    Quality(String),
    /// For a slot.
    Filament(usize, String),
}

/// What the command palette searches, collected when it opens.
#[derive(Default)]
pub struct Items {
    pub items: Vec<PaletteItem>,
    pub targets: Vec<Destination>,
}

impl Items {
    /// `slot` is the filament to change if the selection does not say.
    pub fn build(w: &mut Workspace, slot: usize) -> Self {
        let offers = w.offers();
        let mut all = Self::default();
        let mut add = |icon, title: String, detail: String, keywords: String, shortcut: &str, target| {
            all.items.push(PaletteItem { icon, title, detail, keywords, shortcut: shortcut.into() });
            all.targets.push(target);
        };
        for &command in Command::ALL.iter().filter(|c| **c != Command::Palette && w.can(**c)) {
            let (title, group) = (command.title().to_owned(), command.group().title().to_owned());
            add(
                command.icon(),
                title,
                group,
                String::new(),
                w.shortcuts.keys(command),
                Destination::Command(command),
            );
        }
        let document = w.document();
        for object in &document.objects {
            let plate = object
                .instances
                .first()
                .and_then(|c| Some(document.plate_name(c.plate?)))
                .unwrap_or_default();
            add(Icon::Box, object.name.clone(), plate, "object".into(), "", Destination::Object(object.id));
        }
        for plate in document.plates.iter().filter(|_| document.plates.len() > 1) {
            let count = document.on_plate(plate.id).count();
            let detail = crate::state::workspace::counted(count, "object");
            add(
                Icon::Plate,
                document.plate_name(plate.id),
                detail,
                String::new(),
                "",
                Destination::Plate(plate.id),
            );
        }
        let editor = w.editor();
        for setting in &w.catalogue.settings {
            let (target, icon) = match setting.scope {
                Scope::Print => (Target::Print, Icon::SlidersHorizontal),
                Scope::Filament => (Target::Filament(0), Icon::Spool),
                Scope::Printer => (Target::Printer, Icon::Printer),
            };
            let value = setting.display(&editor.row(&target, setting).value);
            let detail = if value.len() > 32 { String::new() } else { value };
            let everyday = guide::EVERYDAY.iter().filter(|(_, keys)| keys.contains(&setting.key));
            let words = everyday.map(|(words, _)| *words).collect::<Vec<_>>().join(" ");
            let keywords = format!("{} {words}", setting.key);
            add(icon, setting.title.clone(), detail, keywords, "", Destination::Setting(setting.key));
        }
        for preset in &offers.processes {
            let title = format!("Use quality {}", preset.label);
            add(
                Icon::Layers2,
                title,
                preset.group.clone(),
                String::new(),
                "",
                Destination::Quality(preset.name.clone()),
            );
        }
        let count = w.presets().filaments.len();
        let slot = w.selected_filament().unwrap_or(slot).min(count - 1);
        for preset in &offers.filaments {
            let title = format!("Use filament {}", preset.label);
            let detail = if count > 1 { format!("For filament {}", slot + 1) } else { preset.group.clone() };
            add(
                Icon::Spool,
                title,
                detail,
                String::new(),
                "",
                Destination::Filament(slot, preset.name.clone()),
            );
        }
        all
    }
}

impl Shell {
    pub(super) fn go_to(&mut self, target: Destination) {
        match target {
            Destination::Command(command) => self.workspace.run(command),
            Destination::Object(id) => {
                self.workspace.select_object(id, false);
                self.workspace.requests.push(Request::Frame(self.workspace.selection_bounds()));
            }
            Destination::Plate(id) => {
                self.workspace.set_plate(id);
                self.workspace.requests.push(Request::Frame(self.workspace.plate_bounds(id)));
            }
            Destination::Quality(name) => self.workspace.choose_quality(&name),
            Destination::Filament(slot, name) => self.workspace.choose_filament(slot, &name),
            Destination::Setting(key) => {
                self.open_sheet(None);
                self.workspace.prefs.right_open = true;
                self.settings.reveal(&self.workspace, key);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::workspace::tests::workspace;

    #[test]
    fn filaments_go_to_the_slot_of_the_selection() {
        let mut w = workspace();
        w.add_filament();
        w.run(Command::AddCube);
        let slot = |w: &mut Workspace, shown| {
            let targets = Items::build(w, shown).targets;
            targets
                .into_iter()
                .find_map(|t| if let Destination::Filament(slot, _) = t { Some(slot) } else { None })
        };
        w.set_filament(1);
        assert_eq!(slot(&mut w, 0), Some(1));
        w.run(Command::Deselect);
        assert_eq!(slot(&mut w, 1), Some(1), "the one on show in the settings");
        assert_eq!(slot(&mut w, 9), Some(1));
        assert_eq!(slot(&mut w, 0), Some(0));
    }
}
