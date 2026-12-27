//! What is shown at the objects themselves: the bar above the selection, and marks where something is wrong.

use glam::{DAffine3, DVec3, Vec3};
use rslicer_model::{Instance, InstanceId, ObjectId, PartKind};
use rslicer_render::{Aabb, Hatch, Ray};

use super::command::Command;
use super::picking;
use super::stage::{InspectorPage, Place, Surface};
use super::workspace::{Tool, Workspace, counted};
use crate::engine::{Fix, Problem, ProblemKind, Severity};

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
    (0, Edge::Low, "Align left"),
    (0, Edge::Middle, "Align centers horizontally"),
    (0, Edge::High, "Align right"),
    (1, Edge::Low, "Align front"),
    (1, Edge::Middle, "Align centers front to back"),
    (1, Edge::High, "Align back"),
];

/// Something is wrong with an object.
#[derive(Clone, PartialEq, Debug)]
pub struct ProblemMark {
    pub copy: InstanceId,
    pub severity: Severity,
    /// The worst problem in its own words.
    pub text: String,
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
        let crowd = self.crowd();
        let mut is_marked: Vec<bool> = crowd.bounds.iter().map(Aabb::is_empty).collect();
        for problem in self.problem_list() {
            let Some(object) = problem.object.filter(|_| problem.severity != Severity::Note) else {
                continue;
            };
            let mut concerned = crowd.concerned(object, &problem);
            if problem.kind == ProblemKind::NearEdge {
                let middle = self.plate_bounds(self.plate()).center();
                let offset =
                    |at: &usize| (crowd.bounds[*at].center() - middle).truncate().abs().max_element();
                concerned.sort_by(|a, b| offset(b).total_cmp(&offset(a)));
                concerned.truncate(1);
            } else if concerned.len() > MANY && !is_misplacement(&problem) {
                concerned.truncate(1);
            }
            for at in concerned {
                if std::mem::replace(&mut is_marked[at], true) {
                    continue;
                }
                marks.push(ProblemMark {
                    copy: crowd.copies[at].1.id,
                    severity: problem.severity,
                    text: problem.text.clone(),
                });
            }
        }
        marks
    }

    /// Points at the top of a copy in the world where a mark could stand: over its middle if there is something, and around it.
    pub fn tops_of(&self, copy: InstanceId) -> Vec<Vec3> {
        const SIDES: usize = 16;
        let Some((object, copy)) = self.document().instance(copy) else { return Vec::new() };
        let place = self.placement(copy);
        let bounds = self.world_bounds(copy);
        let middle = bounds.center().truncate();
        let mut sides: [Option<Vec3>; SIDES] = [None; SIDES];
        let mut top: Option<Vec3> = None;
        for part in object.solids() {
            let place = place * part.transform;
            for at in part.mesh.vertices() {
                let at = place.transform_point3(at.as_dvec3()).as_vec3();
                let side = (at.truncate() - middle).to_angle() / std::f32::consts::TAU;
                let side = (side.rem_euclid(1.0) * SIDES as f32) as usize % SIDES;
                // As if everything rose a little towards the middle.
                let rank = |at: Vec3| at.z - at.truncate().distance(middle) * 0.02;
                if sides[side].is_none_or(|known| rank(known) < rank(at)) {
                    sides[side] = Some(at);
                }
            }
            let back = place.inverse();
            let from = middle.extend(bounds.max.z + 1.0).as_dvec3();
            let ray = Ray {
                origin: back.transform_point3(from).as_vec3(),
                direction: back.transform_vector3(DVec3::NEG_Z).as_vec3(),
            };
            if let Some(hit) = picking::cast(&part.mesh, &ray) {
                let at = place.transform_point3(ray.at(hit.t).as_dvec3()).as_vec3();
                top = Some(top.filter(|known| known.z >= at.z).unwrap_or(at));
            }
        }
        let highest = bounds.max.z - 0.35 * bounds.size().z;
        top.into_iter().chain(sides.into_iter().flatten()).filter(|at| at.z >= highest).collect()
    }

    /// Selects the object of a mark, with everything that is wrong beside it.
    pub fn open_mark(&mut self, copy: InstanceId) {
        self.select([copy], false);
        self.show(Surface::Page(InspectorPage::Problems));
    }

    /// Copies that cannot be printed where they are, with what of them is in the wrong place: beyond the plate, below it, or
    /// in each other's way.
    pub fn misplaced(&self) -> Vec<(InstanceId, Hatch)> {
        let crowd = self.crowd();
        let mut is_wrong = vec![false; crowd.copies.len()];
        for problem in self.problems(self.plate()).filter(|problem| is_misplacement(problem)) {
            let Some(object) = problem.object else { continue };
            for at in crowd.concerned(object, problem) {
                is_wrong[at] = true;
            }
        }
        let wrong = crowd.copies.iter().zip(is_wrong).filter(|(_, is_wrong)| *is_wrong);
        wrong.map(|((_, copy), _)| (copy.id, self.wrong_part(copy))).collect()
    }

    /// Where a copy is that should not be there.
    fn wrong_part(&self, copy: &Instance) -> Hatch {
        /// So that faces which only touch are marked too, mm.
        const AIR: f32 = 0.6;
        let (own, mut room) = (self.world_bounds(copy), self.plate_bounds(self.plate()));
        (room.min.z, room.max.z) = (-0.01, f32::MAX);
        if own.min.cmplt(room.min).any() || own.max.cmpgt(room.max).any() {
            return Hatch { area: room, is_outside: true };
        }
        let others = self.document().on_plate(self.plate()).filter(|(_, other)| other.id != copy.id);
        let shared = others.map(|(_, other)| self.world_bounds(other)).filter(|other| meet(&own, other));
        let area = shared.fold(Aabb::EMPTY, |all, other| {
            all.union(Aabb { min: own.min.max(other.min) - AIR, max: own.max.min(other.max) + AIR })
        });
        Hatch { area, is_outside: false }
    }

    /// What is on the plate, with where each copy is.
    fn crowd(&self) -> Crowd<'_> {
        let plate = self.plate_bounds(self.plate());
        let copies: Vec<_> =
            self.document().on_plate(self.plate()).map(|(object, copy)| (object.id, &**copy)).collect();
        let bounds: Vec<Aabb> = copies.iter().map(|(_, copy)| self.world_bounds(copy)).collect();
        let is_bad = |(index, own): (usize, &Aabb)| {
            let is_inside = own.min.truncate().cmpge(plate.min.truncate()).all()
                && own.max.truncate().cmple(plate.max.truncate()).all();
            !is_inside || bounds.iter().enumerate().any(|(i, other)| i != index && meet(own, other))
        };
        let is_badly_placed = bounds.iter().enumerate().map(is_bad).collect();
        Crowd { copies, bounds, is_badly_placed }
    }
}

