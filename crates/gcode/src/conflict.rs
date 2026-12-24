//! Finds lines of different objects that cross.

use std::f64::consts::PI;

use rayon::prelude::*;
use rslicer_geometry::{Point, Rect, Segment, units_to_mm};

use crate::{Cmd, Feature, Layer, MoveKind, Section};

/// Lines have to reach past each other by more than this, in mm.
const DEPTH: f64 = 0.01;

/// Whose line it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Owner {
    PrimeTower,
    /// The object with this label.
    Object(u32),
}

/// Two objects that print in the same place.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Conflict {
    pub owners: [Owner; 2],
    /// Print height in mm.
    pub z: f64,
    pub at: Point,
}

#[derive(Clone, Copy)]
struct Owned {
    line: Segment,
    owner: Owner,
    is_support: bool,
}

/// Returns the lowest conflict. Skirts and brims belong to no object, and supports may cross supports.
// Orca: GCode/ConflictChecker.cpp
pub fn find_conflict(layers: &[Layer]) -> Option<Conflict> {
    let layers: Vec<&Layer> = layers.iter().filter(|l| l.section == Section::Layer).collect();
    let bounds: Vec<Vec<(Owner, Rect)>> = layers.par_iter().map(|layer| bounds(layer)).collect();
    let mut order: Vec<usize> = (0..layers.len()).collect();
    let bottom = |i: usize| layers[i].z - f64::from(layers[i].height);
    order.sort_by(|&a, &b| bottom(a).total_cmp(&bottom(b)));
    order.par_iter().enumerate().find_map_first(|(n, &i)| {
        // Layers of other objects may begin within this one.
        let beside = order[n + 1..].iter().take_while(|&&j| bottom(j) < layers[i].z - 1e-3);
        let group: Vec<usize> = std::iter::once(i).chain(beside.copied()).collect();
        let mut owners: Vec<(Owner, Rect)> = vec![];
        for &(owner, rect) in group.iter().flat_map(|&j| &bounds[j]) {
            match owners.iter_mut().find(|o| o.0 == owner) {
                Some(o) => o.1 = o.1.union(rect),
                None => owners.push((owner, rect)),
            }
        }
        // Only lines near other objects matter.
        let shared = |owner: Owner, rect: Rect| {
            owners.iter().any(|&(other, theirs)| other != owner && theirs.intersects(rect))
        };
        if !owners.iter().any(|&(owner, rect)| shared(owner, rect)) {
            return None;
        }
        let mut lines = vec![];
        for &j in &group {
            each_line(layers[j], |line| {
                if shared(line.owner, line.line.bounds()) {
                    lines.push(line);
                }
            });
        }
        crossing(&mut lines).map(|(owners, at)| Conflict { owners, z: layers[i].z, at })
    })
}

fn bounds(layer: &Layer) -> Vec<(Owner, Rect)> {
    let mut found: Vec<(Owner, Rect)> = vec![];
    each_line(layer, |line| {
        let rect = line.line.bounds();
        match found.iter_mut().find(|f| f.0 == line.owner) {
            Some(f) => f.1 = f.1.union(rect),
            None => found.push((line.owner, rect)),
        }
    });
    found
}

fn each_line(layer: &Layer, mut f: impl FnMut(Owned)) {
    let mut state = layer.start.clone();
    let mut object = None;
    for step in layer.steps() {
        match step.op.cmd() {
            Cmd::Object { id, start } => object = start.then_some(id),
            Cmd::Move { kind: MoveKind::Extrude, to, dz, .. } if !step.is_effect => {
                let feature = state.line.feature;
                let owner = match (feature, object) {
                    (Feature::PrimeTower, _) => Some(Owner::PrimeTower),
                    (Feature::Skirt | Feature::Brim | Feature::Custom, _) => None,
                    (_, object) => object.map(Owner::Object),
                };
                if let Some(owner) = owner {
                    let span = state.span(to, dz);
                    let chords = span.arc.map_or(1.0, |arc| (arc.sweep.abs() / (PI / 16.0)).ceil().max(1.0));
                    let mut from = span.from;
                    for i in 1..=chords as u32 {
                        let next = span.at(f64::from(i) / chords).0;
                        f(Owned { line: Segment::new(from, next), owner, is_support: feature.is_support() });
                        from = next;
                    }
                }
            }
            _ => {}
        }
        state.apply(step.op);
    }
}

