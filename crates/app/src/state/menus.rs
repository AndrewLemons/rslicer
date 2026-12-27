//! What is in which menu. The menu bar of the system, the menus of the shell, and those of a right click show the same.

use std::path::PathBuf;

use rslicer_config::enums::BedType;
use rslicer_config::{Lookup, keys};
use rslicer_model::{Part, PartKind, PlateId};
use rslicer_ui::Icon;

use super::command::{Command, Group};
use super::customizing::{ADDS, PAINTS};
use super::workspace::{HELPERS, Workspace, file_name, kind_label, plate_label};
use crate::engine::Shape;

/// How many recent files a menu lists.
const RECENT: usize = 8;

/// A row of a menu.
#[derive(Clone, PartialEq, Debug)]
pub enum Entry {
    Command(Command),
    Line,
    /// What the rows below it have in common.
    Heading(&'static str),
    /// Below a heading that says that something is added: "Cube".
    Add(Command),
    Menu(&'static str, Icon, Entries),
    /// A menu whose rows depend on the project.
    List(List),
}

pub type Entries = Vec<Entry>;

/// Menus that list what there is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum List {
    RecentFiles,
    /// Which filament the selection is printed with.
    Filaments,
    /// Where the selection can go.
    Plates,
    /// What the plate is printed on.
    Surfaces,
    /// What the selected part does.
    PartKinds,
    /// Shapes to add to the selected object, such as a modifier.
    Helper(PartKind),
}

/// Something to choose in a [`List`]. Those about objects are about the selection.
#[derive(Clone, PartialEq, Debug)]
pub enum Choice {
    OpenFile(PathBuf),
    ForgetFiles,
    Filament(usize),
    ToPlate(PlateId),
    ToNewPlate,
    /// `None` for that of the whole project.
    Surface(Option<BedType>),
    PartKind(PartKind),
    Helper(PartKind, Shape),
}

/// A row of a [`List`].
#[derive(Clone, PartialEq, Debug)]
pub struct Offer {
    pub choice: Choice,
    pub text: String,
    /// Whether it is what is chosen now, for lists that have such a thing.
    pub is_on: Option<bool>,
}

impl List {
    pub fn title(self) -> &'static str {
        match self {
            Self::RecentFiles => "Open recent",
            Self::Filaments => "Filament",
            Self::Plates => "Move to plate",
            Self::Surfaces => "Build surface",
            Self::PartKinds => "Use as",
            Self::Helper(kind) => kind_label(kind),
        }
    }

    pub fn icon(self) -> Icon {
        match self {
            Self::RecentFiles => Icon::History,
            Self::Filaments => Icon::Spool,
            Self::Plates | Self::Surfaces => Icon::Plate,
            Self::PartKinds => Icon::Tag,
            Self::Helper(kind) => kind_icon(kind),
        }
    }
}

pub fn kind_icon(kind: PartKind) -> Icon {
    match kind {
        PartKind::Solid => Icon::Shapes,
        PartKind::Negative => Icon::SquareDashed,
        PartKind::Modifier => Icon::SlidersHorizontal,
        PartKind::SupportBlocker => Icon::Minus,
        PartKind::SupportEnforcer => Icon::Supports,
        PartKind::Seam(_) => Icon::Seam,
    }
}

/// Of a part, or of an object that is nothing else. Text and drawings keep theirs whatever they are used as.
pub fn part_icon(part: &Part) -> Icon {
    match &part.emboss {
        Some(emboss) if emboss.text.is_some() => Command::AddText.icon(),
        Some(_) => Command::AddDrawing.icon(),
        None => kind_icon(part.kind),
    }
}

/// Commands one after the other.
fn rows(commands: &[Command]) -> Entries {
    commands.iter().copied().map(Entry::Command).collect()
}

/// Groups with a line between them. Empty ones leave no trace.
fn joined(groups: impl IntoIterator<Item = Entries>) -> Entries {
    let groups: Vec<Entries> = groups.into_iter().filter(|group| !group.is_empty()).collect();
    groups.join(&Entry::Line)
}

