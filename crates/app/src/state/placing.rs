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
}
