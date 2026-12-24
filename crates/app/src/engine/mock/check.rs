use glam::DAffine3;
use rslicer_config::validate::validate;
use rslicer_model::{Object, PartKind, Placement, SequentialClearance, overlaps, sequence_clashes};

use crate::engine::{Fix, Problem, Severity, SliceRequest};
use crate::state::catalogue::catalogue;

/// Unsupported area worth a warning, mm².
const OVERHANG_AREA: f64 = 25.0;

pub fn check(job: &SliceRequest) -> Vec<Problem> {
    let mut problems = Vec::new();
    for invalid in validate(&*job.config, false) {
        let name = catalogue().find(invalid.id).map_or(invalid.id.key(), |s| s.title.as_str());
        problems.push(Problem {
            severity: Severity::Error,
            text: format!("{name}: {}", invalid.reason),
            object: None,
            setting: Some(invalid.id.key()),
            fix: None,
        });
    }
    let document = &job.project.document;
    for (object, copy) in document.on_plate(job.plate).filter(|(_, c)| c.printable) {
        let about = |severity, text: String, fix| Problem {
            severity,
            text,
            object: Some(object.id),
            setting: None,
            fix,
        };
        let bounds = object.bounds(&copy.transform);
        if bounds.is_empty() {
            problems.push(about(Severity::Error, format!("“{}” is empty.", object.name), None));
            continue;
        }
        let limit = job.volume.height;
        if limit > 0.0 && bounds.max.z > limit + 1e-3 {
            let text = format!(
                "“{}” is {:.0} mm tall. This printer reaches {limit:.0} mm.",
                object.name, bounds.max.z
            );
            problems.push(about(Severity::Error, text, None));
        }
        let (size, bed) = (bounds.size(), job.volume.size());
        let fits = size.x <= bed.x && size.y <= bed.y;
        let (text, fix) = match job.volume.place(object, &copy.transform) {
            Placement::Inside | Placement::Limited(_) => ("", None),
            Placement::Blocked => ("reaches into an area the nozzle must not enter", Some(Fix::Arrange)),
            Placement::Below => ("is below the plate", Some(Fix::DropToPlate)),
            // Too tall is reported above.
            _ if limit > 0.0 && bounds.max.z > limit + 1e-3 => ("", None),
            _ if !fits => ("is larger than the plate", None),
            _ => ("reaches over the edge of the plate", Some(Fix::Arrange)),
        };
        if !text.is_empty() {
            problems.push(about(Severity::Error, format!("“{}” {text}.", object.name), fix));
        }
        if bounds.min.z > 0.05 {
            let text = format!("“{}” floats {:.1} mm above the plate.", object.name, bounds.min.z);
            problems.push(about(Severity::Warning, text, Some(Fix::DropToPlate)));
        }
        if !job.is_on(Some(object), "enable_support") {
            let area = overhang(object, &copy.transform, f64::from(threshold_angle(job, object)));
            if area > OVERHANG_AREA {
                let text = format!("“{}” has steep overhangs and no supports.", object.name);
                problems.push(Problem {
                    setting: Some("enable_support"),
                    ..about(Severity::Warning, text, Some(Fix::TurnOn("enable_support")))
                });
            }
        }
        if object.parts.iter().any(|p| p.kind != PartKind::Solid) {
            let text = format!("The demo engine ignores the cut-outs and modifiers of “{}”.", object.name);
            problems.push(about(Severity::Note, text, None));
        }
    }
    let name = |id| document.instance(id).map(|(o, _)| (o.id, o.name.clone())).unwrap_or_default();
    let mut met = Vec::new();
    for (a, b) in overlaps(document, job.plate) {
        let ((a, first), (b, second)) = (name(a), name(b));
        // Many copies in a heap are one problem.
        if std::mem::replace(&mut met, vec![(a, b)]) == [(a, b)] {
            continue;
        }
        problems.push(Problem {
            severity: Severity::Error,
            text: format!("“{first}” and “{second}” overlap."),
            object: Some(a),
            setting: None,
            fix: Some(Fix::Arrange),
        });
    }
    if job.text(None, "print_sequence") == "by object" {
        let room = SequentialClearance::of(&*job.config, rslicer_config::queries::skirt_reach(&*job.config));
        for clash in sequence_clashes(document, job.plate, &room) {
            let (id, text) = match clash {
                rslicer_model::Clash::TooClose(a, b) => {
                    let ((id, first), (_, second)) = (name(a), name(b));
                    (id, format!("“{first}” and “{second}” are too close to print one after the other."))
                }
                rslicer_model::Clash::TooTall(a, limit) => {
                    let (id, name) = name(a);
                    (
                        id,
                        format!("“{name}” is too tall to print others after it; the limit is {limit:.0} mm."),
                    )
                }
            };
            problems.push(Problem {
                severity: Severity::Error,
                text,
                object: Some(id),
                setting: Some("print_sequence"),
                fix: Some(Fix::Arrange),
            });
        }
    }
    problems.sort_by_key(|p| std::cmp::Reverse(p.severity));
    problems
}

/// Overhangs flatter than this need support, in degrees from the horizontal.
pub fn threshold_angle(job: &SliceRequest, object: &Object) -> f32 {
    let angle = job.number(Some(object), "support_threshold_angle") as f32;
    if angle <= 0.0 { 30.0 } else { angle }
}

fn overhang(object: &Object, by: &DAffine3, angle: f64) -> f64 {
    // A face is safe once it is steeper than the threshold.
    let limit = -angle.to_radians().cos();
    let mut area = 0.0;
    for part in object.solids() {
        let matrix = *by * part.transform;
        let flip = matrix.matrix3.determinant().signum();
        for i in 0..part.mesh.triangles().len() {
            let [a, b, c] = part.mesh.corners(i).map(|v| matrix.transform_point3(v.as_dvec3()));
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
    use glam::DVec3;

    use super::*;
    use crate::engine::mock::tests::job;
    use crate::state::project::Project;
    use crate::state::project::tests::{add_cube, project};

    fn problems(project: Project) -> Vec<Problem> {
        check(&job(project))
    }

    #[test]
    fn a_cube_in_the_middle_is_fine() {
        assert_eq!(problems(project()), []);
    }

    #[test]
    fn finds_what_is_wrong_and_how_to_fix_it() {
        let mut p = project();
        let copy = p.document.objects[0].instances[0].id;
        p.document.instance_mut(copy).unwrap().transform.translation = DVec3::new(2.0, 100.0, 5.0);
        let found = problems(p);
        assert_eq!(found[0].severity, Severity::Error);
        assert_eq!(found[0].fix, Some(Fix::Arrange));
        assert!(found.iter().any(|p| p.fix == Some(Fix::DropToPlate)));
        assert!(found.iter().any(|p| p.fix == Some(Fix::TurnOn("enable_support"))));
    }

    #[test]
    fn overlapping_objects_collide_but_neighbours_do_not() {
        for (x, expected) in [(110.0, true), (121.0, false)] {
            let mut p = project();
            add_cube(&mut p.document, "Second", DVec3::new(x, 100.0, 0.0));
            assert_eq!(problems(p).iter().any(|p| p.text.contains("overlap")), expected);
        }
    }

    #[test]
    fn invalid_settings_block() {
        let mut p = project();
        let id = rslicer_config::OptionId::from_key("layer_height").unwrap();
        p.presets.process.set(id, rslicer_config::Value::Float(0.0)).unwrap();
        let found = problems(p);
        assert!(found.iter().any(|p| p.setting == Some("layer_height") && p.severity == Severity::Error));
    }
}
