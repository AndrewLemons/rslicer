//! The section view: what it cuts away of the plate.

use glam::Vec3;
use rslicer_render::SectionPlane;

use super::workspace::Workspace;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Section {
    /// 0 to 2 for X to Z.
    pub axis: usize,
    /// 0 to 1 along the plate, or up to the highest point.
    pub at: f32,
    pub flipped: bool,
}

impl Default for Section {
    fn default() -> Self {
        Self { axis: 1, at: 0.5, flipped: true }
    }
}

impl Workspace {
    pub fn section(&self) -> Option<Section> {
        self.section
    }

    pub fn cut_away(&mut self, section: Option<Section>) {
        self.section = section.map(|section| Section { at: section.at.clamp(0.0, 1.0), ..section });
    }

    pub fn section_plane(&self) -> Option<SectionPlane> {
        let section = self.section?;
        let size = self.bed().size();
        let mut normal = Vec3::ZERO;
        normal[section.axis] = if section.flipped { -1.0 } else { 1.0 };
        let span = [size.x, size.y, self.height_on_show()];
        let mut point = self.plate_bounds(self.plate()).min;
        point[section.axis] += span[section.axis] * section.at;
        Some(SectionPlane { point, normal })
    }

    /// From where to where a section along an axis can be, in mm on the plate.
    pub fn section_span(&self, axis: usize) -> [f64; 2] {
        let bed = self.bed();
        if axis == 2 {
            [0.0, self.height_on_show().into()]
        } else {
            [bed.min[axis].into(), bed.max[axis].into()]
        }
    }

    /// Height of what is on the plate, in mm.
    fn height_on_show(&self) -> f32 {
        let plate = self.plate();
        if self.shows_toolpaths()
            && let Some(result) = self.result(plate)
        {
            return result.sliced.toolpath.bounds().max.z.max(1.0);
        }
        let copies = self.document().on_plate(plate).map(|(_, copy)| self.world_bounds(copy).max.z);
        copies.fold(1.0, f32::max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::command::Command;
    use crate::state::workspace::tests::workspace;

    #[test]
    fn a_section_goes_through_what_is_there() {
        let mut w = workspace();
        w.run(Command::AddCube);
        assert!(w.section_plane().is_none() && !w.is_on(Command::Section));
        w.run(Command::Section);
        assert!(w.is_on(Command::Section));
        let middle = w.section_plane().unwrap();
        assert_eq!(middle.normal, Vec3::NEG_Y);
        w.cut_away(Some(Section { axis: 2, at: 7.0, flipped: false }));
        let top = w.section_plane().unwrap();
        let copy = w.document().objects[0].instances[0].clone();
        assert_eq!((top.normal, top.point.z), (Vec3::Z, w.world_bounds(&copy).max.z));
        w.run(Command::Section);
        assert!(w.section().is_none());
    }
}
