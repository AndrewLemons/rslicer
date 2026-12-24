use rayon::prelude::*;
use rslicer_config::PrintConfig;
use rslicer_config::enums::ArcFitting;
use rslicer_geometry::{ArcFit, Path, Point, fit_arcs, mm_to_units_f64, simplify_path_into, units_to_mm};

use super::Stage;
use crate::pchip::Pchip;
use crate::{Cmd, Feature, Layer, LineFlags, MoveKind, Op, State};

/// Tolerance for arcs in lines whose exact course does not matter, in mm.
// Orca: libslic3r.h SPARSE_INFILL_RESOLUTION, SUPPORT_RESOLUTION
const SPARSE_INFILL_TOLERANCE: f64 = 0.04;
const SUPPORT_TOLERANCE: f64 = 0.0375;
/// Shorter moves are left out, in units.
const MIN_LENGTH: f64 = 10.0;

/// How much flow a short line of solid infill gets.
///
/// The pressure in the nozzle has no time to settle within a short line, so it comes out too thick.
// Orca: GCode/SmallAreaInfillFlowCompensator.cpp
#[derive(Clone, Debug)]
pub struct FlowModel(Pchip);

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum FlowModelError {
    #[error("\"{0}\" is not a length and a factor, separated by a comma")]
    Malformed(String),
    #[error("the first length must be 0")]
    First,
    #[error("lengths must increase from point to point")]
    Lengths,
    #[error("factors must increase from point to point")]
    Factors,
    #[error("the last factor must be 1")]
    Last,
}

impl FlowModel {
    /// Reads points like `0.5, 0.8`: a length in mm and a flow factor. `None` if there are no points.
    pub fn parse<'a>(lines: impl IntoIterator<Item = &'a str>) -> Result<Option<Self>, FlowModelError> {
        let mut points: Vec<[f64; 2]> = vec![];
        for line in lines {
            // A line without a comma is no point.
            let Some((length, factor)) = line.split_once(',') else { continue };
            if length.trim().is_empty() {
                continue;
            }
            let number = |text: &str| {
                rslicer_compat::parse_f64(text.trim())
                    .ok_or_else(|| FlowModelError::Malformed(line.to_owned()))
            };
            points.push([number(length)?, number(factor)?]);
        }
        let (Some(first), Some(last)) = (points.first(), points.last()) else { return Ok(None) };
        if first[0] != 0.0 {
            return Err(FlowModelError::First);
        }
        if points.array_windows().any(|[a, b]| b[0] <= a[0]) {
            return Err(FlowModelError::Lengths);
        }
        if points.array_windows().any(|[a, b]| b[1] <= a[1]) {
            return Err(FlowModelError::Factors);
        }
        if last[1] != 1.0 {
            return Err(FlowModelError::Last);
        }
        Ok(Pchip::new(points).map(Self))
    }

    /// Factor for a line of this length in mm.
    pub fn factor(&self, length: f64) -> f64 {
        if length <= 0.0 || length > self.0.end() { 1.0 } else { self.0.at(length) }
    }
}

/// Leaves out points that make no difference, turns curves into arcs and adapts the flow of short lines.
///
/// Works on runs of extrusion within one line, all at the same height.
// Orca: LayerRegion.cpp::LayerRegion::simplify_path, GCode.cpp::GCode::_extrude
pub struct Paths {
    /// Units.
    tolerance: f64,
    arcs: ArcFitting,
    flow: Option<FlowModel>,
}

/// Memory that is used again from path to path.
#[derive(Default)]
struct Scratch {
    points: Vec<Point>,
    simple: Vec<Point>,
    out: Vec<(Option<Op>, Point, f64)>,
}

impl Paths {
    pub fn new(config: &PrintConfig) -> Result<Self, FlowModelError> {
        let output = &config.output;
        Ok(Self {
            tolerance: mm_to_units_f64(output.resolution),
            arcs: if config.spiral.spiral_mode { ArcFitting::Disabled } else { output.enable_arc_fitting },
            flow: FlowModel::parse(
                output.small_area_infill_flow_compensation_model.as_slice().iter().map(|s| &**s),
            )?,
        })
    }

