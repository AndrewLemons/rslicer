//! The exact numbers of the tools that move, turn and scale.

use glam::{DAffine3, DVec3, Vec3};
use rslicer_render::GizmoDrag;

use super::workspace::{Tool, Workspace, angles};

/// Position, rotation or size of what is selected. Of the first of several objects, but a change applies to all.
#[derive(Clone, PartialEq, Debug)]
pub struct Numbers {
    pub title: &'static str,
    pub unit: &'static str,
    /// For X, Y and Z.
    pub values: [f64; 3],
    /// How large it is compared with the model as it came, for the scale tool.
    pub percents: Option<[f64; 3]>,
    pub is_for_several: bool,
}

/// Numbers typed for the axes of a tool, before they count. They say by how much: 12 mm further, 45° more, 150% of the size.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Typing {
    axis: usize,
    texts: [String; 3],
}

impl Typing {
    /// Where the next digit goes: 0 to 2 for X to Z.
    pub fn axis(&self) -> usize {
        self.axis
    }

    pub fn text(&self) -> &str {
        &self.texts[self.axis]
    }
}

/// Steps that are sealed right away do not need tags of their own.
const TYPED: u64 = 0x5C_A1E;

impl Workspace {
    /// `None` unless one of these tools is in use on something.
    pub fn numbers(&self) -> Option<Numbers> {
        let (transform, bounds) = self.first_placed()?;
        let (title, unit, values) = match self.tool {
            Tool::Move => ("Position", "mm", bounds.center().with_z(bounds.min.z)),
            Tool::Rotate => ("Rotation", "°", angles(&transform)),
            Tool::Scale => ("Size", "mm", bounds.size()),
            _ => return None,
        };
        let (scale, _, _) = transform.to_scale_rotation_translation();
        Some(Numbers {
            title,
            unit,
            values: values.to_array(),
            percents: (self.tool == Tool::Scale).then(|| (scale.abs() * 100.0).to_array()),
            is_for_several: self.selection.copies.len() > 1,
        })
    }

    /// Changes the number of an axis. Changes with the same tag become one step, until [`Self::seal`].
    pub fn set_number(&mut self, axis: usize, value: f64, tag: Option<u64>) {
        let Some(was) = self.numbers().map(|numbers| numbers.values[axis]) else { return };
        match self.tool {
            Tool::Rotate => self.turn_to(axis, value, tag),
            Tool::Scale if value > 0.0 && was > 0.0 => self.scale_by(axis, value / was, tag),
            Tool::Move => {
                let mut by = DVec3::ZERO;
                by[axis] = value - was;
                self.transform_selection("Move", tag, false, |placed| {
                    DAffine3::from_translation(by) * placed.transform
                });
            }
            _ => {}
        }
    }

    pub fn set_percent(&mut self, axis: usize, percent: f64, tag: Option<u64>) {
        let was = self.numbers().and_then(|numbers| numbers.percents).map(|percents| percents[axis]);
        if let Some(was) = was
            && percent > 0.0
        {
            self.scale_by(axis, percent / was.max(1e-4), tag);
        }
    }

    // ---- Typing while a handle is in use ----

    pub fn typing(&self) -> Option<&Typing> {
        self.typing.as_ref()
    }

    /// Takes a character for a number, starting with this axis if nothing was typed so far. Returns whether it is part of one.
    pub fn type_number(&mut self, text: &str, axis: usize) -> bool {
        let is_part = !text.is_empty() && text.chars().all(|c| c.is_ascii_digit() || "-.,".contains(c));
        // A comma or a minus alone may be meant for something else until there is a number.
        let begins = text.starts_with(|c: char| c.is_ascii_digit() || c == '-' || c == '.');
        if !is_part || self.typing.is_none() && (!begins || self.numbers().is_none()) {
            return false;
        }
        let typing = self.typing.get_or_insert_with(|| Typing { axis: axis.min(2), ..Typing::default() });
        typing.texts[typing.axis].push_str(&text.replace(',', "."));
        true
    }

    pub fn erase_number(&mut self) {
        let Some(typing) = &mut self.typing else { return };
        typing.texts[typing.axis].pop();
        if typing.texts.iter().all(String::is_empty) {
            self.typing = None;
        }
    }

    /// Goes to the next axis, or with -1 to the one before. What was typed stays.
    pub fn next_number(&mut self, by: isize) {
        if let Some(typing) = &mut self.typing {
            typing.axis = (typing.axis as isize + by).rem_euclid(3) as usize;
        }
    }

    /// Returns whether there was something to forget.
    pub fn forget_numbers(&mut self) -> bool {
        self.typing.take().is_some()
    }

    /// Numbers go with the tool and the selection they were typed for.
    pub(super) fn sync_typing(&mut self) {
        if self.typing.is_some() && self.numbers().is_none() {
            self.typing = None;
        }
    }