const MIRRORS: [Command; 3] = [Command::MirrorX, Command::MirrorY, Command::MirrorZ];

const VIEWS: [Command; 7] = {
    use Command::*;
    [ViewDefault, ViewTop, ViewBottom, ViewFront, ViewBack, ViewLeft, ViewRight]
};

const TOOLS: [Command; 8] = {
    use Command::*;
    [Select, Move, Rotate, Scale, Cut, Measure, LayerHeights, BrimEars]
};

/// What changes the shape itself.
const SHAPING: [Command; 11] = {
    use Command::*;
    [Split, SplitParts, Merge, MakeIndependent, Combine, Carve, Simplify, Repair, AddRange, Inches, Meters]
};

fn helpers() -> Entries {
    HELPERS.map(|kind| Entry::List(List::Helper(kind))).into()
}

fn mirror() -> Entry {
    Entry::Menu("Mirror", Icon::FlipHorizontal, rows(&MIRRORS))
}

/// Icons tell rows apart, or there are none: with the same one twice, or without one here and there, they only get in the
/// way.
pub fn has_icons(entries: &Entries) -> bool {
    let icons: Vec<Icon> = entries
        .iter()
        .filter_map(|entry| match entry {
            Entry::Command(command) | Entry::Add(command) => Some(command.icon()),
            Entry::Menu(_, icon, _) => Some(*icon),
            Entry::List(list) => Some(list.icon()),
            Entry::Line | Entry::Heading(_) => None,
        })
        .collect();
    icons.iter().enumerate().all(|(at, icon)| !icons[..at].contains(icon))
}

/// A menu of the menu bar.
pub fn of(group: Group) -> Entries {
    use Command::*;
    let list = |list| vec![Entry::List(list)];
    let menu = |title, icon, commands: &[Command]| Entry::Menu(title, icon, rows(commands));
    match group {
        Group::File => joined([
            [rows(&[New, Open]), list(List::RecentFiles), rows(&[Import])].concat(),
            rows(&[Save, SaveAs, Reveal]),
            rows(&[ExportGcode, CloseFile]),
            rows(&[Preferences, Quit]),
        ]),
        Group::Edit => joined([
            rows(&[Undo, Redo]),
            rows(&[Copy, Paste, Duplicate, Delete]),
            rows(&[SelectAll, Deselect]),
            rows(&[Palette, FindSetting]),
        ]),
        Group::View => joined([
            rows(&[Prepare, Preview, Printers]),
            rows(&[Focus, LeftPanel, RightPanel]),
            [rows(&[Frame]), vec![menu("Look from", Icon::Axes, &VIEWS)], rows(&[Orthographic])].concat(),
            rows(&[Section, Overhangs]),
            rows(&[GcodeText, DefaultLines]),
        ]),
        Group::Object => joined([
            rows(&[Rename, EditLettering]),
            [
                [List::Filaments, List::Plates, List::PartKinds].map(Entry::List).into(),
                rows(&[OwnSettings, TogglePrintable, MoveUp, MoveDown]),
            ]
            .concat(),
            [rows(&[PlaceOnFace, Orient, DropToPlate]), vec![mirror()], rows(&[ResetTransform])].concat(),
            vec![
                menu("Tool", Icon::Hammer, &TOOLS),
                menu("Paint", Icon::Paintbrush, &PAINTS),
                menu("Shape", Icon::Spline, &SHAPING),
            ],
            vec![
                Entry::Menu("Add part", Icon::Plus, helpers()),
                Entry::Menu("Add object", Icon::Box, shapes()),
            ],
        ]),
        Group::Plate => joined([
            rows(&[Slice, SliceAnyway, SliceAll, StopSlicing, AutoSlice]),
            rows(&[Print, SendFile]),
            rows(&[Arrange, FillPlate]),
            rows(&[NextPlate, PreviousPlate]),
            [rows(&[NewPlate, DuplicatePlate, RenamePlate]), list(List::Surfaces)].concat(),
            rows(&[PlateLeft, PlateRight, LockPlate, DeletePlate]),
        ]),
        Group::Printers => joined([rows(&[AddPrinter, Calibrate]), rows(&[Library, Libraries])]),
        Group::Window => rows(&[Minimize, FullScreen]),
        Group::Help => joined([rows(&[Shortcuts]), rows(&[Website, Report]), rows(&[CheckUpdates, About])]),
    }
}