    fn arc_tolerance(&self, feature: Feature) -> Option<f64> {
        let sparse = feature == Feature::SparseInfill;
        match self.arcs {
            ArcFitting::Disabled => None,
            ArcFitting::SparseInfill if !sparse => None,
            // The prime tower fits its own arcs, and custom lines stay as they are.
            _ if matches!(feature, Feature::PrimeTower | Feature::Custom | Feature::Unknown) => None,
            _ if sparse => Some(mm_to_units_f64(SPARSE_INFILL_TOLERANCE)),
            _ if feature.is_support() => Some(mm_to_units_f64(SUPPORT_TOLERANCE)),
            _ => Some(self.tolerance),
        }
    }

    fn layer(&self, layer: &mut Layer, scratch: &mut Scratch) {
        if layer.spiral {
            return;
        }
        let mut ops = Vec::with_capacity(layer.ops.len());
        let mut state = layer.start.clone();
        let mut steps = layer.steps().peekable();
        while let Some(step) = steps.next() {
            let is_path =
                |op: Op| matches!(op.cmd(), Cmd::Move { kind: MoveKind::Extrude, dz: 0, e, .. } if e > 0.0);
            // An arc from the front end means that the path is final.
            if step.is_effect || !step.op.is_move() || !is_path(step.op) || state.is_arc_next() {
                ops.push(step.op);
                state.apply(step.op);
                continue;
            }
            scratch.points.clear();
            scratch.points.push(state.pos);
            let (mut filament, mut length) = (0.0, 0.0);
            let mut op = step.op;
            while let Cmd::Move { to, e, .. } = op.cmd() {
                filament += f64::from(e);
                length += state.length_to(to);
                scratch.points.push(to);
                state.apply(op);
                match steps.next_if(|next| !next.is_effect && next.op.is_move() && is_path(next.op)) {
                    Some(next) => op = next.op,
                    None => break,
                }
            }
            if length > 0.0 {
                self.path(&state, filament / length, scratch, &mut ops);
            }
        }
        drop(steps);
        layer.ops = ops;
    }

    /// Writes the path in `scratch.points`.
    fn path(&self, state: &State, filament_per_mm: f64, scratch: &mut Scratch, ops: &mut Vec<Op>) {
        let line = state.line;
        let points = &scratch.points;
        scratch.out.clear();
        let straight =
            |points: &[Point], simple: &mut Vec<Point>, out: &mut Vec<(Option<Op>, Point, f64)>| {
                simple.clear();
                simplify_path_into(points, self.tolerance, simple);
                for [a, b] in simple.array_windows() {
                    let length = a.distance(*b);
                    if length >= MIN_LENGTH {
                        out.push((None, *b, units_to_mm(length)));
                    }
                }
            };
        match self.arc_tolerance(line.feature) {
            Some(tolerance) if points.len() > 2 => {
                for run in fit_arcs(Path::new(points), ArcFit::new(tolerance)) {
                    match run.arc {
                        Some(arc) => {
                            let op = Cmd::Arc { center: arc.center, ccw: arc.is_ccw() }.into();
                            scratch.out.push((Some(op), arc.end, units_to_mm(arc.length())));
                        }
                        None => {
                            straight(&points[run.first..=run.last], &mut scratch.simple, &mut scratch.out)
                        }
                    }
                }
            }
            _ => straight(points, &mut scratch.simple, &mut scratch.out),
        }
        let flow = self.flow.as_ref().filter(|_| line.flags.has(LineFlags::EASE_SHORT));
        for &(arc, to, length) in &scratch.out {
            ops.extend(arc);
            let e = filament_per_mm * length * flow.map_or(1.0, |f| f.factor(length));
            ops.push(Cmd::Move { kind: MoveKind::Extrude, to, dz: 0, e: e as f32 }.into());
        }
    }
}