/// The copies on a plate. Made once for all of its problems, since each may be about any two of them.
struct Crowd<'a> {
    copies: Vec<(ObjectId, &'a Instance)>,
    bounds: Vec<Aabb>,
    /// Over the edge, or in the way of others.
    is_badly_placed: Vec<bool>,
}

/// With more copies than this, what is true for all of them is marked at one: a plate full of marks shows nothing.
const MANY: usize = 6;

impl Crowd<'_> {
    /// The copies that a problem of an object is about, by their places in the list: those that are badly placed if there
    /// are any, or else all. If it is about where they are, also what they are in the way of: it takes two.
    fn concerned(&self, object: ObjectId, problem: &Problem) -> Vec<usize> {
        let mut own: Vec<usize> = (0..self.copies.len()).filter(|at| self.copies[*at].0 == object).collect();
        if own.iter().any(|at| self.is_badly_placed[*at]) {
            own.retain(|at| self.is_badly_placed[*at]);
        }
        if !is_misplacement(problem) {
            return own;
        }
        let count = own.len();
        for (at, bounds) in self.bounds.iter().enumerate() {
            let is_met = |known: &usize| *known != at && meet(&self.bounds[*known], bounds);
            if !own[..count].contains(&at) && own[..count].iter().any(is_met) {
                own.push(at);
            }
        }
        own
    }
}

/// Whether an object cannot be printed because of where it is.
fn is_misplacement(problem: &Problem) -> bool {
    problem.severity == Severity::Error && matches!(problem.fix, Some(Fix::Arrange | Fix::DropToPlate))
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
    fn a_full_plate_is_no_forest_of_marks() {
        let mut w = workspace();
        w.run(Command::AddSphere);
        settle(&mut w);
        assert_eq!(w.problem_marks().len(), 1);
        w.run(Command::FillPlate);
        settle(&mut w);
        let count = w.document().on_plate(w.plate()).count();
        assert!(count > MANY && w.problem_marks().len() <= 2, "{count} copies: {:#?}", w.problem_marks());
    }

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
        let wrong = w.misplaced();
        assert!(matches!(wrong[..], [(id, Hatch { is_outside: true, .. })] if id == copy), "{wrong:?}");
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
        let ids: Vec<_> = wrong.iter().map(|(id, _)| *id).collect();
        assert!(ids.contains(&near) && ids.contains(&sphere), "{wrong:?}");
        assert!(far.iter().all(|id| !ids.contains(id)));
        let own = w.world_bounds(w.document().instance(near).unwrap().1);
        for (_, hatch) in &wrong {
            assert!(!hatch.is_outside && hatch.area.size().x < own.size().x + 2.0, "{hatch:?}");
        }
        let marked: Vec<_> = w.problem_marks().into_iter().map(|mark| mark.copy).collect();
        assert!(marked.contains(&near) && marked.contains(&sphere), "both say so");
        assert!(w.tops_of(near).iter().all(|at| (at.z - own.max.z).abs() < 1e-3));
    }
}
