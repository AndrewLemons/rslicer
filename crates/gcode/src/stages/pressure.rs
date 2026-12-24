use std::f64::consts::FRAC_PI_4;

use rayon::prelude::*;
use rslicer_config::PrintConfig;

use super::{Rewriter, Stage};
use crate::{Cmd, Feature, Layer, MoveKind, Op, Span};

/// Travel between two lines up to this length does not let the pressure drop, in mm.
const GAP: f64 = 3.0;
/// Rates that differ by less are left alone, in mm³/min.
const TRIVIAL: f64 = 10.0;
/// mm/min
const MIN_SPEED: f64 = 60.0;

/// Limits how fast the volumetric rate changes from line to line, so that the pressure in the nozzle can follow.
///
/// Lines before a slower one slow down gradually, and lines after it speed up gradually. Long moves are split.
// Orca: GCode/PressureEqualizer.cpp
pub struct PressureEqualizer {
    /// mm³/min²
    slope: f64,
    /// Longest move with changing speed, in mm.
    segment: f64,
    outer_only: bool,
    /// mm², by filament.
    areas: Vec<f64>,
    /// The last layer, which may have to slow down for the next one.
    held: Option<Layer>,
    /// The end of the layers that are done.
    before: Before,
    speed: f32,
}

#[derive(Clone, Copy, Default)]
struct Before {
    /// Rate of the last line.
    rate: Option<f64>,
    /// Whether it may be printed without a steady rate.
    is_ironing: bool,
    /// Travel since then in mm.
    gap: f64,
}

/// An extruding move. Rates are in mm³/min.
#[derive(Clone, Copy, Debug)]
struct Extrusion {
    op: u32,
    rate: f64,
    start: f64,
    end: f64,
    length: f64,
    /// mm/min
    speed: f64,
    /// Travel before it in mm.
    gap: f64,
    /// Its speed may change.
    is_free: bool,
    /// Neither the lines before nor after adapt to it.
    is_ironing: bool,
}

impl Extrusion {
    /// Rate that can be reached over the length of the move, starting from `rate`.
    fn reach(&self, rate: f64, slope: f64) -> f64 {
        (rate * rate + 2.0 * self.rate * self.length * slope / self.speed).sqrt()
    }

    fn is_changed(&self) -> bool {
        self.start < self.rate || self.end < self.rate
    }
}

impl PressureEqualizer {
    /// `None` if the settings do not ask for it.
    pub fn new(config: &PrintConfig) -> Option<Self> {
        let travel = &config.travel;
        let slope = travel.max_volumetric_extrusion_rate_slope;
        (slope > 0.0).then(|| Self {
            slope: slope * 3600.0,
            segment: travel.max_volumetric_extrusion_rate_slope_segment_length.max(0.1),
            outer_only: travel.extrusion_rate_smoothing_external_perimeter_only,
            areas: config.filament.filament_diameter.as_slice().iter().map(|d| FRAC_PI_4 * d * d).collect(),
            held: None,
            before: Before::default(),
            speed: 0.0,
        })
    }

    fn extrusions(&self, layer: &Layer) -> (Vec<Extrusion>, f64) {
        let mut found = vec![];
        let mut state = layer.start.clone();
        let mut gap = 0.0;
        for step in layer.steps() {
            if let Cmd::Move { kind, to, dz, e } = step.op.cmd() {
                let span = state.span(to, dz);
                let length = span.length();
                if kind == MoveKind::Extrude && e > 0.0 && length > 0.0 && state.feedrate > 0.0 {
                    let feature = state.line.feature;
                    let speed = f64::from(state.feedrate);
                    let area = self.areas.get(usize::from(state.tool)).or(self.areas.first()).copied();
                    let rate = area.unwrap_or(FRAC_PI_4 * 1.75 * 1.75) * speed * f64::from(e) / length;
                    let is_free = !step.is_effect
                        && match feature {
                            Feature::OuterWall | Feature::OverhangWall => true,
                            Feature::Bridge | Feature::Ironing | Feature::PrimeTower | Feature::Custom => {
                                false
                            }
                            _ => !self.outer_only,
                        };
                    found.push(Extrusion {
                        op: step.index as u32,
                        rate,
                        start: rate,
                        end: rate,
                        length,
                        speed,
                        gap: std::mem::take(&mut gap),
                        is_free,
                        is_ironing: feature == Feature::Ironing,
                    });
                } else {
                    gap += span.flat_length();
                }
            }
            state.apply(step.op);
        }
        (found, gap)
    }

