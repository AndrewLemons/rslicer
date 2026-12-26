//! Measuring between features of models, and what the result can be used for.

use glam::{DAffine3, DVec3, Vec2};
use rslicer_mesh::{Feature, Measurement, RestingFace, mate, measure};
use rslicer_model::{InstanceId, PartId};

use super::workspace::Workspace;

/// Distances on the screen at which corners, and edges and circles, attract the pointer.
const CORNER: f32 = 10.0;
const EDGE: f32 = 7.0;
/// Pieces that circles are drawn with.
const PIECES: usize = 64;

/// A feature of a part, in the coordinates of its mesh, so that it stays with the part.
#[derive(Clone, PartialEq, Debug)]
pub struct Marked {
    pub copy: InstanceId,
    pub part: PartId,
    pub feature: Feature,
}

/// What was picked with the measuring tool.
#[derive(Default, Debug)]
pub struct Ruler {
    marks: Vec<Marked>,
    /// Circles count as they are, not as their middle.
    is_exact: bool,
}

/// What the measuring tool has to say.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Readings {
    /// What was picked, each with its own size: "Edge 20.00 mm".
    pub picked: Vec<String>,
    /// Name and value of what is between the two, the most important one first.
    pub between: Vec<(&'static str, String)>,
    /// Whether circles are measured from their middle. `None` without circles.
    pub from_middle: Option<bool>,
    /// The first can be moved until its face touches the second.
    pub can_join: bool,
}

pub fn millimeters(length: f64) -> String {
    format!("{length:.2} mm")
}

/// The feature that is meant by the pointer: a corner, edge or circle that is close on the screen, or else the last of the
/// list, the face itself.
pub fn meant(list: &[Feature], pointer: Vec2, on_screen: impl Fn(DVec3) -> Option<Vec2>) -> Option<&Feature> {
    let mut line = (EDGE, None);
    for feature in list {
        let points: Vec<Option<Vec2>> = outline(feature).into_iter().map(&on_screen).collect();
        for pair in points.windows(2) {
            if let [Some(a), Some(b)] = pair {
                let distance = from_line(pointer, *a, *b);
                if distance < line.0 {
                    line = (distance, Some(feature));
                }
            }
        }
    }
    line.1.or(list.last())
}

/// The corner that is meant by the pointer, if one is.
pub fn corner(list: &[Feature], pointer: Vec2, on_screen: impl Fn(DVec3) -> Option<Vec2>) -> Option<Feature> {
    let ends = list.iter().filter_map(|feature| match feature {
        Feature::Edge { ends, .. } => Some(*ends),
        _ => None,
    });
    let near = ends.flatten().filter_map(|end| Some((on_screen(end)?.distance(pointer), end)));
    let near = near.filter(|(distance, _)| *distance < CORNER).min_by(|a, b| a.0.total_cmp(&b.0));
    near.map(|(_, end)| Feature::Point(end))
}

/// The line that shows a feature. Nothing for faces and points.
pub fn outline(feature: &Feature) -> Vec<DVec3> {
    match *feature {
        Feature::Edge { ends, .. } => ends.to_vec(),
        Feature::Circle { centre, normal, radius } => {
            let x = normal.any_orthonormal_vector();
            let y = normal.cross(x);
            let at = |i: usize| i as f64 * std::f64::consts::TAU / PIECES as f64;
            (0..=PIECES).map(|i| centre + (x * at(i).cos() + y * at(i).sin()) * radius).collect()
        }
        Feature::Point(_) | Feature::Face { .. } => Vec::new(),
    }
}

fn from_line(p: Vec2, a: Vec2, b: Vec2) -> f32 {
    let along = b - a;
    let t = ((p - a).dot(along) / along.length_squared().max(1e-6)).clamp(0.0, 1.0);
    p.distance(a + along * t)
}

/// The face to lie on that a ray meets, also where the hull spans a hollow. All in the coordinates of the object.
pub fn face_under(faces: &[RestingFace], origin: DVec3, direction: DVec3) -> Option<DVec3> {
    let is_met = |face: &&RestingFace| {
        let slope = face.normal.dot(direction);
        if slope >= -1e-9 {
            return false;
        }
        let at = origin + direction * ((face.centre - origin).dot(face.normal) / slope);
        let ends = face.outline.iter().zip(face.outline.iter().cycle().skip(1));
        ends.into_iter().all(|(a, b)| (*b - *a).cross(at - *a).dot(face.normal) >= 0.0)
    };
    faces.iter().find(is_met).map(|face| face.normal)
}

