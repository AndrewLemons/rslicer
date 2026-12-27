//! What stands in the way of a good print, found while the user still arranges things: the engine's own checks, and a few
//! that need only a glance at the models.

use glam::DAffine3;
use rslicer_config::enums::PrintSequence;
use rslicer_config::validate::validate;
use rslicer_config::{DynamicConfig, Lookup, OptionId, keys};
use rslicer_engine::Reason;
use rslicer_model::{Object, ObjectId, Placement, SequentialClearance, overlaps, sequence_clashes};

use super::slice::{snapshot, snapshot_objects};
use super::{Fix, Problem, ProblemKind as Kind, Severity, SliceRequest};
use crate::state::catalogue::catalogue;
use crate::state::workspace::unusable;

/// Unsupported area worth a warning, mm².
const OVERHANG_AREA: f64 = 25.0;
/// Follows the name of an object.
pub(super) const NEEDS_SUPPORTS: &str =
    "needs supports. Without them, its steep overhangs are printed into the air.";

/// Beyond this slicing may take more memory than there is, so it only starts when the user asks for it.
pub const MANY_TRIANGLES: usize = 30_000_000;
/// Beyond this it certainly does.
const MOST_TRIANGLES: usize = 300_000_000;

pub fn check(job: &SliceRequest) -> Vec<Problem> {
    let document = &job.document;
    if !document.on_plate(job.plate).any(|(_, copy)| copy.printable) {
        return Vec::new();
    }
    let triangles: usize = document
        .on_plate(job.plate)
        .filter(|(_, copy)| copy.printable)
        .flat_map(|(object, _)| &object.parts)
        .map(|part| part.mesh.triangles().len())
        .sum();
    if triangles > MOST_TRIANGLES {
        return vec![Problem {
            kind: Kind::Other,
            severity: Severity::Error,
            text: format!("{} million triangles are too many for one plate.", triangles / 1_000_000),
            object: None,
            setting: None,
            fix: None,
            is_passable: false,
        }];
    }
    let objects = snapshot_objects(job);
    let found = match rslicer_engine::check(&snapshot(job)) {
        Ok((_, problems)) | Err(problems) => problems,
    };
    // These are said below, with names and ways out.
    let is_ours = |reason: &Reason| {
        matches!(
            reason,
            Reason::EmptyPlate
                | Reason::OutsideBed
                | Reason::InExcludedArea
                | Reason::TooClose
                | Reason::TooCloseInTurn { .. }
                | Reason::TooTall { .. }
                | Reason::TooHigh
                | Reason::Heights(rslicer_print::HeightError::TooTall(_))
        )
    };
    // The engine stops at the first thing that makes no sense; the user wants to see all of it.
    let invalid = validate(&*job.config, false).into_iter();
    let mut problems: Vec<Problem> = invalid
        .map(|i| rslicer_engine::Problem::error(Reason::Setting(i.reason)).with_setting(i.id))
        .map(|p| problem(job, &objects, &p))
        .collect();
    let is_valid = problems.is_empty();
    // With a value that makes no sense, the heights of the layers do not either.
    let is_consequence = |reason: &Reason| !is_valid && matches!(reason, Reason::Heights(_));
    for found in found.iter().filter(|p| !is_ours(&p.reason) && !is_consequence(&p.reason)) {
        let found = problem(job, &objects, found);
        let is_same =
            |p: &Problem| p.setting == found.setting && (p.object.is_none() || p.object == found.object);
        let is_said = found.object.is_none() && problems.iter().any(|p| p.text == found.text);
        if !is_said && (found.setting.is_none() || !problems.iter().any(is_same)) {
            problems.push(found);
        }
    }
    if triangles > MANY_TRIANGLES {
        let text = format!(
            "{} million triangles on this plate. Slicing takes long and needs a lot of memory. Simplify the models if you can.",
            triangles / 1_000_000
        );
        problems.push(Problem {
            kind: Kind::Other,
            severity: Severity::Warning,
            text,
            object: None,
            setting: None,
            fix: None,
            is_passable: false,
        });
    }
    for (object, copy) in document.on_plate(job.plate).filter(|(_, c)| c.printable) {
        let about = |kind, severity, text: String, fix| Problem {
            kind,
            severity,
            text,
            object: Some(object.id),
            setting: None,
            fix,
            is_passable: false,
        };
        let bounds = object.bounds(&copy.transform);
        if bounds.is_empty() {
            problems.push(about(Kind::Empty, Severity::Error, format!("“{}” is empty.", object.name), None));
            continue;
        }
        let open: usize = object.solids().map(|p| p.mesh.stats().open_edges).sum();
        if open > 0 {
            let text = format!("“{}” has gaps in its surface.", object.name);
            problems.push(about(Kind::Gaps, Severity::Warning, text, Some(Fix::Repair)));
        }
        let limit = job.volume.height;
        if limit > 0.0 && bounds.max.z > limit + 1e-3 {
            // Nobody can read a number with thirty digits.
            let text = match bounds.max.z > limit * 20.0 {
                true => format!(
                    "“{}” is far taller than this printer, which reaches {limit:.0} mm. It may be in the wrong unit.",
                    object.name
                ),
                false => format!(
                    "“{}” is {:.0} mm tall. This printer reaches {limit:.0} mm.",
                    object.name, bounds.max.z
                ),
            };
            problems.push(about(Kind::TooTall, Severity::Error, text, None));
        }
        let (size, bed) = (bounds.size(), job.volume.size());
        let fits = size.x <= bed.x && size.y <= bed.y;
        let misplaced = match job.volume.place(object, &copy.transform) {
            Placement::Inside | Placement::Limited(_) => None,
            Placement::Blocked => {
                Some((Kind::Blocked, "reaches into an area the nozzle must not enter", Some(Fix::Arrange)))
            }
            Placement::Below => Some((Kind::BelowPlate, "is below the plate", Some(Fix::DropToPlate))),
            // Too tall is reported above.
            _ if limit > 0.0 && bounds.max.z > limit + 1e-3 => None,
            _ if !fits => Some((Kind::TooLarge, "is larger than the plate", None)),
            _ => Some((Kind::OffPlate, "reaches over the edge of the plate", Some(Fix::Arrange))),
        };
        if let Some((kind, text, fix)) = misplaced {
            problems.push(about(kind, Severity::Error, format!("“{}” {text}.", object.name), fix));
        }
        if bounds.min.z > 0.05 {
            let text = format!("“{}” floats {:.1} mm above the plate.", object.name, bounds.min.z);
            problems.push(about(Kind::Floating, Severity::Warning, text, Some(Fix::DropToPlate)));
        }
        if !job.is_on(Some(object), keys::SUPPORT_ENABLED.id) && !job.is_trial() {
            let area = overhang(object, &copy.transform, f64::from(threshold_angle(job, object)));
            if area > OVERHANG_AREA {
                let text = format!("“{}” {NEEDS_SUPPORTS}", object.name);
                problems.push(Problem {
                    setting: Some(keys::SUPPORT_ENABLED.id),
                    ..about(
                        Kind::Overhang,
                        Severity::Warning,
                        text,
                        Some(Fix::TurnOn(keys::SUPPORT_ENABLED.id)),
                    )
                });
            }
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
            kind: Kind::Overlap(b),
            severity: Severity::Error,
            text: format!("“{first}” and “{second}” overlap."),
            object: Some(a),
            setting: None,
            fix: Some(Fix::Arrange),
            is_passable: true,
        });
    }
    if job.config.get_or_default(keys::SEQUENCE_MODE) == PrintSequence::ByObject {
        let room = SequentialClearance::of(&*job.config, rslicer_config::queries::skirt_reach(&*job.config));
        for clash in sequence_clashes(document, job.plate, &job.config, &room) {
            let (id, text) = match clash {
                rslicer_model::Clash::TooClose(a, b, missing) => {
                    let ((id, first), (_, second)) = (name(a), name(b));
                    let text = format!(
                        "“{first}” and “{second}” are {missing:.0} mm too close to print one after the other."
                    );
                    (id, text)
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
                kind: Kind::Other,
                severity: Severity::Error,
                text,
                object: Some(id),
                setting: Some(keys::SEQUENCE_MODE.id),
                fix: Some(Fix::Arrange),
                is_passable: false,
            });
        }
    }
    let events = document.plate(job.plate).map_or(0, |plate| plate.custom_gcode.items.len());
    if events > 0 && job.is_by_object() {
        problems.push(Problem {
            kind: Kind::Other,
            severity: Severity::Warning,
            text: "Pauses and other insertions between layers are left out while objects are printed one after the other."
                .into(),
            object: None,
            setting: Some(keys::SEQUENCE_MODE.id),
            fix: None,
            is_passable: false,
        });
    }
    problems.sort_by_key(|p| std::cmp::Reverse(p.severity));
    problems
}