    /// Lowers the rates at the ends of the lines until no change is too steep.
    // Orca: PressureEqualizer.cpp::PressureEqualizer::adjust_volumetric_rate
    fn limit(&self, all: &mut [Extrusion], before: Before) {
        let mut next: Option<(f64, f64, bool)> = None;
        for x in all.iter_mut().rev() {
            if let Some((rate, gap, is_ironing)) = next
                && gap <= GAP
                && x.is_free
                && !is_ironing
            {
                x.end = x.end.min(rate);
                x.start = x.start.min(x.reach(x.end, self.slope));
            }
            next = Some((x.start, x.gap, x.is_ironing));
        }
        let mut last = before.rate.map(|rate| (rate, before.gap, before.is_ironing));
        for x in all {
            if let Some((rate, gap, is_ironing)) = last
                && gap + x.gap <= GAP
                && x.is_free
                && !is_ironing
            {
                x.start = x.start.min(rate);
                x.end = x.end.min(x.reach(x.start, self.slope));
            }
            last = Some((x.end, 0.0, x.is_ironing));
        }
    }

    fn rewrite(&self, layer: &mut Layer, changes: &[Extrusion], speed: f32) -> f32 {
        let mut out = Rewriter::new(layer, speed);
        let mut state = layer.start.clone();
        let mut changes = changes.iter().filter(|x| x.is_changed()).peekable();
        let mut pieces = vec![];
        for step in layer.steps() {
            if step.is_effect {
                out.copy_effect(step.op);
            } else if let Some(x) = changes.next_if(|x| x.op as usize == step.index)
                && let Cmd::Move { to, dz, e, .. } = step.op.cmd()
            {
                pieces.clear();
                self.split(x, &mut pieces);
                write_pieces(&mut out, step.op, state.span(to, dz), e, &pieces);
            } else {
                out.copy(step.op, None);
            }
            state.apply(step.op);
        }
        let (ops, speed) = out.finish();
        layer.ops = ops;
        speed
    }

    /// Splits a move into pieces of steady speed: the share of the length where each ends, and its speed in mm/min.
    // Orca: PressureEqualizer.cpp::PressureEqualizer::output_gcode_line
    fn split(&self, x: &Extrusion, pieces: &mut Vec<(f64, f64)>) {
        let parts = |length: f64| (length / self.segment).ceil().max(1.0);
        let speed = |rate: f64| x.speed * rate / x.rate;
        let ramp = |pieces: &mut Vec<_>, [from, to]: [f64; 2], [v0, v1]: [f64; 2]| {
            let n = parts((to - from) * x.length);
            for i in 1..=n as u32 {
                let i = f64::from(i);
                pieces.push((from + (to - from) * i / n, v0 + (v1 - v0) * (i - 0.5) / n));
            }
        };
        let steepest = (x.end - x.start).abs().max(x.rate - x.start).max(x.rate - x.end);
        if parts(x.length) == 1.0 || steepest < TRIVIAL {
            pieces.push((1.0, speed(0.5 * (x.start + x.end))));
            return;
        }
        let (v0, v1) = (speed(x.start), speed(x.end));

        // Speed up and slow down again, with a steady piece in between.
        if x.rate > x.start && x.rate > x.end {
            let volume = x.length * x.rate / x.speed;
            let sloped = volume * (1.0 - self.segment / x.length);
            let (r2, s2, e2) = (x.rate * x.rate, x.start * x.start, x.end * x.end);
            let peak = if (2.0 * r2 - s2 - e2) / (2.0 * self.slope) > sloped {
                ((2.0 * sloped * self.slope + s2 + e2) / 2.0).sqrt()
            } else {
                x.rate
            };
            if peak - x.start.max(x.end) >= TRIVIAL {
                let top = speed(peak);
                let up = (peak - x.start) / self.slope * (top + v0) / 2.0 / x.length;
                let down = (peak - x.end) / self.slope * (top + v1) / 2.0 / x.length;
                ramp(pieces, [0.0, up], [v0, top]);
                pieces.push((1.0 - down, top));
                ramp(pieces, [1.0 - down, 1.0], [top, v1]);
                return;
            }
        }

        // One slope, and a steady rest if there is one.
        let mean = 0.5 * (v0 + v1);
        let share = ((x.start - x.end).abs() / self.slope * mean / x.length).min(1.0);
        let steady = (1.0 - share) * x.length;
        if steady < 0.5 * self.segment {
            ramp(pieces, [0.0, 1.0], [v0, v1]);
        } else if x.start < x.end {
            ramp(pieces, [0.0, share], [v0, v1]);
            pieces.push((1.0, v1));
        } else {
            pieces.push((1.0 - share, v0));
            ramp(pieces, [1.0 - share, 1.0], [v0, v1]);
        }
    }

