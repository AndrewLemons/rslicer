//! What is shown at the objects themselves: the bar above the selection, and marks where something is wrong.

use glam::{DAffine3, DVec3, Vec3};
use rslicer_model::{Instance, InstanceId, ObjectId, PartKind};
use rslicer_render::Aabb;

use super::command::Command;
use super::stage::{InspectorPage, Place, Surface};
use super::workspace::{Tool, Workspace, counted};
use crate::engine::{Fix, Severity};

/// What is most likely next with the selection.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct AtHand {
    /// "3 objects", or what a part is for. Nothing for one object, which can be seen.
    pub title: String,
    pub commands: Vec<Command>,
    /// Several objects can be lined up.
    pub can_align: bool,
    /// What the part does can be changed.
    pub can_change_kind: bool,
    /// The filament of the selection, if it has one of several. `Some(None)` if it is not the same for all of it.
    pub filament: Option<Option<usize>>,
}

/// A side or the middle to line objects up at.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Edge {
    Low,
    Middle,
    High,
}

pub const ALIGNMENTS: [(usize, Edge, &str); 6] = [
    (0, Edge::Low, "Left edges"),
    (0, Edge::Middle, "Middles, left to right"),
    (0, Edge::High, "Right edges"),
    (1, Edge::Low, "Front edges"),
    (1, Edge::Middle, "Middles, front to back"),
    (1, Edge::High, "Back edges"),
];

/// Something is wrong with an object.
#[derive(Clone, PartialEq, Debug)]
pub struct ProblemMark {
    pub copy: InstanceId,
    pub severity: Severity,
    /// The worst problem in its own words.
    pub text: String,
    /// Where the mark stands: above the middle of the object.
    pub at: Vec3,
}

impl Workspace {
    /// `None` while nothing is selected, or a tool shows its own options.
    pub fn at_hand(&self) -> Option<AtHand> {
        let is_free = self.tool == Tool::Select && self.matching.is_none();
        if !is_free
            || self.selection.is_empty()
            || self.is_viewing()
            || self.stage().place() != Place::Prepare
        {
            return None;
        }
        let has_choice = self.document().filament_count() > 1;
        let filament = has_choice.then(|| self.selected_filament());
        if let Some((_, part, _)) = self.selected_part() {
            // Only what is printed, or changes how, has a filament.
            let is_printed = matches!(part.kind, PartKind::Solid | PartKind::Modifier);
            let own = self.can(Command::EditLettering).then_some(Command::EditLettering);
            return Some(AtHand {
                title: super::workspace::kind_label(part.kind).into(),
                commands: own.into_iter().chain([Command::OwnSettings, Command::Delete]).collect(),
                can_change_kind: true,
                filament: filament.filter(|_| is_printed),
                ..AtHand::default()
            });
        }
        let count = self.selection.copies.len();
        if count > 1 {
            return Some(AtHand {
                title: counted(count, "object"),
                commands: vec![Command::Arrange, Command::Duplicate],
                can_align: true,
                filament,
                ..AtHand::default()
            });
        }
        let own = self.can(Command::EditLettering).then_some(Command::EditLettering);
        let commands = own.into_iter().chain([Command::PlaceOnFace, Command::Duplicate]).collect();
        Some(AtHand { commands, filament, ..AtHand::default() })
    }

    /// Lines the selected copies up along X or Y, at the outermost edge or in the middle of all of them.
    pub fn align(&mut self, axis: usize, edge: Edge) {
        let plate = self.plate();
        let document = self.document().clone();
        let chosen: Vec<_> = self
            .selected()
            .filter_map(|id| document.instance(id))
            .filter(|(_, copy)| copy.plate == Some(plate))
            .map(|(object, copy)| (copy.id, object.bounds(&copy.transform)))
            .collect();
        let place = |low: f64, high: f64| match edge {
            Edge::Low => low,
            Edge::Middle => (low + high) / 2.0,
            Edge::High => high,
        };
        let low = chosen.iter().map(|(_, b)| b.min[axis]).fold(f64::INFINITY, f64::min);
        let high = chosen.iter().map(|(_, b)| b.max[axis]).fold(f64::NEG_INFINITY, f64::max);
        if chosen.len() < 2 {
            return;
        }
        self.edit("Align", None, |d| {
            for (id, bounds) in &chosen {
                let mut by = DVec3::ZERO;
                by[axis] = place(low, high) - place(bounds.min[axis], bounds.max[axis]);
                d.edit_instances(&[*id], |_, copy| {
                    copy.transform = DAffine3::from_translation(by) * copy.transform;
                });
            }
        });
    }