/// Everything that is made here and not opened, by its sort.
fn shapes() -> Entries {
    let (shapes, rest) = ADDS.split_at(6);
    let add = |commands: &[Command]| commands.iter().copied().map(Entry::Add).collect::<Entries>();
    [vec![Entry::Heading("Shapes")], add(shapes), vec![Entry::Heading("Text and drawings")], add(rest)]
        .concat()
}

/// What a right click on a plate offers.
pub fn plate_menu() -> Entries {
    use Command::*;
    joined([
        rows(&[Slice, Arrange]),
        [rows(&[RenamePlate, DuplicatePlate]), vec![Entry::List(List::Surfaces)]].concat(),
        rows(&[PlateLeft, PlateRight, LockPlate]),
        rows(&[DeletePlate]),
    ])
}

impl Workspace {
    /// What a right click in the scene offers: about the selection, or about the plate if nothing is selected.
    pub fn scene_menu(&self) -> Entries {
        use Command::*;
        if self.selection.is_empty() {
            return joined([rows(&[Import, Paste, SelectAll, Arrange, Orient]), shapes()]);
        }
        // These are rarely possible. The others stay, so that they are always found in the same place.
        let rare = [Split, SplitParts, Merge, MakeIndependent, TogglePrintable, Inches, Meters];
        joined([
            rows(&[Duplicate, FillPlate, Copy, Paste, Delete]),
            rows(&[PlaceOnFace, Orient, DropToPlate, Frame]),
            self.possible(&rare),
        ])
    }

    /// What can be added to the plate, and to the selected object if there is one.
    pub fn adding(&self) -> Entries {
        let first = rows(&[Command::Import]);
        let parts =
            if self.offers_of(List::Helper(PartKind::Modifier)).is_empty() { vec![] } else { helpers() };
        let heading = (!parts.is_empty()).then_some(Entry::Heading("Parts of the selection"));
        [first, shapes(), heading.into_iter().collect(), parts].concat()
    }

    /// What a command is called now, with the name of what it is about.
    pub fn title_of(&self, command: Command) -> String {
        match (command, self.selection_name()) {
            (Command::OwnSettings, Some(name)) => format!("Settings for {name}"),
            _ => command.title().to_owned(),
        }
    }

    /// What a right click on a row of the object list offers, which is about the selection.
    pub fn object_menu(&self) -> Entries {
        use Command::*;
        let own = self.possible(&[EditLettering]);
        let list =
            |list: List| if self.offers_of(list).is_empty() { vec![] } else { vec![Entry::List(list)] };
        if self.selection.part.is_some() {
            return joined([
                [rows(&[Rename]), own].concat(),
                [list(List::PartKinds), list(List::Filaments), rows(&[OwnSettings])].concat(),
                rows(&[Delete]),
            ]);
        }
        if self.selection.range.is_some() {
            return joined([rows(&[OwnSettings, AddRange]), rows(&[Delete])]);
        }
        let shaping = self.possible(&SHAPING);
        let shape = (!shaping.is_empty()).then_some(Entry::Menu("Shape", Icon::Spline, shaping));
        joined([
            [rows(&[Rename]), own, rows(&[Duplicate, FillPlate, Copy, Paste])].concat(),
            [
                list(List::Filaments),
                list(List::Plates),
                rows(&[OwnSettings]),
                vec![Entry::Menu("Add part", Icon::Plus, helpers())],
            ]
            .concat(),
            [
                rows(&[PlaceOnFace, Orient, DropToPlate, Frame]),
                vec![mirror()],
                rows(&[ResetTransform]),
                shape.into_iter().collect(),
            ]
            .concat(),
            rows(&[TogglePrintable, MoveUp, MoveDown]),
            rows(&[Delete]),
        ])
    }

