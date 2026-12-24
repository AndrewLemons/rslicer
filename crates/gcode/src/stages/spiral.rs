use rslicer_config::PrintConfig;
use rslicer_geometry::{Path, Point, SegmentTree, mm_to_units_f64};

use super::Stage;
use crate::{Cmd, Layer, MoveKind, Section};

/// Prints a vase as one line that rises steadily, without seams.
///
/// Expects layers of one closed line each, which begin with a move to their height.
// Orca: GCode/SpiralVase.cpp
pub struct SpiralVase {
    /// Units.
    min_length: f64,
    /// Points of a layer blend into the last layer if that is closer than this, in units.
    smoothing: Option<f64>,
    starting_flow: f64,
    finishing_flow: f64,
    /// The previous layer was part of the spiral.
    active: bool,
    /// The line that the last layer was made from.
    previous: Option<SegmentTree>,
    /// Where the spiral got to, if smoothing moved it.
    last: Point,
    held: Option<Layer>,
}

impl SpiralVase {
    pub fn new(config: &PrintConfig) -> Self {
        let spiral = &config.spiral;
        let smoothing = spiral.spiral_mode_max_xy_smoothing.over(config.extruders.nozzle_diameter.at(0));
        Self {
            min_length: mm_to_units_f64((2.0 * config.output.resolution).max(1e-4)),
            smoothing: spiral.spiral_mode_smooth.then(|| mm_to_units_f64(smoothing)),
            starting_flow: spiral.spiral_starting_flow_ratio,
            finishing_flow: spiral.spiral_finishing_flow_ratio,
            active: false,
            previous: None,
            last: Point::ZERO,
            held: None,
        }
    }

    fn layer(&mut self, layer: &mut Layer, is_last: bool) {
        if !layer.spiral {
            self.active = false;
            self.previous = None;
            return;
        }
        let is_first = !std::mem::replace(&mut self.active, true);
        // The way of the layer, without lines too short to be printed.
        let mut state = layer.start.clone();
        let mut rise = 0;
        let mut total = 0.0;
        let mut points = vec![];
        for step in layer.steps() {
            if let Cmd::Move { kind, to, dz, e } = step.op.cmd() {
                rise += dz;
                let length = state.pos.distance(to);
                if kind == MoveKind::Extrude && e > 0.0 && length >= self.min_length {
                    points.push(to);
                    total += length;
                }
            }
            state.apply(step.op);
        }
        if total <= 0.0 {
            return;
        }

        let mut state = layer.start.clone();
        let mut ops = Vec::with_capacity(layer.ops.len());
        // The line once more at its final height, fading out.
        let mut fading = vec![];
        let mut done = 0.0;
        let mut z = 0;
        for step in layer.steps() {
            let op = step.op;
            if step.is_effect {
                if let Cmd::Move { dz, .. } = op.cmd() {
                    z += dz;
                }
                ops.push(op);
                state.apply(op);
                continue;
            }
            match op.cmd() {
                Cmd::Move { kind: MoveKind::Extrude, to, e, .. } if e > 0.0 => {
                    let length = state.pos.distance(to);
                    if length >= self.min_length {
                        done += length;
                        let share = done / total;
                        let mut e = f64::from(e);
                        if is_last {
                            let e = e * (self.finishing_flow + (1.0 - share) * (1.0 - self.finishing_flow));
                            fading.push(Cmd::Move { kind: MoveKind::Extrude, to, dz: 0, e: e as f32 }.into());
                        }
                        if is_first {
                            e *= self.starting_flow + share * (1.0 - self.starting_flow);
                        }
                        let mut target = to;
                        if let Some(max) = self.smoothing {
                            if let Some(near) = self.previous.as_ref().and_then(|p| p.nearest_within(to, max))
                            {
                                target = Point::from_f64(near.point.as_f64().lerp(to.as_f64(), share));
                                let moved = self.last.distance(target);
                                e *= moved / length;
                                if moved < self.min_length {
                                    state.apply(op);
                                    continue;
                                }
                            }
                            self.last = target;
                        }
                        let up = (f64::from(rise) * share).round() as i32;
                        ops.push(
                            Cmd::Move { kind: MoveKind::Extrude, to: target, dz: up - z, e: e as f32 }.into(),
                        );
                        z = up;
                    }
                }
                // The line goes on where the last layer ended.
                Cmd::Move { .. } | Cmd::Filament { .. } | Cmd::FirmwareRetract(_) => {}
                _ => {
                    ops.push(op);
                    if is_last && !matches!(op.cmd(), Cmd::Raw { .. }) {
                        fading.push(op);
                    }
                }
            }
            state.apply(op);
        }
        ops.append(&mut fading);
        layer.ops = ops;
        if self.smoothing.is_some() {
            // The first layer of a spiral has no line below that it could follow.
            self.previous = Some(SegmentTree::from_paths([Path::new(&points)]));
        }
    }
}

