use std::f64::consts::FRAC_PI_4;

use rslicer_config::PrintConfig;

use super::{Stage, StageError};
use crate::pchip::Pchip;
use crate::{Cmd, Feature, Layer, MoveKind, Op, Section};

/// Smaller changes are left out.
const EPSILON: f64 = 1e-4;

/// Measured pressure advance by volumetric rate and acceleration.
// Orca: GCode/AdaptivePAInterpolator.cpp
#[derive(Clone, Debug)]
pub struct AdvanceModel {
    /// By increasing acceleration.
    curves: Vec<(f64, Pchip)>,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("line {line}: \"{text}\" does not have the form \"advance, flow, acceleration\"")]
pub struct AdvanceModelError {
    /// Counted from one.
    pub line: usize,
    pub text: String,
}

impl AdvanceModel {
    /// Reads lines of pressure advance, flow in mm³/s and acceleration in mm/s². `None` without enough measurements: it
    /// takes two flows for one acceleration.
    pub fn parse(text: &str) -> Result<Option<Self>, AdvanceModelError> {
        let mut measured: Vec<(f64, Vec<[f64; 2]>)> = vec![];
        for (i, line) in text.lines().enumerate().filter(|(_, line)| !line.trim().is_empty()) {
            let numbers: Vec<_> =
                line.split(',').map(|part| rslicer_compat::parse_f64(part.trim())).collect();
            let [Some(advance), Some(flow), Some(acceleration)] = numbers[..] else {
                return Err(AdvanceModelError { line: i + 1, text: line.trim().to_owned() });
            };
            match measured.iter_mut().find(|m| m.0 == acceleration) {
                Some((_, points)) => points.push([flow, advance]),
                None => measured.push((acceleration, vec![[flow, advance]])),
            }
        }
        measured.sort_by(|a, b| a.0.total_cmp(&b.0));
        let curves: Vec<_> = measured
            .into_iter()
            .filter_map(|(acceleration, points)| Some((acceleration, Pchip::new(points)?)))
            .collect();
        Ok((!curves.is_empty()).then_some(Self { curves }))
    }

    pub fn at(&self, flow: f64, acceleration: f64) -> f64 {
        let points: Vec<_> = self.curves.iter().map(|(a, curve)| [*a, curve.at(flow)]).collect();
        let advance = match &points[..] {
            [[_, only]] => *only,
            _ => Pchip::new(points).map_or(0.0, |curve| curve.at(acceleration)),
        };
        (advance * 1000.0).round() / 1000.0
    }
}

struct Filament {
    model: AdvanceModel,
    /// Within a line, too, when its speed or flow changes.
    within_lines: bool,
    /// Fixed value for bridges.
    bridges: Option<f64>,
    /// mm²
    area: f64,
}

/// Sets the pressure advance that fits the flow and acceleration of each line.
// Orca: GCode/AdaptivePAProcessor.cpp
pub struct AdaptiveAdvance {
    filaments: Vec<Option<Filament>>,
    /// The last value set, and for which filament.
    last: Option<(u16, f64)>,
}

/// Lines that get one value.
struct Stretch {
    /// Op to insert before.
    at: usize,
    tool: u16,
    feature: Feature,
    acceleration: f32,
    /// mm of filament and of path
    filament: f64,
    length: f64,
    /// mm/s, the highest and the last.
    top: f64,
    speed: f64,
    /// Filament per mm of the last move.
    flow: f64,
}

