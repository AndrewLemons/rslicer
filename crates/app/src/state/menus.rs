//! Which commands go in which menu. The menu bar of the system, the menus of the shell and those of the scene show the same.

use super::command::{Command, Group};
use super::customizing::ADDS;
use super::workspace::Workspace;

/// Commands in order; `None` is a line between groups.
pub type Entries = Vec<Option<Command>>;

/// A menu of the menu bar.
pub fn of(group: Group) -> Entries {
    use Command::*;
    // A line goes before each of these.
    const BREAKS: &[Command] = &[
        Save,
        Preferences,
        Copy,
        SelectAll,
        Palette,
        LeftPanel,
        Frame,
        ViewDefault,
        Overhangs,
        Arrange,
        MirrorX,
        Split,
        AddCube,
        NewPlate,
        Print,
        Calibrate,
    ];
    let mut result = Vec::new();
    for &command in Command::ALL.iter().filter(|c| c.group() == group) {
        if BREAKS.contains(&command) && !result.is_empty() {
            result.push(None);
        }
        result.push(Some(command));
    }
    result
}

/// What can be added to a plate.
pub fn adding() -> Entries {
    joined(&[&[Command::Import], &ADDS])
}

fn joined(groups: &[&[Command]]) -> Entries {
    let groups: Vec<Entries> =
        groups.iter().filter(|g| !g.is_empty()).map(|g| g.iter().copied().map(Some).collect()).collect();
    groups.join(&None)
}

impl Workspace {
    /// What a right click in the scene offers: about the selection, or about the plate if nothing is selected.
    pub fn scene_menu(&self) -> Entries {
        use Command::*;
        if self.selection.is_empty() {
            return joined(&[&[Import, Paste, SelectAll, Arrange, Orient], &ADDS]);
        }
        // These are rarely possible. The others stay, so that they are always found in the same place.
        let rare: Vec<_> = [Split, SplitParts, Merge, MakeIndependent, TogglePrintable, Inches, Meters]
            .into_iter()
            .filter(|command| self.can(*command))
            .collect();
        joined(&[&[Duplicate, FillPlate, Copy, Delete], &[PlaceOnFace, Orient, DropToPlate, Frame], &rare])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::workspace::tests::workspace;

    #[test]
    fn menus_never_start_or_end_with_a_line() {
        let mut w = workspace();
        let mut menus: Vec<_> = Group::ALL.map(of).into_iter().chain([adding(), w.scene_menu()]).collect();
        w.run(Command::AddCube);
        menus.push(w.scene_menu());
        for menu in menus {
            assert!(menu.first().unwrap().is_some() && menu.last().unwrap().is_some());
            assert!(menu.windows(2).all(|pair| pair != [None, None]));
        }
    }

    #[test]
    fn the_scene_offers_what_fits_the_selection() {
        let mut w = workspace();
        assert!(w.scene_menu().contains(&Some(Command::AddCube)));
        w.run(Command::AddCube);
        let menu = w.scene_menu();
        assert!(menu.contains(&Some(Command::Duplicate)) && !menu.contains(&Some(Command::AddCube)));
        assert!(!menu.contains(&Some(Command::Merge)), "that takes two");
    }
}