    fn process(&mut self, layers: &mut [Layer], next: Option<&Layer>) {
        let all: Vec<&Layer> = layers.iter().chain(next).collect();
        let found: Vec<(Vec<Extrusion>, f64)> = all.par_iter().map(|l| self.extrusions(l)).collect();
        // One list, in which the gap at the end of a layer counts for the first line of the next.
        let mut lines = Vec::with_capacity(found.iter().map(|f| f.0.len()).sum());
        let mut ends = vec![];
        let mut gap = 0.0;
        for (extrusions, rest) in &found {
            let first = lines.len();
            lines.extend_from_slice(extrusions);
            if let Some(x) = lines.get_mut(first) {
                x.gap += std::mem::take(&mut gap);
            }
            gap += rest;
            ends.push((lines.len(), gap));
        }
        self.limit(&mut lines, self.before);

        let mut from = 0;
        for (layer, (to, _)) in layers.iter_mut().zip(&ends) {
            self.speed = self.rewrite(layer, &lines[from..*to], self.speed);
            from = *to;
        }
        if let Some((to, gap)) = layers.len().checked_sub(1).map(|i| ends[i]) {
            match lines[..to].last() {
                Some(x) => self.before = Before { rate: Some(x.end), is_ironing: x.is_ironing, gap },
                None => self.before.gap += gap,
            }
        }
    }
}

fn write_pieces(out: &mut Rewriter, op: Op, span: Span, e: f32, pieces: &[(f64, f64)]) {
    let (mut z, mut from) = (0, 0.0);
    // Pieces with the same speed in whole mm/s become one.
    let round = |v: f64| (v.max(MIN_SPEED) / 60.0).round() * 60.0;
    for (i, &(share, speed)) in pieces.iter().enumerate() {
        let speed = round(speed);
        if pieces.get(i + 1).is_some_and(|next| round(next.1) == speed) {
            continue;
        }
        let (to, up) = span.at(share);
        if pieces.len() > 1
            && let Some(arc) = &span.arc
        {
            out.arc = Some(Cmd::Arc { center: arc.center, ccw: arc.is_ccw() }.into());
        }
        let e = if share - from >= 1.0 { e } else { (f64::from(e) * (share - from)) as f32 };
        let Cmd::Move { kind, .. } = op.cmd() else { return };
        out.copy(Cmd::Move { kind, to, dz: up - z, e }.into(), Some(speed as f32));
        (z, from) = (up, share);
    }
}