fn describe(feature: &Feature) -> String {
    match feature {
        Feature::Point(p) => format!("Corner at {:.2}, {:.2}, {:.2}", p.x, p.y, p.z),
        Feature::Edge { ends, .. } => format!("Edge {}", millimeters(ends[0].distance(ends[1]))),
        Feature::Circle { radius, .. } => format!("Circle Ø {}", millimeters(radius * 2.0)),
        Feature::Face { normal, .. } => {
            let tilt = normal.z.clamp(-1.0, 1.0).acos().to_degrees();
            // As people speak of slopes: a floor has 0°, a wall 90°.
            format!("Face at {:.1}°", tilt.min(180.0 - tilt))
        }
    }
}

impl Workspace {
    pub fn marks(&self) -> &[Marked] {
        &self.ruler.marks
    }

    /// Picks a feature. The third starts over, and the same one again is let go.
    pub fn mark(&mut self, mark: Option<Marked>) {
        let marks = &mut self.ruler.marks;
        let Some(mark) = mark else { return marks.clear() };
        let known = marks.iter().position(|known| *known == mark);
        if let Some(known) = known {
            marks.remove(known);
            return;
        }
        if marks.len() >= 2 {
            marks.clear();
        }
        marks.push(mark);
    }

    /// Where the mesh of a mark is in the viewport's world. `None` once it is gone.
    pub fn mark_placement(&self, mark: &Marked) -> Option<DAffine3> {
        let (object, copy) = self.document().instance(mark.copy)?;
        let part = object.parts.iter().find(|part| part.id == mark.part)?;
        Some(self.placement(copy) * part.transform)
    }

    pub fn placed_mark(&self, mark: &Marked) -> Option<Feature> {
        Some(mark.feature.transformed(&self.mark_placement(mark)?))
    }

    fn placed_marks(&self) -> Vec<Feature> {
        self.ruler.marks.iter().filter_map(|mark| self.placed_mark(mark)).collect()
    }

    /// What is between the two features that were picked.
    pub fn measurement(&self) -> Option<Measurement> {
        let count = |feature: &Feature| match feature {
            Feature::Circle { .. } if !self.ruler.is_exact => Feature::Point(feature.centre()),
            other => other.clone(),
        };
        let [a, b] = &self.placed_marks()[..] else { return None };
        Some(measure(&count(a), &count(b)))
    }

    pub fn measure_from_middle(&mut self, is_on: bool) {
        self.ruler.is_exact = !is_on;
    }

    pub fn readings(&self) -> Readings {
        let marked = self.placed_marks();
        let has_circle = marked.iter().any(|f| matches!(f, Feature::Circle { .. }));
        let mut between = Vec::new();
        if let Some(result) = self.measurement() {
            if let Some(span) = result.nearest {
                between.push(("Distance", millimeters(span.length())));
            }
            if let Some(span) = result.perpendicular
                && result.nearest.is_none_or(|nearest| (nearest.length() - span.length()).abs() > 5e-3)
            {
                between.push(("Perpendicular", millimeters(span.length())));
            }
            if let Some(angle) = result.angle {
                between.push(("Angle", format!("{:.2}°", angle.radians.to_degrees())));
            }
            if let Some(span) = result.nearest {
                let by = (span.to - span.from).abs();
                between.push(("X", millimeters(by.x)));
                between.push(("Y", millimeters(by.y)));
                between.push(("Z", millimeters(by.z)));
            }
        }
        Readings {
            picked: marked.iter().map(describe).collect(),
            between,
            from_middle: has_circle.then_some(!self.ruler.is_exact),
            can_join: self.can_join(&marked),
        }
    }

    /// On another object or part, the first face can be moved to the second.
    fn can_join(&self, features: &[Feature]) -> bool {
        match (&self.ruler.marks[..], features) {
            ([m, n], [a, b]) => (m.copy, m.part) != (n.copy, n.part) && mate(a, b).is_some(),
            _ => false,
        }
    }