    /// The objects on the plate that something is wrong with, each with the worst of it.
    pub fn problem_marks(&self) -> Vec<ProblemMark> {
        let mut marks: Vec<ProblemMark> = Vec::new();
        for problem in self.problem_list() {
            let Some(object) = problem.object.filter(|_| problem.severity != Severity::Note) else {
                continue;
            };
            for copy in self.concerned(object) {
                let bounds = self.world_bounds(copy);
                if bounds.is_empty() || marks.iter().any(|mark| mark.copy == copy.id) {
                    continue;
                }
                marks.push(ProblemMark {
                    copy: copy.id,
                    severity: problem.severity,
                    text: problem.text.clone(),
                    at: bounds.center().with_z(bounds.max.z),
                });
            }
        }
        marks
    }

    /// Selects the object of a mark, with everything that is wrong beside it.
    pub fn open_mark(&mut self, copy: InstanceId) {
        self.select([copy], false);
        self.show(Surface::Page(InspectorPage::Problems));
    }

    /// Copies that cannot be printed where they are: beyond the plate, below it, or in each other's way.
    pub fn misplaced(&self) -> Vec<InstanceId> {
        let is_place = |fix| matches!(fix, Some(Fix::Arrange | Fix::DropToPlate));
        let wrong = self.problems(self.plate()).filter(|p| p.severity == Severity::Error && is_place(p.fix));
        let mut copies: Vec<&Instance> =
            wrong.filter_map(|p| p.object).flat_map(|id| self.concerned(id)).collect();
        // It takes two to be in each other's way.
        let bounds: Vec<Aabb> = copies.iter().map(|copy| self.world_bounds(copy)).collect();
        for (_, copy) in self.document().on_plate(self.plate()) {
            let own = self.world_bounds(copy);
            if !copies.iter().any(|known| known.id == copy.id) && bounds.iter().any(|it| meet(it, &own)) {
                copies.push(copy);
            }
        }
        copies.into_iter().map(|copy| copy.id).collect()
    }

    /// The copies of an object that its problems are about: those over the edge or in the way of others if there are any, or
    /// else all.
    fn concerned(&self, object: ObjectId) -> Vec<&Instance> {
        let plate = self.plate_bounds(self.plate());
        let all: Vec<_> = self.document().on_plate(self.plate()).collect();
        let bounds: Vec<Aabb> = all.iter().map(|(_, copy)| self.world_bounds(copy)).collect();
        let is_badly_placed = |index: usize| {
            let (min, max) = (bounds[index].min, bounds[index].max);
            let is_inside =
                min.x >= plate.min.x && min.y >= plate.min.y && max.x <= plate.max.x && max.y <= plate.max.y;
            !is_inside
                || bounds.iter().enumerate().any(|(i, other)| i != index && meet(&bounds[index], other))
        };
        let own: Vec<usize> = (0..all.len()).filter(|i| all[*i].0.id == object).collect();
        let bad: Vec<usize> = own.iter().copied().filter(|i| is_badly_placed(*i)).collect();
        let chosen = if bad.is_empty() { own } else { bad };
        chosen.into_iter().map(|i| &**all[i].1).collect()
    }
}

fn meet(a: &Aabb, b: &Aabb) -> bool {
    a.min.cmple(b.max).all() && a.max.cmpge(b.min).all()
}

#[cfg(test)]
mod tests {
    use rslicer_model::PartKind;

    use super::*;
    use crate::engine::Shape;
    use crate::state::workspace::tests::{settle, workspace};