/// Sweeps along X for two lines of different owners that cross.
fn crossing(lines: &mut [Owned]) -> Option<([Owner; 2], Point)> {
    lines.sort_by_key(|l| (l.line.bounds().min.x, l.line.bounds().min.y));
    let mut active: Vec<(Rect, Owned)> = vec![];
    for line in lines {
        let rect = line.line.bounds();
        active.retain(|a| a.0.max.x >= rect.min.x);
        for (theirs, other) in &active {
            if other.owner != line.owner
                && !(other.is_support && line.is_support)
                && theirs.intersects(rect)
                && let Some(at) = crosses(line.line, other.line)
            {
                let mut owners = [other.owner, line.owner];
                owners.sort();
                return Some((owners, at));
            }
        }
        active.push((rect, *line));
    }
    None
}

// Orca: ConflictChecker.cpp::ConflictChecker::line_intersect
fn crosses(a: Segment, b: Segment) -> Option<Point> {
    let at = a.intersection(b)?;
    if a.is_parallel(b, 1e-6) {
        // They run along each other.
        let clip = a.clipped(b.bounds().inflated(1.0))?;
        return (units_to_mm(clip.length()) > DEPTH).then_some(at);
    }
    let depth = [a.a, a.b, b.a, b.b].into_iter().map(|end| end.distance(at)).fold(f64::INFINITY, f64::min);
    (units_to_mm(depth) > DEPTH).then_some(at)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stream::at;
    use crate::{Line, State};

    fn layer(z: f64, lines: &[(u32, Feature, [f64; 4])]) -> Layer {
        let mut layer = Layer::new(Section::Layer, 0, z, 0.2, State::default());
        for &(id, feature, [x0, y0, x1, y1]) in lines {
            layer.push(Cmd::Object { id, start: true });
            layer.push(Cmd::Line(Line { feature, ..Line::default() }));
            layer.push(Cmd::Move { kind: MoveKind::Travel, to: at(x0, y0), dz: 0, e: 0.0 });
            layer.push(Cmd::Move { kind: MoveKind::Extrude, to: at(x1, y1), dz: 0, e: 1.0 });
            layer.push(Cmd::Object { id, start: false });
        }
        layer
    }

    const WALL: Feature = Feature::OuterWall;

    #[test]
    fn finds_the_lowest_crossing() {
        let apart = layer(0.2, &[(0, WALL, [0.0, 0.0, 10.0, 0.0]), (1, WALL, [0.0, 5.0, 10.0, 5.0])]);
        let across = |z| layer(z, &[(0, WALL, [0.0, 0.0, 10.0, 0.0]), (1, WALL, [5.0, -5.0, 5.0, 5.0])]);
        assert_eq!(find_conflict(std::slice::from_ref(&apart)), None);
        let found = find_conflict(&[apart, across(0.6), across(0.4)]).unwrap();
        assert_eq!(
            found,
            Conflict { owners: [Owner::Object(0), Owner::Object(1)], z: 0.4, at: at(5.0, 0.0) }
        );
    }

    #[test]
    fn some_lines_may_touch() {
        let lines = |a, b, [x, y]: [f64; 2]| {
            let both = [(0, a, [0.0, 0.0, 10.0, 0.0]), (1, b, [5.0, 0.0, x, y])];
            find_conflict(&[layer(0.2, &both)]).is_some()
        };
        assert!(!lines(WALL, WALL, [5.0, 5.0]), "ends on the line");
        assert!(lines(WALL, WALL, [15.0, 0.0]), "runs along");
        let cross = |a, b| {
            find_conflict(&[layer(0.2, &[(0, a, [0.0, 0.0, 9.0, 0.0]), (1, b, [5.0, -1.0, 5.0, 1.0])])])
                .is_some()
        };
        assert!(cross(Feature::Support, WALL));
        assert!(!cross(Feature::Support, Feature::SupportInterface));
        assert!(!cross(Feature::Skirt, WALL));
        assert!(cross(Feature::PrimeTower, WALL));
    }

    #[test]
    fn heights_may_differ() {
        let first = layer(0.2, &[(0, WALL, [0.0, 0.0, 10.0, 0.0])]);
        let mut second = layer(0.3, &[(1, WALL, [5.0, -5.0, 5.0, 5.0])]);
        assert!(find_conflict(&[first.clone(), second.clone()]).is_some());
        second.z = 0.4;
        assert!(find_conflict(&[first, second]).is_none());
    }
}