impl Stage for PressureEqualizer {
    fn run(&mut self, layers: Vec<Layer>, last: bool) -> Vec<Layer> {
        let mut layers: Vec<Layer> = self.held.take().into_iter().chain(layers).collect();
        let next = if last { None } else { layers.pop() };
        self.process(&mut layers, next.as_ref());
        self.held = next;
        layers
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stream::at;
    use crate::{Line, Section, State};

    fn stage(edit: impl FnOnce(&mut PrintConfig)) -> PressureEqualizer {
        let mut config = PrintConfig::default();
        config.travel.max_volumetric_extrusion_rate_slope = 10.0;
        config.travel.max_volumetric_extrusion_rate_slope_segment_length = 1.0;
        edit(&mut config);
        PressureEqualizer::new(&config).unwrap()
    }

    /// Lines along X with their feature, length in mm and speed in mm/s.
    fn layer(lines: &[(Feature, f64, f32)]) -> Layer {
        let mut layer = Layer::new(Section::Layer, 1, 0.4, 0.2, State::default());
        let mut x = 0.0;
        for &(feature, length, speed) in lines {
            x += length;
            layer.push(Cmd::Line(Line { feature, ..Line::default() }));
            layer.push(Cmd::Feedrate(speed * 60.0));
            let kind = MoveKind::Extrude;
            layer.push(Cmd::Move { kind, to: at(x, 0.0), dz: 0, e: (0.04 * length) as f32 });
        }
        layer
    }

    /// Length, speed in mm/s and filament of each move.
    fn moves(layer: &Layer) -> Vec<(f64, f64, f64)> {
        let mut moves = vec![];
        layer.walk(|state, cmd| {
            if let Cmd::Move { to, e, .. } = cmd {
                moves.push((state.length_to(to), f64::from(state.feedrate) / 60.0, f64::from(e)));
            }
        });
        moves
    }

    #[test]
    fn slopes_on_both_sides_of_a_slow_line() {
        let wall = Feature::InnerWall;
        let before = layer(&[(wall, 40.0, 200.0), (wall, 5.0, 20.0), (wall, 40.0, 200.0)]);
        let after = stage(|_| {}).run(vec![before], true);
        let moves = moves(&after[0]);
        assert!(moves.len() > 40, "{moves:?}");
        let total = moves.iter().fold((0.0, 0.0), |sum, m| (sum.0 + m.0, sum.1 + m.2));
        assert!((total.0 - 85.0).abs() < 1e-3 && (total.1 - 3.4).abs() < 1e-4, "{total:?}");
        let slow = moves.iter().position(|m| m.1 == 20.0).unwrap();
        assert!(moves[..=slow].is_sorted_by(|a, b| a.1 >= b.1), "{moves:?}");
        assert!(moves[slow..].is_sorted_by(|a, b| a.1 <= b.1), "{moves:?}");
        // The speed rises evenly with the distance, so the slope is up to twice the mean one at the fast end. Speeds
        // are whole mm/s.
        let area = 0.04 * FRAC_PI_4 * 1.75 * 1.75;
        for pair in moves[slow + 1..].windows(2) {
            let time = pair[0].0 / pair[0].1;
            assert!((pair[1].1 - pair[0].1 - 1.0) * area / time < 2.0 * 10.0, "{pair:?}");
        }
    }

    #[test]
    fn leaves_other_lines_alone() {
        let speeds = |a, b, edit: fn(&mut PrintConfig)| {
            let after = stage(edit).run(vec![layer(&[(a, 30.0, 200.0), (b, 5.0, 20.0)])], true);
            moves(&after[0]).len()
        };
        assert_eq!(speeds(Feature::Bridge, Feature::InnerWall, |_| {}), 2);
        assert_eq!(speeds(Feature::InnerWall, Feature::Ironing, |_| {}), 2);
        assert!(speeds(Feature::InnerWall, Feature::Bridge, |_| {}) > 2);
        let outer = |c: &mut PrintConfig| c.travel.extrusion_rate_smoothing_external_perimeter_only = true;
        assert_eq!(speeds(Feature::InnerWall, Feature::OuterWall, outer), 2);
        assert!(speeds(Feature::OuterWall, Feature::InnerWall, outer) > 2);
    }

    #[test]
    fn batches_make_no_difference() {
        let wall = Feature::InnerWall;
        let layers = || {
            let speeds = [200.0, 20.0, 150.0, 30.0, 200.0];
            speeds.map(|v| {
                let mut layer = layer(&[(wall, 0.0, v), (wall, 12.0, v)]);
                layer.start.pos = at(12.0, 0.0);
                layer.ops.drain(..3);
                layer
            })
        };
        let whole = stage(|_| {}).run(layers().to_vec(), true);
        let mut stage = stage(|_| {});
        let mut parts = vec![];
        for layer in layers() {
            parts.extend(stage.run(vec![layer], false));
        }
        parts.extend(stage.run(vec![], true));
        assert_eq!(whole.len(), parts.len());
        for (a, b) in whole.iter().zip(&parts) {
            assert_eq!(a.ops, b.ops);
        }
    }

    #[test]
    fn splits_arcs() {
        let mut layer = layer(&[(Feature::OuterWall, 1.0, 20.0)]);
        layer.push(Cmd::Feedrate(12_000.0));
        layer.push(Cmd::Arc { center: at(1.0, 10.0), ccw: true });
        let kind = MoveKind::Extrude;
        layer.push(Cmd::Move {
            kind,
            to: at(1.0, 20.0),
            dz: 0,
            e: (10.0 * std::f64::consts::PI * 0.04) as f32,
        });
        let after = stage(|_| {}).run(vec![layer], true);
        let moves = moves(&after[0]);
        assert!(moves.len() > 5);
        assert!(
            (moves.iter().map(|m| m.0).sum::<f64>() - 1.0 - 10.0 * std::f64::consts::PI).abs() < 1e-3,
            "{moves:?}"
        );
    }
}
