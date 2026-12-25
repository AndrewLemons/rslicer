//! Finds moves of the finished print that leave the space in which the printer can print.
//!
//! Many settings widen a print: skirts, brims, rafts, support, compensations and more. So this looks at the result instead of
//! judging each of them. Custom G-code may go where it wants, because its author knows what is beside the bed.
// Orca: GCodeProcessor.cpp::GCodeProcessor::post_process (toolpath_outside), BuildVolume.cpp::BuildVolume::all_paths_inside

use rayon::prelude::*;
use rslicer_config::{OptionId, keys};
use rslicer_gcode::{Cmd, Feature, Layer, MoveKind, Section, Span};
use rslicer_geometry::glam::DVec2;
use rslicer_geometry::{AreaOps, MM_PER_UNIT, Point, Polygon, Segment, SegmentTree, units_to_mm};
use rslicer_model::{BuildVolume, Outline};

use crate::plate::Plate;
use crate::problem::{Problem, Reason};

/// For rounding, in mm.
const SLACK: f64 = 0.02;
/// How far travel moves may go beyond the area for printing, which is smaller than what the printer can reach. In mm.
const TRAVEL_SLACK: f64 = 1.0;
/// The nozzle is lifted above the highest layer too.
const LIFT: f64 = 5.0;
/// How far before the front edge of the bed filaments are primed, if the printer wants that. In mm.
// Orca: WipeTower2.cpp::WipeTower2::prime
pub(crate) const PRIMING: f64 = 10.0;
/// Between the points of an arc that are looked at, in mm.
const STEP: f64 = 1.0;

/// The worst move out of the printable space.
#[derive(Clone, Copy, Debug)]
struct Escape {
    /// `None` for a travel move.
    feature: Option<Feature>,
    /// As in [`Cmd::Object`].
    label: Option<u32>,
    at: DVec2,
    z: f64,
    /// In mm. Zero for areas that have to stay free.
    beyond: f64,
}

struct Kept {
    area: SegmentTree,
    heights: [f64; 2],
}

pub(crate) struct Space {
    pub volume: BuildVolume,
    kept: Vec<Kept>,
}

/// What is wrong with the moves of a plate, if some lead out of the printable space.
pub(crate) fn find_outside(plate: &Plate, layers: &[Layer]) -> Option<Problem> {
    let space = Space::new(BuildVolume::of(&*plate.config));
    let escapes: Vec<Escape> = layers.par_iter().filter_map(|layer| space.escape(plate, layer)).collect();
    // The first of the worst.
    let worst = escapes.into_iter().reduce(|a, b| if b.beyond > a.beyond { b } else { a })?;
    let at = worst.at;
    let reason = if worst.beyond > 0.0 {
        Reason::PathOutside { feature: worst.feature, beyond: worst.beyond, x: at.x, y: at.y, z: worst.z }
    } else {
        Reason::PathInExcludedArea { feature: worst.feature, x: at.x, y: at.y, z: worst.z }
    };
    let mut problem = Problem::error(reason);
    problem.setting = worst.feature.and_then(setting_of);
    problem.object = worst.label.and_then(|label| {
        let copies = plate.objects.iter().flat_map(|object| object.copies.iter().map(|_| object.source));
        copies.into_iter().nth(label as usize)
    });
    Some(problem)
}

/// The setting that people have to change most likely.
fn setting_of(feature: Feature) -> Option<OptionId> {
    match feature {
        Feature::Skirt => Some(keys::SKIRT_DISTANCE.id),
        Feature::Brim => Some(keys::BRIM_WIDTH.id),
        _ => None,
    }
}

/// How far a point is out of an outline, in mm.
pub(crate) fn beyond(outline: &Outline, p: DVec2) -> f64 {
    match outline {
        Outline::Rectangle(b) => (b.min - p).max(p - b.max).max(DVec2::ZERO).length(),
        Outline::Circle { center, radius } => (p.distance(*center) - radius).max(0.0),
        Outline::Custom(points) if points.len() < 3 || outline.contains(p) => 0.0,
        Outline::Custom(points) => {
            let ends = points.iter().zip(points.iter().cycle().skip(1));
            let edges = ends.map(|(a, b)| {
                let along = *b - *a;
                let share = ((p - *a).dot(along) / along.length_squared().max(1e-12)).clamp(0.0, 1.0);
                p.distance(*a + along * share)
            });
            edges.fold(f64::INFINITY, f64::min)
        }
    }
}

impl Space {
    pub fn new(volume: BuildVolume) -> Self {
        let kept = volume.excluded.iter().map(|v| {
            let outline: Polygon = v.outline.iter().map(|p| Point::from_mm(*p)).collect();
            // Lines may run along the edge.
            let area = outline.offset(-SLACK / MM_PER_UNIT);
            Kept { area: SegmentTree::from_rings(area.rings()), heights: [v.z_min, v.z_max] }
        });
        Self { kept: kept.collect(), volume }
    }

