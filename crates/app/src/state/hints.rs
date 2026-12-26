//! What the tool in use is called and what a click will do.

use rslicer_ui::Icon;

use super::command::Command;
use super::section::Section;
use super::workspace::{Joint, Medium, Tip, Tool, Workspace, counted};

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Hint {
    pub icon: Icon,
    pub title: &'static str,
    /// What a click or a drag does now, or what is missing.
    pub text: String,
    /// Keys that change it: "shift", "Erase".
    pub keys: &'static [(&'static str, &'static str)],
}

const SNAP: &[(&str, &str)] = &[("shift", "Snap")];

impl Section {
    pub fn hint() -> Hint {
        Hint { icon: Command::Section.icon(), title: "Section", text: String::new(), keys: &[] }
    }
}

/// What can be painted with, from state 1 on. Without the filaments, which have names of their own.
pub fn paint_names(medium: Medium) -> &'static [&'static str] {
    match medium {
        Medium::Supports => &["Support", "Block"],
        Medium::Seam => &["Seam", "Block"],
        Medium::Fuzzy => &["Fuzzy"],
        Medium::Color => &[],
    }
}

impl Workspace {
    /// `None` while no tool is in use.
    pub fn hint(&self) -> Option<Hint> {
        let nothing = self.selection.is_empty();
        let (title, text, keys): (_, String, &'static [_]) = match self.tool {
            Tool::Select if self.matching.is_some() => {
                ("Colors", "Choose a filament for each color of the model".into(), &[])
            }
            Tool::Select => return None,
            Tool::Move if nothing => ("Move", "Click an object to move it".into(), &[]),
            Tool::Rotate if nothing => ("Rotate", "Click an object to turn it".into(), &[]),
            Tool::Scale if nothing => ("Scale", "Click an object to change its size".into(), &[]),
            Tool::Move => ("Move", "Drag an arrow, or type a distance".into(), SNAP),
            Tool::Rotate => ("Rotate", "Drag a ring, or type an angle".into(), SNAP),
            Tool::Scale => ("Scale", "Drag a handle, or type a percentage".into(), SNAP),
            Tool::PlaceOnFace => ("Lay flat", "Click the face that should lie on the plate".into(), &[]),
            Tool::Measure => {
                let text = match self.marks().len() {
                    0 => "Click a corner, edge, circle or face",
                    1 => "Click another one to measure to",
                    _ => "Click something to start over",
                };
                ("Measure", text.into(), &[])
            }
            Tool::Arrange if self.is_plate_locked() => {
                ("Arrange", "This plate is locked, so everything stays where it is".into(), &[])
            }
            Tool::Arrange => ("Arrange", "Every change here arranges the plate again".into(), &[]),
            Tool::Orient => {
                let count = self.selection.copies.len();
                let what =
                    if count == 0 { "everything on the plate".into() } else { counted(count, "object") };
                let side = if count > 1 { "their best side" } else { "its best side" };
                ("Orient", format!("Turns {what} to {side}"), &[])
            }
            Tool::Layers if self.ladder.is_none() && nothing => {
                ("Layer heights", "Click an object to change its layers".into(), &[])
            }
            Tool::Layers if self.ladder.is_none() => {
                ("Layer heights", "The settings of this object have to be fixed first".into(), &[])
            }
            Tool::Layers => {
                let keys = &[("shift", "Smooth"), ("alt", "Reset")];
                ("Layer heights", "Draw on the curve to change them".into(), keys)
            }
            Tool::Ears => {
                let text = match self.ears.as_ref().map(|work| work.outline.is_empty()) {
                    None => "Click an object to give it brim ears",
                    Some(true) => "This object does not touch the plate",
                    Some(false) => "Click next to a corner that could lift",
                };
                ("Brim ears", text.into(), &[("alt", "Remove")])
            }
            Tool::Emboss => {
                let work = self.lettering.as_ref();
                let is_on_model = work.is_some_and(|work| work.has_surface());
                let text = if is_on_model { "Drag it along the surface" } else { "Drag it on the plate" };
                (if self.is_drawing() { "Drawing" } else { "Text" }, text.into(), &[])
            }
            Tool::Cut if self.knife.is_none() => ("Cut", "Click an object to cut it".into(), &[]),
            Tool::Cut if self.places_pins() => {
                let text = match self.knife.as_ref().map_or(0, |knife| knife.pins.len()) {
                    0 => "Click the cut to place pins".into(),
                    count => format!("{}. Click the cut to add or remove one", counted(count, "pin")),
                };
                ("Cut", text, SNAP)
            }
            Tool::Cut => ("Cut", "Drag the arrows to place the cut".into(), SNAP),
            Tool::Combine if self.combinable().len() < 2 => {
                ("Join or subtract", "Select two objects that touch, or one with several parts".into(), &[])
            }
            Tool::Combine => {
                let names = super::workspace::listed(&self.combinable());
                ("Join or subtract", format!("Makes one of {names}"), &[])
            }
            Tool::Simplify => {
                let text = match self.draft {
                    Some(_) => "Fewer triangles, and nearly the same shape",
                    None => "Click an object to simplify it",
                };
                ("Simplify", text.into(), &[])
            }
            Tool::Paint(medium) => {
                let text = match self.easel.brush.tip {
                    Tip::Round => "Paint what you see inside the circle",
                    Tip::Ball => "Paint every surface within the sphere",
                    Tip::Fill => "Click a face to paint it up to its edges",
                    Tip::Band => "Paint everything between two heights",
                };
                (medium.label(), text.into(), &[("shift", "Erase"), ("alt", "Scroll for size")])
            }
        };
        Some(Hint { icon: self.tool_icon(), title, text, keys })
    }