impl AdaptiveAdvance {
    /// `None` if no filament asks for it.
    pub fn new(config: &PrintConfig) -> Result<Option<Self>, StageError> {
        let pressure_advance = &config.pressure_advance;
        let filaments = (0..config.material.diameter.len())
            .map(|i| {
                if !pressure_advance.adaptive.enabled.at(i) || !pressure_advance.enabled.at(i) {
                    return Ok(None);
                }
                let model = AdvanceModel::parse(&pressure_advance.adaptive.model.at(i))
                    .map_err(|source| StageError::Advance { filament: i, source })?;
                let bridges = pressure_advance.adaptive.bridge_value.at(i);
                Ok(model.map(|model| Filament {
                    model,
                    within_lines: pressure_advance.adaptive.within_features.at(i),
                    bridges: (bridges > EPSILON).then_some(bridges),
                    area: FRAC_PI_4 * config.material.diameter.at(i).powi(2),
                }))
            })
            .collect::<Result<Vec<_>, StageError>>()?;
        Ok(filaments.iter().any(Option::is_some).then_some(Self { filaments, last: None }))
    }

    fn filament(&self, tool: u16) -> Option<&Filament> {
        self.filaments.get(usize::from(tool))?.as_ref()
    }

    /// The value for a stretch, if it has to be set.
    fn value(&mut self, stretch: &Stretch) -> Option<Op> {
        let filament = self.filament(stretch.tool)?;
        let flow = stretch.filament / stretch.length * filament.area;
        let is_bridge = matches!(stretch.feature, Feature::Bridge | Feature::OverhangWall);
        let value = filament
            .bridges
            .filter(|_| is_bridge)
            .unwrap_or_else(|| filament.model.at(flow * stretch.top, stretch.acceleration.into()));
        if let Some((tool, last)) = self.last
            && tool == stretch.tool
            && (last - value).abs() <= EPSILON
        {
            return None;
        }
        self.last = Some((stretch.tool, value));
        Some(Cmd::PressureAdvance(value as f32).into())
    }

    fn layer(&mut self, layer: &mut Layer) {
        let mut stretches: Vec<Stretch> = vec![];
        let mut open = false;
        let mut arc = None;
        let mut state = layer.start.clone();
        // Values that others set.
        let mut set: Vec<(usize, u16, f32)> = vec![];
        for step in layer.steps() {
            match step.op.cmd() {
                Cmd::Move { kind: MoveKind::Extrude, to, dz, e } if !step.is_effect => {
                    let at = arc.take().unwrap_or(step.index);
                    let length = state.span(to, dz).length();
                    let speed = f64::from(state.feedrate) / 60.0;
                    if length > 0.0
                        && e > 0.0
                        && let Some(filament) = self.filament(state.tool)
                    {
                        let feature = state.line.feature;
                        let flow = f64::from(e) / length;
                        let goes_on = |s: &&mut Stretch| {
                            open && s.feature == feature
                                && s.tool == state.tool
                                && !(filament.within_lines
                                    && (s.speed != speed || (s.flow - flow).abs() > 0.02 * flow))
                        };
                        match stretches.last_mut().filter(goes_on) {
                            Some(s) => {
                                s.filament += f64::from(e);
                                s.length += length;
                                s.top = s.top.max(speed);
                                (s.speed, s.flow) = (speed, flow);
                            }
                            None => stretches.push(Stretch {
                                at,
                                tool: state.tool,
                                feature,
                                acceleration: state.print_acceleration,
                                filament: e.into(),
                                length,
                                top: speed,
                                speed,
                                flow,
                            }),
                        }
                        open = true;
                    }
                }
                Cmd::Arc { .. } => arc = Some(step.index),
                Cmd::PressureAdvance(value) => set.push((step.index, state.tool, value)),
                Cmd::Move { .. }
                | Cmd::Filament { .. }
                | Cmd::FirmwareRetract(_)
                | Cmd::Raw { .. }
                | Cmd::Tool(_) => {
                    open = false;
                }
                _ => {}
            }
            state.apply(step.op);
        }
        if stretches.is_empty() && set.is_empty() {
            return;
        }
        let mut ops = Vec::with_capacity(layer.ops.len() + stretches.len());
        let mut from = 0;
        let mut set = set.into_iter().peekable();
        for stretch in &stretches {
            while let Some((_, tool, value)) = set.next_if(|s| s.0 < stretch.at) {
                self.last = Some((tool, value.into()));
            }
            if let Some(op) = self.value(stretch) {
                ops.extend_from_slice(&layer.ops[from..stretch.at]);
                ops.push(op);
                from = stretch.at;
            }
        }
        if let Some((_, tool, value)) = set.last() {
            self.last = Some((tool, value.into()));
        }
        ops.extend_from_slice(&layer.ops[from..]);
        layer.ops = ops;
    }
}