    fn escape(&self, plate: &Plate, layer: &Layer) -> Option<Escape> {
        let mut state = layer.start.clone();
        let mut worst: Option<Escape> = None;
        let mut label = None;
        let is_priming = |feature: Option<Feature>, beyond: f64| {
            // Up to the first change of the line, this counts as something that custom G-code prints.
            let is_tower = feature.is_none_or(|f| matches!(f, Feature::PrimeTower | Feature::Custom));
            layer.section == Section::Start && is_tower && (SLACK..PRIMING).contains(&beyond)
        };
        for step in layer.steps() {
            match step.op.cmd() {
                Cmd::Object { id, start } => label = start.then_some(id),
                Cmd::Move { kind, to, dz, .. } if !step.is_effect => {
                    let span = state.span(to, dz);
                    let from = f64::from(state.z) * MM_PER_UNIT;
                    let feature = (kind == MoveKind::Extrude).then_some(state.line.feature);
                    let tool = || {
                        let filament = rslicer_print::FilamentId::from_index(state.tool.into());
                        plate.tools.tool(filament).index()
                    };
                    let found = if feature.is_some() {
                        self.printed(&span, from, tool)
                    } else {
                        self.travelled(&span, from)
                    };
                    if let Some((at, z, beyond)) = found
                        && worst.is_none_or(|w| beyond > w.beyond)
                        && !is_priming(feature, beyond)
                    {
                        worst = Some(Escape { feature, label, at, z, beyond });
                    }
                }
                _ => {}
            }
            state.apply(step.op);
        }
        worst
    }

    /// Where a line is outside, how high that is and by how much.
    pub fn printed(&self, span: &Span, from: f64, tool: impl Fn() -> usize) -> Option<(DVec2, f64, f64)> {
        let top = from.max(from + f64::from(span.dz) * MM_PER_UNIT);
        let own = if self.volume.nozzles.is_empty() { None } else { self.volume.nozzles.get(tool()) };
        let of = |p: Point| {
            let p = p.to_mm();
            let aside = beyond(&self.volume.outline, p);
            (p, own.map_or(aside, |(outline, _)| aside.max(beyond(outline, p))))
        };
        let (at, aside) = points(span).map(of).fold((DVec2::ZERO, 0.0), |a, b| if b.1 > a.1 { b } else { a });
        let limits = [self.volume.height, own.map_or(0.0, |(_, height)| *height)];
        let above = limits.into_iter().filter(|limit| *limit > 0.0).map(|limit| top - limit);
        let above = above.fold(0.0, f64::max);
        if aside > SLACK || above > SLACK {
            let at = if aside > 0.0 { at } else { span.to.to_mm() };
            return Some((at, top, aside.max(above)));
        }
        let is_kept = self.kept.iter().any(|kept| {
            let is_level = top < kept.heights[1] + SLACK && top > kept.heights[0] + 1e-3;
            is_level && {
                let mut last = span.from;
                points(span).any(|p| {
                    let line = Segment::new(std::mem::replace(&mut last, p), p);
                    kept.area.contains(p) || kept.area.intersects(line)
                })
            }
        });
        is_kept.then(|| (span.to.to_mm(), top, 0.0))
    }

    /// The same for a move without a line. Moves back from where custom G-code left the nozzle are fine.
    fn travelled(&self, span: &Span, from: f64) -> Option<(DVec2, f64, f64)> {
        let at = span.to.to_mm();
        let to = from + f64::from(span.dz) * MM_PER_UNIT;
        let aside = beyond(&self.volume.outline, at);
        let is_further = aside > beyond(&self.volume.outline, span.from.to_mm()) + SLACK;
        let above =
            |z: f64| if self.volume.height > 0.0 { (z - self.volume.height - LIFT).max(0.0) } else { 0.0 };
        let is_aside = aside > TRAVEL_SLACK && is_further;
        let is_above = above(to) > SLACK && to > from;
        (is_aside || is_above)
            .then(|| (at, to, if is_aside { aside.max(above(to)) } else { above(to) + LIFT }))
    }
}

/// The ends of a line, and points along an arc.
pub(crate) fn points(span: &Span) -> impl Iterator<Item = Point> {
    let count = span.arc.map_or(1.0, |arc| (units_to_mm(arc.length()) / STEP).ceil().clamp(1.0, 1e5));
    let span = *span;
    (0..=count as u32).map(move |i| if i == 0 { span.from } else { span.at(f64::from(i) / count).0 })
}
