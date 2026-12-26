use rslicer_ui::{Icon, PaletteItem};

use rslicer_config::OptionId;
use rslicer_model::{ObjectId, PlateId};
use rslicer_presets::PresetKey;

use super::Shell;
use super::pickers::Rows;
use crate::state::catalogue::Scope;
use crate::state::command::Command;
use crate::state::guide;
use crate::state::settings_list::Target;
use crate::state::workspace::{Request, Workspace};

#[derive(Clone, Debug)]
pub enum Destination {
    Command(Command),
    Setting(OptionId),
    Object(ObjectId),
    Plate(PlateId),
    Quality(PresetKey),
    /// For a slot.
    Filament(usize, PresetKey),
}

/// What the command palette searches, collected when it opens.
#[derive(Default)]
pub struct Items {
    pub items: Vec<PaletteItem>,
    pub targets: Vec<Destination>,
}

impl Items {
    /// `slot` is the filament to change if the selection does not say.
    pub fn build(w: &Workspace, rows: &Rows, slot: usize) -> Self {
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
            let everyday = guide::EVERYDAY.iter().filter(|(_, keys)| keys.contains(&setting.name));
            let words = everyday.map(|(words, _)| *words).collect::<Vec<_>>().join(" ");
            // What OrcaSlicer calls it finds it too.
            let keywords = format!("{} {} {words}", setting.name, setting.id.orca_name().unwrap_or_default());
            add(icon, setting.title.clone(), detail, keywords, "", Destination::Setting(setting.id));
        }
        for row in rows.processes.iter().filter(|row| !row.is_first) {
            add(
                Icon::Layers2,
                format!("Use quality {} · {}", row.name, row.detail),
                row.group.to_string(),
                String::new(),
                "",
                Destination::Quality(row.key.clone()),
            );
        }
        let count = document.filament_count();
        let slot = w.selected_filament().unwrap_or(slot).min(count.saturating_sub(1));
        for row in rows.filaments.iter().filter(|row| !row.is_first) {
            let detail = if count > 1 { format!("For filament {}", slot + 1) } else { row.group.to_string() };
            add(
                Icon::Spool,
                format!("Use filament {}", row.name),
                detail,
                format!("{} {}", row.group, row.detail),
                "",
                Destination::Filament(slot, row.key.clone()),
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
            Destination::Quality(key) => self.workspace.choose_quality(&key),
            Destination::Filament(slot, key) => self.workspace.choose_filament(slot, &key),
            Destination::Setting(id) => {
                self.open_sheet(None);
                self.workspace.prefs.right_open = true;
                self.settings.reveal(&self.workspace, id);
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
            let rows = Rows::of(&w.offers(), &w.presets().libraries, "", &[]);
            let targets = Items::build(w, &rows, shown).targets;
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