    fn possible(&self, commands: &[Command]) -> Entries {
        commands.iter().copied().filter(|command| self.can(*command)).map(Entry::Command).collect()
    }

    /// The rows of a list. Empty where it makes no sense.
    pub fn offers_of(&self, list: List) -> Vec<Offer> {
        let offer = |choice, text: String, is_on| Offer { choice, text, is_on };
        let has_selection = !self.selection.is_empty() && self.can(Command::Copy);
        let document = self.document();
        match list {
            List::RecentFiles => {
                let files = self.recent_files(RECENT);
                let forget = offer(Choice::ForgetFiles, "Clear this list".into(), None);
                let last = (!files.is_empty()).then_some(forget);
                let files = files
                    .into_iter()
                    .map(|path| offer(Choice::OpenFile(path.clone()), file_name(&path), None));
                files.chain(last).collect()
            }
            List::Filaments if has_selection && document.filament_count() > 1 => {
                let now = self.selected_filament();
                let name = |slot| format!("{}  {}", slot + 1, self.presets().filament_name(slot));
                let slots = 0..document.filament_count();
                slots.map(|slot| offer(Choice::Filament(slot), name(slot), Some(now == Some(slot)))).collect()
            }
            List::Plates if has_selection => {
                let ids = document.plates.iter().map(|plate| plate.id);
                let choice = |id| (Choice::ToPlate(id), document.plate_name(id), Some(id == self.plate()));
                let is_choice = document.plates.len() > 1;
                let plates = ids.filter(|_| is_choice).map(choice);
                let new = (Choice::ToNewPlate, "A new plate".to_owned(), None);
                plates.chain([new]).map(|(choice, name, is_on)| offer(choice, name, is_on)).collect()
            }
            List::Surfaces if !self.is_viewing() => {
                let (all, _) = self.build_plates();
                if all.is_empty() {
                    return Vec::new();
                }
                let own = document.plate(self.plate()).and_then(|plate| plate.settings.get(keys::BED_TYPE));
                let own = own.filter(|surface| *surface != BedType::Default);
                let usual =
                    format!("As the project ({})", plate_label(self.config().get_or_default(keys::BED_TYPE)));
                let usual = offer(Choice::Surface(None), usual, Some(own.is_none()));
                let one = |surface: BedType| {
                    let text = plate_label(surface).to_owned();
                    offer(Choice::Surface(Some(surface)), text, Some(own == Some(surface)))
                };
                std::iter::once(usual).chain(all.into_iter().map(one)).collect()
            }
            List::PartKinds => {
                let Some((_, part)) = self.selection.part.and_then(|id| document.part(id)) else {
                    return Vec::new();
                };
                let kinds = [PartKind::Solid].into_iter().chain(HELPERS);
                let one = |kind| {
                    offer(Choice::PartKind(kind), kind_label(kind).to_owned(), Some(part.kind == kind))
                };
                kinds.map(one).collect()
            }
            List::Helper(kind) if has_selection => {
                let one = |shape: Shape| offer(Choice::Helper(kind, shape), shape.label().to_owned(), None);
                Shape::ALL.map(one).into()
            }
            _ => Vec::new(),
        }
    }

