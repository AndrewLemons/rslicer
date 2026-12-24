use glam::{Mat4, Vec2};

use crate::engine::{Fix, Problem, Scope, Severity, SliceRequest};
use crate::state::document::{Object, PartRole};

/// Unsupported area worth a warning, mm².
const OVERHANG_AREA: f32 = 25.0;

pub fn check(job: &SliceRequest) -> Vec<Problem> {
    let mut problems = Vec::new();
    let Some(model) = job.library.printer(&job.document.printer.model) else {
        return vec![Problem {
            severity: Severity::Error,
            text: format!("Unknown printer “{}”.", job.document.printer.model),
            object: None,
            setting: None,
            fix: None,
        }];
    };
    let bed = Vec2::new(model.bed[0], model.bed[1]);
    let mut hulls: Vec<(&Object, Vec<Vec2>)> = Vec::new();
    for (object, copy) in job.document.on_plate(job.plate).filter(|(_, c)| c.printable) {
        let about = |severity, text: String, fix| Problem {
            severity,
            text,
            object: Some(object.id),
            setting: None,
            fix,
        };
        let matrix = copy.transform.matrix();
        let hull = footprint(object, &matrix);
        let bounds = object.bounds(&matrix);
        if bounds.is_empty() {
            problems.push(about(Severity::Error, format!("“{}” is empty.", object.name), None));
            continue;
        }
        let outside = |p: &Vec2| {
            if model.round {
                p.distance(bed / 2.0) > bed.x / 2.0
            } else {
                p.min_element() < -0.01 || p.x > bed.x + 0.01 || p.y > bed.y + 0.01
            }
        };
        if hull.iter().any(outside) {
            let fits = bounds.size().x <= bed.x && bounds.size().y <= bed.y;
            let (text, fix) = if fits {
                (format!("“{}” reaches over the edge of the plate.", object.name), Some(Fix::Arrange))
            } else {
                (format!("“{}” is larger than the plate.", object.name), None)
            };
            problems.push(about(Severity::Error, text, fix));
        }
        if bounds.max.z > model.bed[2] {
            let text = format!(
                "“{}” is {:.0} mm tall. This printer reaches {:.0} mm.",
                object.name, bounds.max.z, model.bed[2]
            );
            problems.push(about(Severity::Error, text, None));
        }
        if bounds.min.z > 0.05 {
            let text = format!("“{}” floats {:.1} mm above the plate.", object.name, bounds.min.z);
            problems.push(about(Severity::Warning, text, Some(Fix::DropToPlate)));
        }
        if !job.object_is_on(object, "enable_support") {
            let area = overhang(object, &matrix, super::place::threshold_angle(job, object));
            if area > OVERHANG_AREA {
                let text = format!("“{}” has steep overhangs and no supports.", object.name);
                problems.push(Problem {
                    setting: Some("enable_support"),
                    ..about(Severity::Warning, text, Some(Fix::TurnOn("enable_support")))
                });
            }
        }
        if object.parts.iter().any(|p| p.role != PartRole::Solid) {
            let text = format!("The demo engine ignores the cut-outs and modifiers of “{}”.", object.name);
            problems.push(about(Severity::Note, text, None));
        }
        hulls.push((object, hull));
    }
    for (i, (a, hull)) in hulls.iter().enumerate() {
        if let Some((b, _)) = hulls[i + 1..].iter().find(|(_, other)| overlap(hull, other)) {
            problems.push(Problem {
                severity: Severity::Error,
                text: format!("“{}” and “{}” overlap.", a.name, b.name),
                object: Some(a.id),
                setting: None,
                fix: Some(Fix::Arrange),
            });
        }
    }
    let height = job.number(Scope::Print, "layer_height");
    let nozzle: f64 = job.document.printer.nozzle.parse().unwrap_or(0.4);
    if height <= 0.0 || height > nozzle * 0.8 + 1e-6 {
        problems.push(Problem {
            severity: if height <= 0.0 { Severity::Error } else { Severity::Warning },
            text: format!(
                "A {height} mm layer is too thick for a {nozzle} mm nozzle. Stay below {:.2} mm.",
                nozzle * 0.8
            ),
            object: None,
            setting: Some("layer_height"),
            fix: None,
        });
    }
    problems.sort_by_key(|p| std::cmp::Reverse(p.severity));
    problems
}

