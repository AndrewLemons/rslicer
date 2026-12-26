//! What a click or a drag in the scene means, for the tool in use.

use glam::Vec2;
use rslicer_model::InstanceId;

use super::command::Command;
use super::workspace::{Tool, Workspace};

/// What is held while the pointer is used.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Press {
    pub is_secondary: bool,
    pub shift: bool,
    pub command: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Click {
    /// Selects a copy, or adds it to the selection or takes it out.
    Select(InstanceId, bool),
    /// Lets go of the selection and works on the plate that was clicked.
    Deselect,
    /// Lays an object on the face.
    Rest,
    /// Picks a feature to measure.
    Measure,
    /// Adds a brim ear if there is a place for one, or else counts as a click without the tool.
    Ear,
    /// Adds or removes a pin on the cut.
    Pin,
    Nothing,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Drag {
    /// Moves a copy with everything that is selected. `true` to add it to the selection first.
    Move(InstanceId, bool),
    /// Selects what is in a box.
    Box,
    /// Left to the camera.
    Nothing,
}

impl Workspace {
    /// What a click means, with the copy that is under the pointer.
    pub fn click_means(&self, on: Option<InstanceId>, press: Press) -> Click {
        if !press.is_secondary {
            match self.tool {
                Tool::PlaceOnFace => return Click::Rest,
                Tool::Measure => return Click::Measure,
                Tool::Ears => return Click::Ear,
                Tool::Cut if self.places_pins() => return Click::Pin,
                Tool::Cut if self.knife.is_some() => return Click::Nothing,
                _ => {}
            }
        }
        self.selecting(on, press)
    }

    /// The same without a tool.
    pub fn selecting(&self, on: Option<InstanceId>, press: Press) -> Click {
        let extends = press.shift || press.command;
        match on {
            // Clicking what is written on does not end the writing.
            Some(copy) if self.tool == Tool::Emboss && self.selection.copies.contains(&copy) => {
                Click::Nothing
            }
            // A menu is about everything that is selected.
            Some(copy) if press.is_secondary && self.selection.copies.contains(&copy) => Click::Nothing,
            Some(copy) => Click::Select(copy, extends),
            None if extends => Click::Nothing,
            None => Click::Deselect,
        }
    }

    /// What dragging with the left button means, from what was under the pointer when it began.
    pub fn drag_means(&self, on: Option<InstanceId>, press: Press) -> Drag {
        // With some ways to turn the view, the left button has nothing else to do.
        let is_empty = on.is_none() && self.prefs.mouse.leaves_left();
        if press.shift || is_empty {
            return Drag::Box;
        }
        match on {
            Some(copy) if matches!(self.tool, Tool::Select | Tool::Move | Tool::Emboss) => {
                Drag::Move(copy, press.command)
            }
            _ => Drag::Nothing,
        }
    }

    /// Selects the copies of the plate that have their middle in a box on the screen.
    pub fn select_in(
        &mut self,
        [from, to]: [Vec2; 2],
        extends: bool,
        on_screen: impl Fn(glam::Vec3) -> Option<Vec2>,
    ) {
        let (low, high) = (from.min(to), from.max(to));
        let is_in = |p: Vec2| p.cmpge(low).all() && p.cmple(high).all();
        let copies = self.document().on_plate(self.plate()).filter(|(_, copy)| {
            let bounds = self.world_bounds(copy);
            !bounds.is_empty() && on_screen(bounds.center()).is_some_and(is_in)
        });
        let inside: Vec<_> = copies.map(|(_, copy)| copy.id).collect();
        self.select(inside, extends);
    }

    /// Lets go of the selection, and goes to the plate at this place if there is one.
    pub fn click_plate(&mut self, at: Option<Vec2>) {
        self.run(Command::Deselect);
        if let Some((plate, _)) = at.and_then(|at| self.plate_under(at)) {
            self.set_plate(plate);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::workspace::tests::workspace;

    const LEFT: Press = Press { is_secondary: false, shift: false, command: false };
    const RIGHT: Press = Press { is_secondary: true, ..LEFT };
    const SHIFT: Press = Press { shift: true, ..LEFT };

    #[test]
    fn clicks_select_unless_a_tool_wants_them() {
        let mut w = workspace();
        w.run(Command::AddCube);
        let cube = w.document().instances().next().unwrap().1.id;
        assert_eq!(w.click_means(Some(cube), LEFT), Click::Select(cube, false));
        assert_eq!(w.click_means(Some(cube), SHIFT), Click::Select(cube, true));
        assert_eq!(w.click_means(Some(cube), RIGHT), Click::Nothing, "the menu is about the selection");
        assert_eq!(
            (w.click_means(None, LEFT), w.click_means(None, SHIFT)),
            (Click::Deselect, Click::Nothing)
        );
        for (command, click) in [
            (Command::PlaceOnFace, Click::Rest),
            (Command::Measure, Click::Measure),
            (Command::BrimEars, Click::Ear),
            (Command::Cut, Click::Nothing),
            (Command::Rotate, Click::Select(cube, false)),
        ] {
            w.run(command);
            assert_eq!(w.click_means(Some(cube), LEFT), click, "{command:?}");
        }
        w.run(Command::Measure);
        w.run(Command::Deselect);
        assert_eq!(w.click_means(Some(cube), RIGHT), Click::Select(cube, false));
    }

    #[test]
    fn drags_move_what_is_there_and_turn_the_view_elsewhere() {
        let mut w = workspace();
        w.run(Command::AddCube);
        let cube = w.document().instances().next().unwrap().1.id;
        assert_eq!(w.drag_means(Some(cube), LEFT), Drag::Move(cube, false));
        assert_eq!((w.drag_means(None, LEFT), w.drag_means(Some(cube), SHIFT)), (Drag::Nothing, Drag::Box));
        w.run(Command::Rotate);
        assert_eq!(w.drag_means(Some(cube), LEFT), Drag::Nothing);
    }

    #[test]
    fn a_box_selects_what_has_its_middle_in_it() {
        let mut w = workspace();
        w.run(Command::AddCube);
        w.run(Command::AddCube);
        w.run(Command::Arrange);
        crate::state::workspace::tests::settle(&mut w);
        let from_above = |p: glam::Vec3| Some(p.truncate());
        let middles: Vec<_> =
            w.document().instances().map(|(_, copy)| w.world_bounds(copy).center().truncate()).collect();
        w.select_in([middles[0] + 1.0, middles[0] - 1.0], false, from_above);
        assert_eq!(w.selection.copies.len(), 1);
        w.select_in([Vec2::splat(-1e3), Vec2::splat(1e3)], false, from_above);
        assert_eq!(w.selection.copies.len(), 2);
    }
}