impl Stage for Paths {
    fn run(&mut self, mut layers: Vec<Layer>, _: bool) -> Vec<Layer> {
        layers.par_iter_mut().for_each_init(Scratch::default, |scratch, layer| self.layer(layer, scratch));
        layers
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stream::at;
    use crate::{Line, Section};

    fn layer(points: &[[f64; 2]], line: Line) -> Layer {
        let mut layer = Layer::new(Section::Layer, 1, 0.4, 0.2, State::default());
        layer.push(Cmd::Line(line));
        let mut last = points[0];
        let point = |p: [f64; 2]| at(p[0], p[1]);
        layer.push(Cmd::Move { kind: MoveKind::Travel, to: point(last), dz: 0, e: 0.0 });
        for &p in &points[1..] {
            let e = 0.03 * (p[0] - last[0]).hypot(p[1] - last[1]);
            layer.push(Cmd::Move { kind: MoveKind::Extrude, to: point(p), dz: 0, e: e as f32 });
            last = p;
        }
        layer
    }

    fn run(layer: Layer, edit: impl FnOnce(&mut PrintConfig)) -> Layer {
        let mut config = PrintConfig::default();
        config.output.resolution = 0.01;
        edit(&mut config);
        Paths::new(&config).unwrap().run(vec![layer], true).remove(0)
    }

    fn filament(layer: &Layer) -> f64 {
        layer.ops.iter().map(|op| if let Cmd::Move { e, .. } = op.cmd() { f64::from(e) } else { 0.0 }).sum()
    }

    #[test]
    fn leaves_out_points_on_a_line() {
        let before = layer(&[[0.0, 0.0], [1.0, 0.001], [2.0, 0.0], [2.0, 5.0]], Line::default());
        let total = filament(&before);
        let after = run(before, |_| {});
        assert_eq!(after.moves(), 3);
        assert!((filament(&after) - total).abs() < 1e-5);
    }

    #[test]
    fn turns_curves_into_arcs() {
        let points: Vec<_> =
            (0..=40).map(|i| f64::from(i) * 0.05).map(|a| [10.0 * a.cos(), 10.0 * a.sin()]).collect();
        let line = Line { feature: Feature::OuterWall, ..Line::default() };
        let before = layer(&points, line);
        let total = filament(&before);
        let after = run(before, |c| c.output.enable_arc_fitting = ArcFitting::Enabled);
        assert_eq!(after.moves(), 2, "{:?}", after.ops);
        assert!((filament(&after) / total - 1.0).abs() < 1e-3);
        let sparse = |feature| {
            let before = layer(&points, Line { feature, ..Line::default() });
            run(before, |c| c.output.enable_arc_fitting = ArcFitting::SparseInfill).moves()
        };
        assert_eq!(sparse(Feature::SparseInfill), 2);
        assert!(sparse(Feature::OuterWall) > 5);
    }

    #[test]
    fn eases_short_lines() {
        let line = Line { flags: LineFlags::EASE_SHORT, ..Line::default() };
        let model = |c: &mut PrintConfig| {
            c.output.small_area_infill_flow_compensation_model =
                ["0,0", "1,0.5", "10,1"].map(Into::into).into_iter().collect();
        };
        let after = run(layer(&[[0.0, 0.0], [1.0, 0.0], [1.0, 20.0]], line), model);
        assert!((filament(&after) - 0.03 * 20.5).abs() < 1e-4);
        let after = run(layer(&[[0.0, 0.0], [1.0, 0.0], [1.0, 20.0]], Line::default()), model);
        assert!((filament(&after) - 0.03 * 21.0).abs() < 1e-4);
    }

    #[test]
    fn checks_flow_models() {
        let parse = |lines: &[&str]| FlowModel::parse(lines.iter().copied());
        assert!(parse(&[]).unwrap().is_none());
        assert!(parse(&["", "0,0", " 2 , 1"]).unwrap().is_some());
        assert_eq!(parse(&["1,0", "2,1"]).unwrap_err(), FlowModelError::First);
        assert_eq!(parse(&["0,0", "2,0.5", "2,1"]).unwrap_err(), FlowModelError::Lengths);
        assert_eq!(parse(&["0,0.5", "2,0.5", "3,1"]).unwrap_err(), FlowModelError::Factors);
        assert_eq!(parse(&["0,0", "2,0.5"]).unwrap_err(), FlowModelError::Last);
        assert_eq!(parse(&["0,x"]).unwrap_err(), FlowModelError::Malformed("0,x".into()));
    }
}