    /// Moves and turns the first until the two faces touch, middle on middle.
    pub fn join_marked(&mut self) {
        let features = self.placed_marks();
        if !self.can_join(&features) {
            return;
        }
        let ([first, second], [a, b]) = (&self.ruler.marks[..], &features[..]) else { return };
        // Within one copy, only the part can move.
        let part = (first.copy == second.copy).then_some(first.part);
        self.mate(first.copy, part, a, b);
        self.ruler.marks.clear();
    }

    /// Marks go with their parts, and with the tool.
    pub(super) fn sync_ruler(&mut self) {
        if self.ruler.marks.is_empty() {
            return;
        }
        let mut marks = std::mem::take(&mut self.ruler.marks);
        if self.tool == super::workspace::Tool::Measure {
            marks.retain(|mark| self.mark_placement(mark).is_some());
            self.ruler.marks = marks;
        }
    }
}

#[cfg(test)]
mod tests {
    use rslicer_mesh::Features;

    use super::*;
    use crate::state::command::Command;
    use crate::state::workspace::tests::workspace;

    /// The top and the front face of the only cube.
    fn faces(w: &Workspace, object: usize) -> Vec<Marked> {
        let (object, copy) = w.document().instances().nth(object).unwrap();
        let part = &object.parts[0];
        let features = Features::new(part.mesh.mesh().clone());
        let faces = (0..features.face_count()).filter_map(|face| features.of_face(face).last().cloned());
        faces.map(|feature| Marked { copy: copy.id, part: part.id, feature }).collect()
    }

    #[test]
    fn two_picks_give_a_distance_and_can_become_a_move() {
        let mut w = workspace();
        w.run(Command::AddCube);
        w.run(Command::AddCube);
        w.run(Command::Measure);
        let (one, other) = (faces(&w, 0), faces(&w, 1));
        w.mark(Some(one[0].clone()));
        assert_eq!((w.readings().picked.len(), w.readings().between.len()), (1, 0));
        w.mark(Some(other[0].clone()));
        assert!(w.readings().can_join && !w.readings().between.is_empty());
        let before = w.document().clone();
        w.join_marked();
        assert!(w.marks().is_empty() && !std::sync::Arc::ptr_eq(&before, w.document()));
        assert_eq!(w.undo_label(), Some("Put faces together"));
    }

    #[test]
    fn picks_are_let_go_one_by_one_and_go_with_the_tool() {
        let mut w = workspace();
        w.run(Command::AddCube);
        w.run(Command::Measure);
        let faces = faces(&w, 0);
        w.mark(Some(faces[0].clone()));
        w.mark(Some(faces[1].clone()));
        assert!(!w.readings().can_join, "a part cannot move to itself");
        w.mark(Some(faces[1].clone()));
        assert_eq!(w.marks().len(), 1, "the same one again");
        w.mark(Some(faces[1].clone()));
        w.mark(Some(faces[2].clone()));
        assert_eq!(w.marks(), &faces[2..3], "the third starts over");
        w.put_tool_away();
        w.sync_ruler();
        assert!(w.marks().is_empty());
    }

    #[test]
    fn corners_come_before_edges_and_those_before_faces() {
        let mut w = workspace();
        w.run(Command::AddCube);
        let part = &w.document().objects[0].parts[0];
        let features = Features::new(part.mesh.mesh().clone());
        let list = (0..features.face_count()).map(|face| features.of_face(face));
        let up =
            |list: &Vec<Feature>| matches!(list.last(), Some(Feature::Face { normal, .. }) if normal.z > 0.9);
        let top = list.into_iter().find(up).unwrap();
        // Ten points for each mm, seen from above.
        let seen = |p: DVec3| Some(Vec2::new(p.x as f32, p.y as f32) * 10.0);
        let bounds = part.mesh.bounds();
        let (corner_at, size) = (bounds.min.truncate() * 10.0, bounds.size().truncate() * 10.0);
        assert!(corner(&top, corner_at + 3.0, seen).is_some());
        let side = corner_at + Vec2::new(size.x / 2.0, 3.0);
        assert!(corner(&top, side, seen).is_none());
        assert!(matches!(meant(&top, side, seen), Some(Feature::Edge { .. })));
        assert!(matches!(meant(&top, corner_at + size / 2.0, seen), Some(Feature::Face { .. })));
    }
}