    fn tool_icon(&self) -> Icon {
        let command = match self.tool {
            Tool::Select => return Icon::Palette,
            Tool::Move => Command::Move,
            Tool::Rotate => Command::Rotate,
            Tool::Scale => Command::Scale,
            Tool::PlaceOnFace => return Icon::LayFlat,
            Tool::Arrange => Command::Arrange,
            Tool::Orient => return Icon::Orient,
            Tool::Measure => Command::Measure,
            Tool::Layers => Command::LayerHeights,
            Tool::Ears => Command::BrimEars,
            Tool::Emboss if self.is_drawing() => Command::AddDrawing,
            Tool::Emboss => Command::AddText,
            Tool::Cut => Command::Cut,
            Tool::Combine => Command::Combine,
            Tool::Simplify => Command::Simplify,
            Tool::Paint(Medium::Supports) => Command::PaintSupports,
            Tool::Paint(Medium::Seam) => Command::PaintSeam,
            Tool::Paint(Medium::Color) => Command::PaintColor,
            Tool::Paint(Medium::Fuzzy) => Command::PaintFuzzy,
        };
        command.icon()
    }

    /// Whether clicks on the cut place pins.
    pub fn places_pins(&self) -> bool {
        self.tool == Tool::Cut && self.knife.as_ref().is_some_and(|knife| knife.joint == Joint::Pins)
    }

    fn is_plate_locked(&self) -> bool {
        self.document().plate(self.plate()).is_some_and(|plate| plate.locked)
    }

    fn is_drawing(&self) -> bool {
        use super::workspace::Motif;
        self.lettering.as_ref().is_some_and(|work| matches!(work.recipe.motif, Motif::Drawing(_)))
    }
}

/// "12,345".
pub fn thousands(count: usize) -> String {
    let digits = count.to_string();
    let mut out = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::command::Command;
    use crate::state::workspace::tests::workspace;

    #[test]
    fn every_tool_says_what_a_click_does() {
        let mut w = workspace();
        assert_eq!(w.hint(), None);
        w.run(Command::AddCube);
        let tools = {
            use Command::*;
            [Move, Rotate, Scale, PlaceOnFace, Measure, LayerHeights, BrimEars, Cut, Simplify, PaintColor]
        };
        for command in tools.into_iter().chain([Command::Arrange, Command::Orient]) {
            w.run(Command::Select);
            w.run(command);
            let hint = w.hint().unwrap_or_else(|| panic!("{command:?}"));
            assert!(!hint.title.is_empty() && !hint.text.is_empty(), "{command:?}: {hint:?}");
            assert!(!hint.text.ends_with('.'), "{hint:?}");
        }
        w.run(Command::Select);
        w.run(Command::AddCube);
        w.run(Command::Deselect);
        w.run(Command::Move);
        assert!(w.hint().is_some_and(|hint| hint.text.starts_with("Click an object")), "it asks for one");
    }

    #[test]
    fn numbers_are_grouped() {
        assert_eq!([0, 999, 1000, 1234567].map(thousands), ["0", "999", "1,000", "1,234,567"]);
    }
}