    pub fn choose(&mut self, choice: Choice) {
        match choice {
            Choice::OpenFile(path) => self.open(&path, None),
            Choice::ForgetFiles => self.prefs.recent.clear(),
            Choice::Filament(slot) => self.set_filament(slot),
            Choice::ToPlate(plate) => self.move_to_plate(plate),
            Choice::ToNewPlate => self.move_to_new_plate(),
            Choice::Surface(surface) => self.set_plate_surface(surface),
            Choice::PartKind(kind) => self.set_part_kind(kind),
            Choice::Helper(kind, shape) => {
                if let Some(object) = self.selected_objects().first().copied() {
                    self.add_part(object, kind, shape);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::workspace::tests::workspace;

    /// All commands in a menu and in the menus in it.
    fn commands(entries: &Entries) -> Vec<Command> {
        let of = |entry: &Entry| match entry {
            Entry::Command(command) | Entry::Add(command) => vec![*command],
            Entry::Menu(_, _, entries) => commands(entries),
            Entry::Line | Entry::Heading(_) | Entry::List(_) => Vec::new(),
        };
        entries.iter().flat_map(of).collect()
    }

    #[test]
    fn every_command_is_in_its_menu_and_in_no_other() {
        for group in Group::ALL {
            let mut listed = commands(&of(group));
            listed.sort();
            let mut wanted: Vec<_> = Command::ALL.iter().copied().filter(|c| c.group() == group).collect();
            wanted.sort();
            assert_eq!(listed, wanted, "{}", group.title());
        }
    }

    #[test]
    fn menus_never_start_or_end_with_a_line() {
        fn look_at(menu: &Entries) {
            assert!(
                !menu.is_empty() && menu.first() != Some(&Entry::Line) && menu.last() != Some(&Entry::Line)
            );
            assert!(menu.windows(2).all(|pair| pair != [Entry::Line, Entry::Line]));
            for entry in menu {
                if let Entry::Menu(_, _, inner) = entry {
                    look_at(inner);
                }
            }
        }
        let mut w = workspace();
        let mut menus: Vec<_> = Group::ALL.map(of).into();
        menus.extend([w.adding(), plate_menu(), w.scene_menu()]);
        w.run(Command::AddCube);
        menus.extend([w.adding(), w.scene_menu(), w.object_menu()]);
        let object = w.document().objects[0].id;
        w.add_range(object);
        menus.push(w.object_menu());
        w.add_part(object, PartKind::Modifier, Shape::Cube);
        menus.push(w.object_menu());
        menus.iter().for_each(look_at);
        for menu in &menus {
            assert!(has_icons(menu), "an icon is there twice: {menu:?}");
        }
    }

    #[test]
    fn the_scene_offers_what_fits_the_selection() {
        let mut w = workspace();
        assert!(commands(&w.scene_menu()).contains(&Command::AddCube));
        w.run(Command::AddCube);
        let menu = commands(&w.scene_menu());
        assert!(menu.contains(&Command::Duplicate) && !menu.contains(&Command::AddCube));
        assert!(!menu.contains(&Command::Merge), "that takes two");
    }

    #[test]
    fn rows_of_the_list_offer_what_fits_their_kind() {
        let mut w = workspace();
        w.run(Command::AddCube);
        let object = commands(&w.object_menu());
        assert!(object.contains(&Command::Duplicate) && object.contains(&Command::SplitParts));
        assert!(w.offers_of(List::PartKinds).is_empty() && w.offers_of(List::Filaments).is_empty());
        let id = w.document().objects[0].id;
        w.choose(Choice::Helper(PartKind::Modifier, Shape::Cube));
        let part = commands(&w.object_menu());
        assert_eq!(part, [Command::Rename, Command::OwnSettings, Command::Delete]);
        let is_on =
            |w: &Workspace| w.offers_of(List::PartKinds).iter().position(|one| one.is_on == Some(true));
        assert_eq!(is_on(&w), Some(2));
        w.choose(Choice::PartKind(PartKind::SupportBlocker));
        assert_eq!(is_on(&w), Some(3));
        assert_eq!(w.document().object(id).unwrap().parts[1].kind, PartKind::SupportBlocker);
    }

    #[test]
    fn a_plate_can_have_a_surface_of_its_own() {
        let mut w = workspace();
        let first = w.plate();
        w.run(Command::NewPlate);
        let offers = w.offers_of(List::Surfaces);
        let Some(Offer { choice: Choice::Surface(Some(other)), .. }) = offers.last().cloned() else {
            panic!("{offers:?}");
        };
        w.choose(Choice::Surface(Some(other)));
        assert_eq!(w.build_plate(), other);
        w.set_plate(first);
        assert_ne!(w.build_plate(), other);
        w.run(Command::NextPlate);
        w.choose(Choice::Surface(None));
        assert_ne!(w.build_plate(), other);
    }
}
