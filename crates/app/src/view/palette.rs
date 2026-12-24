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
    Filament(String),
}

/// What the command palette searches, collected when it opens.
#[derive(Default)]
pub struct Items {
    pub items: Vec<PaletteItem>,
    pub targets: Vec<Destination>,
}

impl Items {
    pub fn build(w: &mut Workspace) -> Self {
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
        for preset in &offers.filaments {
            let title = format!("Use filament {}", preset.label);
            add(
                Icon::Spool,
                title,
                preset.group.clone(),
                String::new(),
                "",
                Destination::Filament(preset.name.clone()),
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
            Destination::Filament(name) => self.workspace.choose_filament(0, &name),
            Destination::Setting(key) => {
                self.open_sheet(None);
                self.workspace.prefs.right_open = true;
                self.settings.reveal(&self.workspace, key);
            }
        }
    }
}