/// Convex outline seen from above, counter-clockwise.
fn footprint(object: &Object, matrix: &Mat4) -> Vec<Vec2> {
    let mut points: Vec<Vec2> = object
        .parts
        .iter()
        .filter(|p| p.role == PartRole::Solid)
        .flat_map(|p| {
            let matrix = *matrix * p.matrix;
            p.mesh.vertices().iter().map(move |&v| matrix.transform_point3(v.into()).truncate())
        })
        .collect();
    points.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    points.dedup();
    if points.len() < 3 {
        return points;
    }
    let mut hull: Vec<Vec2> = Vec::new();
    for pass in 0..2 {
        let start = hull.len();
        let mut add = |p: Vec2| {
            while hull.len() >= start + 2 {
                let (a, b) = (hull[hull.len() - 2], hull[hull.len() - 1]);
                if (b - a).perp_dot(p - b) > 0.0 {
                    break;
                }
                hull.pop();
            }
            hull.push(p);
        };
        if pass == 0 {
            points.iter().copied().for_each(&mut add);
        } else {
            points.iter().rev().copied().for_each(&mut add);
        }
        hull.pop();
    }
    hull
}

/// Whether two convex outlines overlap by more than a hair.
fn overlap(a: &[Vec2], b: &[Vec2]) -> bool {
    let separated = |a: &[Vec2], b: &[Vec2]| {
        a.iter().zip(a.iter().cycle().skip(1)).any(|(&p, &q)| {
            let outward = -(q - p).perp().normalize_or_zero();
            outward != Vec2::ZERO && b.iter().all(|&v| outward.dot(v - p) > -0.02)
        })
    };
    a.len() > 2 && b.len() > 2 && !separated(a, b) && !separated(b, a)
}

fn overhang(object: &Object, matrix: &Mat4, angle: f32) -> f32 {
    // The threshold is measured from the horizontal: a face is safe once it is steeper than that.
    let limit = -angle.to_radians().cos();
    let mut area = 0.0;
    for part in object.parts.iter().filter(|p| p.role == PartRole::Solid) {
        let matrix = *matrix * part.matrix;
        let flip = matrix.determinant().signum();
        for i in 0..part.mesh.triangles().len() {
            let [a, b, c] = part.mesh.corners(i).map(|v| matrix.transform_point3(v));
            let cross = (b - a).cross(c - a) * flip;
            let length = cross.length();
            if length > 0.0 && cross.z / length < limit && a.z.max(b.z).max(c.z) > 0.6 {
                area += length / 2.0;
            }
        }
    }
    area
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use glam::Vec3;

    use super::*;
    use crate::engine::{Catalogue, Library};
    use crate::state::document::{Document, tests::document};

    fn problems(document: &Document) -> Vec<Problem> {
        check(&SliceRequest {
            plate: document.plates[0].id,
            document: Arc::new(document.clone()),
            library: Arc::new(Library::reference().unwrap()),
            catalogue: Arc::new(Catalogue::reference().unwrap()),
        })
    }

    #[test]
    fn a_cube_in_the_middle_is_fine() {
        assert_eq!(problems(&document()), []);
    }

    #[test]
    fn finds_what_is_wrong_and_how_to_fix_it() {
        let mut d = document();
        let copy = d.objects[0].copies[0].id;
        d.copy_mut(copy).unwrap().transform.position = Vec3::new(2.0, 100.0, 5.0);
        let found = problems(&d);
        assert_eq!(found[0].severity, Severity::Error);
        assert_eq!(found[0].fix, Some(Fix::Arrange));
        assert!(found.iter().any(|p| p.fix == Some(Fix::DropToPlate)));
        assert!(found.iter().any(|p| p.fix == Some(Fix::TurnOn("enable_support"))));
    }

    #[test]
    fn overlapping_objects_collide_but_neighbours_do_not() {
        for (x, expected) in [(110.0, true), (121.0, false)] {
            let mut d = document();
            let cube = crate::engine::mock::shapes::cube(Vec3::splat(20.0));
            let plate = d.plates[0].id;
            d.add_object("Second", vec![("a".into(), cube)], plate, Vec3::new(x, 100.0, 0.0));
            assert_eq!(problems(&d).iter().any(|p| p.text.contains("overlap")), expected);
        }
    }
}