/// A problem in the engine's words, with the names that the user knows.
pub(super) fn problem(
    job: &SliceRequest,
    objects: &[ObjectId],
    problem: &rslicer_engine::Problem,
) -> Problem {
    let object = problem.object.and_then(|index| objects.get(index)).copied();
    // Said once, about the print, if the object has nothing to do with it.
    let object = object.filter(|id| {
        let is_shared = job.document.object(*id).is_some_and(|object| takes_all_from_print(object));
        !(is_shared && is_about_lines(&problem.reason))
    });
    let name = object.and_then(|id| job.document.object(id)).map(|o| o.name.as_str());
    let source = object.and_then(|id| job.document.object(id)).map(|object| &**object);
    let millimeters = |id: OptionId| job.number(source, id);
    let (kind, thickness) = match problem.reason {
        Reason::LayerOverNozzle if problem.setting == Some(keys::LAYER_FIRST_LAYER_HEIGHT.into()) => {
            (Kind::ThickFirstLayer, millimeters(keys::LAYER_FIRST_LAYER_HEIGHT.into()))
        }
        Reason::LayerOverNozzle | Reason::ThinLines | Reason::RoundLines => {
            (Kind::ThickLayers, millimeters(keys::LAYER_HEIGHT.into()))
        }
        Reason::CarriageOutsideBed => (Kind::NearEdge, 0.0),
        _ => (Kind::Other, 0.0),
    };
    let whose = name.map_or("The".to_owned(), |name| format!("“{name}”’s"));
    let text = match (&problem.reason, problem.setting) {
        (Reason::LayerOverNozzle, _) => {
            let nozzles = job.config.get_or_default(keys::NOZZLE_DIAMETER);
            let nozzle = nozzles.iter().copied().fold(f64::INFINITY, f64::min);
            let layers = if kind == Kind::ThickLayers { "Layers" } else { "A first layer" };
            format!("{layers} of {thickness} mm are too thick for a {nozzle} mm nozzle.")
        }
        (Reason::ThinLines, _) => {
            format!(
                "{whose} lines are too narrow for this layer height. Lines have to be wider than the layer is high, and the layers have {thickness} mm."
            )
        }
        (Reason::RoundLines, _) => {
            format!(
                "{whose} lines are only as wide as the layer is high. They may not stick well to each other."
            )
        }
        (Reason::Setting(reason), Some(id)) => {
            let title = catalogue().find(id).map_or(id.name(), |s| s.title.as_str());
            unusable(title, reason)
        }
        (reason, _) => about(name, &reason.to_string()),
    };
    let severity = match (&problem.warning, &problem.reason) {
        (None, _) => Severity::Error,
        (Some(rslicer_print::Severity::Notice), Reason::Unfinished(_)) => Severity::Warning,
        (Some(rslicer_print::Severity::Notice), _) => Severity::Note,
        (Some(rslicer_print::Severity::Critical), _) => Severity::Warning,
    };
    let fix = (kind == Kind::NearEdge).then_some(Fix::Arrange);
    Problem { kind, severity, text, object, setting: problem.setting, fix, is_passable: false }
}