    #[test]
    fn the_bar_offers_what_fits_the_selection() {
        let mut w = workspace();
        assert_eq!(w.at_hand(), None);
        w.run(Command::AddCube);
        let one = w.at_hand().unwrap();
        assert_eq!(
            (one.title.as_str(), &one.commands[..]),
            ("", &[Command::PlaceOnFace, Command::Duplicate][..])
        );
        assert_eq!(one.filament, None, "there is only one");
        w.add_filament();
        assert_eq!(w.at_hand().unwrap().filament, Some(Some(0)));
        w.run(Command::Duplicate);
        w.run(Command::SelectAll);
        let both = w.at_hand().unwrap();
        assert!(both.title == "2 objects" && both.can_align);
        let object = w.document().objects[0].id;
        w.add_part(object, PartKind::SupportBlocker, Shape::Cube);
        let part = w.at_hand().unwrap();
        assert!(part.can_change_kind && part.filament.is_none() && !part.title.is_empty());
        w.run(Command::Move);
        assert_eq!(w.at_hand(), None, "the tool has options of its own");
    }

    #[test]
    fn objects_line_up_at_the_outermost_edge() {
        let mut w = workspace();
        for _ in 0..3 {
            w.run(Command::AddCube);
        }
        w.run(Command::Arrange);
        settle(&mut w);
        w.run(Command::Select);
        w.run(Command::SelectAll);
        let edges = |w: &Workspace| -> Vec<f64> {
            w.document().instances().map(|(o, c)| o.bounds(&c.transform).min.y).collect()
        };
        let lowest = edges(&w).into_iter().fold(f64::INFINITY, f64::min);
        w.align(1, Edge::Low);
        assert!(edges(&w).iter().all(|y| (y - lowest).abs() < 1e-9));
        assert_eq!(w.undo_label(), Some("Align"));
    }

    #[test]
    fn what_is_beyond_the_plate_is_marked_and_misplaced() {
        let mut w = workspace();
        w.run(Command::AddCube);
        settle(&mut w);
        assert!(w.problem_marks().is_empty() && w.misplaced().is_empty());
        let copy = w.document().objects[0].instances[0].id;
        w.transform_selection("Move", None, false, |placed| {
            DAffine3::from_translation(DVec3::X * 1000.0) * placed.transform
        });
        settle(&mut w);
        assert_eq!(w.misplaced(), [copy]);
        let marks = w.problem_marks();
        assert_eq!((marks.len(), marks[0].copy, marks[0].severity), (1, copy, Severity::Error));
        w.run(Command::Deselect);
        w.open_mark(copy);
        assert!(w.selection.copies.contains(&copy));
    }

    #[test]
    fn both_objects_that_meet_are_misplaced_and_their_other_copies_are_not() {
        let mut w = workspace();
        w.run(Command::AddCube);
        w.run(Command::Duplicate);
        settle(&mut w);
        let far = w.selection.copies.clone();
        w.run(Command::AddSphere);
        settle(&mut w);
        assert!(w.misplaced().is_empty());
        let copies = |w: &Workspace| w.document().on_plate(w.plate()).map(|(_, c)| c.id).collect::<Vec<_>>();
        let near =
            *copies(&w).iter().find(|id| !far.contains(id) && !w.selection.copies.contains(id)).unwrap();
        let center = |w: &Workspace, id| {
            let copy = w.document().on_plate(w.plate()).find(|(_, c)| c.id == id).unwrap().1;
            w.world_bounds(copy).center()
        };
        let sphere = *w.selection.copies.iter().next().unwrap();
        let by = (center(&w, near) - center(&w, sphere)).with_z(0.0);
        w.transform_selection("Move", None, false, |p| {
            DAffine3::from_translation(by.as_dvec3()) * p.transform
        });
        settle(&mut w);
        let wrong = w.misplaced();
        assert!(wrong.contains(&near) && wrong.contains(&sphere), "{wrong:?}");
        assert!(far.iter().all(|id| !wrong.contains(id)));
    }
}