impl Stage for AdaptiveAdvance {
    fn run(&mut self, mut layers: Vec<Layer>, _: bool) -> Vec<Layer> {
        for layer in &mut layers {
            if layer.section == Section::Layer {
                self.layer(layer);
            }
        }
        layers
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stream::at;
    use crate::{Line, State};
    use rslicer_config::List;

    const MODEL: &str = "0.04,3.96,3000\n0.033,3.96,10000\n0.029,7.91,3000\n0.026,7.91,10000\n\n";

    #[test]
    fn interpolates_flow_and_acceleration() {
        let model = AdvanceModel::parse(MODEL).unwrap().unwrap();
        assert_eq!(model.at(3.96, 3000.0), 0.04);
        assert_eq!(model.at(1.0, 1000.0), 0.04);
        assert_eq!(model.at(20.0, 20000.0), 0.026);
        let middle = model.at(5.9, 6500.0);
        assert!((0.029..0.036).contains(&middle), "{middle}");
        assert!(AdvanceModel::parse("0.04,3,1000").unwrap().is_none());
        assert_eq!(AdvanceModel::parse("\n0.04,3").unwrap_err().line, 2);
        assert_eq!(AdvanceModel::parse("0.04,x,3").unwrap_err().line, 1);
    }

    /// Values for lines given by their feature and the speeds of their moves in mm/s.
    fn values(within_lines: bool, lines: &[(Feature, &[f32])]) -> Vec<f32> {
        let mut config = PrintConfig::default();
        let pressure_advance = &mut config.pressure_advance;
        config.material.diameter = List::from(vec![1.75]);
        pressure_advance.enabled = List::from(vec![true]);
        pressure_advance.adaptive.enabled = List::from(vec![true]);
        pressure_advance.adaptive.model = List::from(vec!["0.05,0,1000\n0.03,10,1000".into()]);
        pressure_advance.adaptive.within_features = List::from(vec![within_lines]);
        pressure_advance.adaptive.bridge_value = List::from(vec![0.01]);
        let mut layer = Layer::new(Section::Layer, 1, 0.4, 0.2, State::default());
        let (mut x, kind) = (0.0, MoveKind::Extrude);
        for (feature, speeds) in lines {
            x += 1.0;
            layer.push(Cmd::Move { kind: MoveKind::Travel, to: at(x, 0.0), dz: 0, e: 0.0 });
            layer.push(Cmd::Line(Line { feature: *feature, ..Line::default() }));
            for speed in *speeds {
                x += 1.0;
                layer.push(Cmd::Feedrate(speed * 60.0));
                // 0.1 mm³/mm
                layer.push(Cmd::Move { kind, to: at(x, 0.0), dz: 0, e: 0.041_575 });
            }
        }
        let mut stage = AdaptiveAdvance::new(&config).unwrap().unwrap();
        let layer = stage.run(vec![layer], true).remove(0);
        let value = |op: &Op| if let Cmd::PressureAdvance(v) = op.cmd() { Some(v) } else { None };
        layer.ops.iter().filter_map(value).collect()
    }

    #[test]
    fn follows_the_fastest_part_of_a_line() {
        let wall = Feature::InnerWall;
        assert_eq!(values(false, &[(wall, &[20.0, 50.0]), (wall, &[50.0]), (wall, &[100.0])]), [0.04, 0.03]);
        assert_eq!(values(true, &[(wall, &[25.0, 50.0]), (wall, &[50.0])]), [0.045, 0.04]);
        assert_eq!(values(false, &[(Feature::Bridge, &[50.0]), (wall, &[50.0])]), [0.01, 0.04]);
    }
}