/// Whether it is the values that are wrong, whatever is printed with them.
fn is_about_lines(reason: &Reason) -> bool {
    matches!(reason, Reason::LayerOverNozzle | Reason::ThinLines | Reason::RoundLines | Reason::Setting(_))
}

/// Whether the object is printed with the settings of the whole print. Its filament says nothing about how.
fn takes_all_from_print(object: &Object) -> bool {
    let is_own = |settings: &DynamicConfig| settings.ids().any(|id| id != keys::FILAMENT_FOR_OBJECT.id);
    object.layer_heights.is_empty()
        && object.height_ranges.is_empty()
        && !is_own(&object.settings)
        && !object.parts.iter().any(|part| is_own(&part.settings))
}

/// Puts the name of an object into a sentence about "the object".
pub(super) fn about(name: Option<&str>, text: &str) -> String {
    match name {
        Some(name) if text.contains("The object") => text.replacen("The object", &format!("“{name}”"), 1),
        Some(name) => format!("“{name}”: {text}"),
        None => text.to_owned(),
    }
}

/// Overhangs flatter than this need support, in degrees from the horizontal.
fn threshold_angle(job: &SliceRequest, object: &Object) -> f32 {
    let angle = job.number(Some(object), keys::SUPPORT_THRESHOLD_ANGLE.id) as f32;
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
    use std::sync::Arc;

    use glam::DVec3;
    use rslicer_model::Document;

    use super::*;
    use crate::engine::tests::job;
    use crate::state::project::tests::{add_cube, project};

    fn problems(project: Document) -> Vec<Problem> {
        check(&job(project))
    }

    #[test]
    fn a_cube_in_the_middle_is_fine() {
        assert_eq!(problems(project()), []);
    }

    #[test]
    fn a_wrong_value_of_the_print_is_said_once_and_of_no_object() {
        let mut p = project();
        let with_thick_layers = |p: &Document| {
            let mut job = job(p.clone());
            Arc::make_mut(&mut job.config).set(keys::LAYER_HEIGHT, 0.6);
            check(&job)
        };
        let found = with_thick_layers(&p);
        let thick: Vec<_> = found.iter().filter(|p| p.kind == Kind::ThickLayers).collect();
        assert!(!thick.is_empty() && thick.iter().all(|p| p.object.is_none()), "{thick:?}");
        let texts: std::collections::HashSet<_> = thick.iter().map(|p| &p.text).collect();
        assert_eq!(texts.len(), thick.len());
        let id = p.objects[0].id;
        p.object_mut(id).unwrap().settings.set(keys::LAYER_HEIGHT, 0.7);
        assert!(with_thick_layers(&p).iter().any(|p| p.kind == Kind::ThickLayers && p.object == Some(id)));
    }

    #[test]
    fn finds_what_is_wrong_and_how_to_fix_it() {
        let mut p = project();
        let copy = p.objects[0].instances[0].id;
        p.instance_mut(copy).unwrap().transform.translation = DVec3::new(2.0, 100.0, 5.0);
        let found = problems(p);
        assert_eq!(found[0].severity, Severity::Error);
        assert_eq!(found[0].fix, Some(Fix::Arrange));
        assert!(found.iter().any(|p| p.fix == Some(Fix::DropToPlate)));
        assert!(found.iter().any(|p| p.fix == Some(Fix::TurnOn(keys::SUPPORT_ENABLED.id))));
    }

    #[test]
    fn overlapping_objects_collide_but_neighbors_do_not() {
        for (x, expected) in [(110.0, true), (121.0, false)] {
            let mut p = project();
            add_cube(&mut p, "Second", DVec3::new(x, 100.0, 0.0));
            assert_eq!(problems(p).iter().any(|p| p.text.contains("overlap")), expected);
        }
    }

    #[test]
    fn insertions_between_layers_need_all_objects_at_once() {
        let mut p = project();
        add_cube(&mut p, "Second", DVec3::new(200.0, 200.0, 0.0));
        let plate = p.plates[0].id;
        let pause = rslicer_config::CustomGcodeItem { print_z: 2.0, ..Default::default() };
        p.plates.get_mut(plate).unwrap().custom_gcode.items.push(pause);
        let is_left_out = |p: &Document| {
            problems(p.clone())
                .iter()
                .any(|p| p.text.contains("left out") && p.setting == Some(keys::SEQUENCE_MODE.id))
        };
        assert!(!is_left_out(&p));
        p.setup.as_mut().unwrap().edit().process.edits.set(keys::SEQUENCE_MODE, PrintSequence::ByObject);
        assert!(is_left_out(&p));
        let second = p.objects[1].id;
        p.remove_object(second);
        assert!(!is_left_out(&p), "one object is printed layer by layer all the same");
    }

    #[test]
    fn invalid_settings_block() {
        let mut p = project();
        p.setup.as_mut().unwrap().edit().process.edits.set(keys::LAYER_HEIGHT, 0.0);
        let found = problems(p);
        assert!(
            found.iter().any(|p| p.setting == Some(keys::LAYER_HEIGHT.id) && p.severity == Severity::Error)
        );
    }
}