    /// Moves, turns or scales by what was typed, as one step.
    pub fn take_numbers(&mut self) {
        let Some(typing) = self.typing.take() else { return };
        let numbers = typing.texts.map(|text| text.parse::<f32>().ok().filter(|n| n.is_finite()));
        if numbers.iter().all(Option::is_none) || self.numbers().is_none() {
            return;
        }
        self.seal();
        match self.tool {
            Tool::Move => {
                let by = numbers.map(Option::unwrap_or_default);
                let (from, center) = (self.grab(), self.selection_bounds().center());
                self.drag(&from, center, GizmoDrag::Translate(by.into()), TYPED);
                self.drop_selection();
            }
            Tool::Rotate => {
                for (axis, degrees) in numbers.into_iter().enumerate() {
                    if let Some(degrees) = degrees.filter(|degrees| *degrees != 0.0) {
                        let (from, center) = (self.grab(), self.selection_bounds().center());
                        let turn = GizmoDrag::Rotate(Vec3::AXES[axis], degrees.to_radians());
                        self.drag(&from, center, turn, TYPED);
                    }
                }
            }
            _ => {
                for (axis, percent) in numbers.into_iter().enumerate() {
                    if let Some(percent) = percent.filter(|percent| *percent > 0.0) {
                        self.scale_by(axis, f64::from(percent) / 100.0, Some(TYPED));
                    }
                }
            }
        }
        self.seal();
    }

    pub fn keeps_proportions(&self) -> bool {
        !self.scales_freely
    }

    pub fn keep_proportions(&mut self, is_on: bool) {
        self.scales_freely = !is_on;
    }

    /// Scales along a world axis, or evenly while proportions are kept.
    fn scale_by(&mut self, axis: usize, factor: f64, tag: Option<u64>) {
        let factor = factor as f32;
        let mut factors = Vec3::ONE;
        if self.keeps_proportions() {
            factors = Vec3::splat(factor);
        } else {
            factors[axis] = factor;
        }
        let (from, center) = (self.grab(), self.selection_bounds().center());
        if tag.is_none() {
            self.seal();
        }
        self.drag(&from, center, GizmoDrag::Scale(factors), tag.unwrap_or(TYPED));
        if tag.is_none() {
            self.seal();
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::state::command::Command;
    use crate::state::workspace::tests::workspace;

    #[test]
    fn sizes_are_typed_evenly_or_for_one_axis() {
        let mut w = workspace();
        w.run(Command::AddCube);
        assert!(w.numbers().is_none(), "no such tool");
        w.run(Command::Scale);
        let was = w.numbers().unwrap();
        let near = |a: [f64; 3], b: [f64; 3]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.01);
        assert!(near(was.percents.unwrap(), [100.0; 3]) && was.title == "Size");
        let [x, y, z] = was.values;
        w.set_number(0, x * 2.0, None);
        assert!(near(w.numbers().unwrap().values, [x * 2.0, y * 2.0, z * 2.0]));
        w.keep_proportions(false);
        w.set_percent(2, 100.0, None);
        assert!(near(w.numbers().unwrap().values, [x * 2.0, y * 2.0, z]));
        w.set_number(0, -5.0, None);
        assert!(near(w.numbers().unwrap().values, [x * 2.0, y * 2.0, z]), "that is no size");
        w.undo();
        w.undo();
        assert!(near(w.numbers().unwrap().values, was.values), "each was a step");
        w.run(Command::Move);
        w.set_number(0, 40.0, None);
        assert!((w.numbers().unwrap().values[0] - 40.0).abs() < 0.01);
    }

    #[test]
    fn numbers_typed_at_a_handle_say_by_how_much() {
        let mut w = workspace();
        assert!(!w.type_number("5", 0), "no tool");
        w.run(Command::AddCube);
        w.run(Command::Move);
        let was = w.numbers().unwrap().values;
        assert!(!w.type_number("m", 0) && !w.type_number(",", 0));
        for text in ["-", "1", "2", ",", "5"] {
            assert!(w.type_number(text, 0));
        }
        assert_eq!((w.typing().unwrap().axis(), w.typing().unwrap().text()), (0, "-12.5"));
        w.next_number(1);
        w.type_number("30", 0);
        assert_eq!(w.numbers().unwrap().values, was, "not before it is confirmed");
        w.take_numbers();
        let now = w.numbers().unwrap().values;
        assert!((now[0] - was[0] + 12.5).abs() < 1e-3 && (now[1] - was[1] - 30.0).abs() < 1e-3, "{now:?}");
        assert!(w.typing().is_none());
        w.undo();
        assert!((w.numbers().unwrap().values[0] - was[0]).abs() < 1e-3, "one step for all axes");

        w.run(Command::Scale);
        w.type_number("150", 2);
        w.take_numbers();
        assert!((w.numbers().unwrap().percents.unwrap()[0] - 150.0).abs() < 0.1, "proportions are kept");
        w.run(Command::Rotate);
        w.type_number("9", 2);
        w.escape();
        assert!(w.typing().is_none() && w.numbers().is_some(), "only the number is gone");
        w.type_number("9", 2);
        w.erase_number();
        assert!(w.typing().is_none());
    }
}