impl Stage for SpiralVase {
    fn run(&mut self, layers: Vec<Layer>, last: bool) -> Vec<Layer> {
        let mut done = Vec::with_capacity(layers.len() + 1);
        for layer in layers {
            if let Some(mut held) = self.held.replace(layer) {
                let is_last = self.held.as_ref().is_some_and(|next| next.section == Section::End);
                self.layer(&mut held, is_last);
                done.push(held);
            }
        }
        if last && let Some(mut held) = self.held.take() {
            self.layer(&mut held, true);
            done.push(held);
        }
        done
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::State;
    use crate::stream::at;

    /// A stack of squares, as `tests/fff_print` uses for this in the reference.
    fn vase(layers: u32) -> Vec<Layer> {
        let corners = [[10.0, 0.0], [10.0, 10.0], [0.0, 10.0], [0.0, 0.0]].map(|[x, y]| at(x, y));
        (0..layers)
            .map(|i| {
                let mut layer = Layer::new(Section::Layer, i, 0.2 * f64::from(i + 1), 0.2, State::default());
                layer.spiral = i > 0;
                layer.push(Cmd::Filament { e: -0.8 });
                layer.push(Cmd::Move { kind: MoveKind::Travel, to: Point::ZERO, dz: 20_000, e: 0.0 });
                layer.push(Cmd::Filament { e: 0.8 });
                for to in corners {
                    layer.push(Cmd::Move { kind: MoveKind::Extrude, to, dz: 0, e: 1.0 });
                }
                layer
            })
            .collect()
    }

    fn moves(layer: &Layer) -> Vec<(i32, f32)> {
        let e = |op: &crate::Op| if let Cmd::Move { dz, e, .. } = op.cmd() { Some((dz, e)) } else { None };
        layer.ops.iter().filter_map(e).collect()
    }

    #[test]
    fn rises_with_the_line() {
        let mut config = PrintConfig::default();
        config.spiral.spiral_starting_flow_ratio = 0.0;
        config.spiral.spiral_finishing_flow_ratio = 0.0;
        let mut stage = SpiralVase::new(&config);
        let mut layers = stage.run(vase(4), false);
        layers.extend(stage.run(vec![], true));
        assert_eq!(layers.len(), 4);
        assert_eq!(layers[0].ops, vase(1)[0].ops);
        assert_eq!(moves(&layers[1]), [(5000, 0.25), (5000, 0.5), (5000, 0.75), (5000, 1.0)]);
        assert_eq!(moves(&layers[2]), [(5000, 1.0); 4]);
        let last = moves(&layers[3]);
        assert_eq!(last[..4], [(5000, 1.0); 4]);
        assert_eq!(last[4..], [(0, 0.75), (0, 0.5), (0, 0.25), (0, 0.0)]);
        assert!(layers[1..].iter().all(|l| l.ops.iter().all(|op| !matches!(op.cmd(), Cmd::Filament { .. }))));
    }
}
