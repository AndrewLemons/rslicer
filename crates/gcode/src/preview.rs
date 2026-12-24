//! The stream as a preview shows it: straight moves and events, each with where, how wide and how fast.

use rslicer_geometry::{MM_PER_UNIT, Point};

use crate::{Cmd, Feature, Layer, LayerTimes, Mark, MoveKind, State};

/// What a [`PreviewMove`] does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreviewKind {
    Extrude,
    Travel,
    Wipe,
    Retract,
    Unretract,
    /// An outer wall closes here.
    Seam,
    ToolChange,
    ColorChange,
    Pause,
    CustomGcode,
}

/// A straight move, or an event at the place where the nozzle rests.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PreviewMove {
    /// Index of the op in its layer. The chords of an arc share it.
    pub op: u32,
    pub kind: PreviewKind,
    pub feature: Feature,
    /// Position of the nozzle in mm, which is the top of an extruded line.
    pub to: [f32; 3],
    /// Of the line, in mm.
    pub width: f32,
    pub height: f32,
    /// The speed asked for, in mm/s.
    pub speed: f32,
    /// How long it takes, with speeding up and slowing down.
    pub seconds: f32,
}

/// How far chords may stray from an arc, in units. Finer than a preview can show.
const DEVIATION: f64 = 1000.0;

/// How close the ends of a wall are where it has a seam, in mm.
const SEAM_GAP: f32 = 0.25;

/// Calls `show` with each move of a layer and the state it runs in: tool, fans, temperature, acceleration and so on.
/// Layers do not depend on each other, so many can be converted at once.
///
/// `times` are the layer's own, or empty if unknown.
pub fn preview(layer: &Layer, times: &LayerTimes, mut show: impl FnMut(&State, PreviewMove)) {
    let mut state = layer.start.clone();
    let mut wall = Wall::default();
    for (i, &op) in layer.ops.iter().enumerate() {
        let cmd = op.cmd();
        let from = place(state.pos, state.z);
        let base = PreviewMove {
            op: i as u32,
            kind: PreviewKind::CustomGcode,
            feature: state.line.feature,
            to: from,
            width: state.line.width,
            height: state.line.height,
            speed: state.feedrate / 60.0,
            seconds: times.normal.get(i).copied().unwrap_or(0.0),
        };
        let kind = match cmd {
            Cmd::Move { kind, e, .. } => match kind {
                MoveKind::Extrude if e > 0.0 => PreviewKind::Extrude,
                MoveKind::Wipe => PreviewKind::Wipe,
                _ => PreviewKind::Travel,
            },
            Cmd::Filament { e } if e < 0.0 => PreviewKind::Retract,
            Cmd::Filament { .. } => PreviewKind::Unretract,
            Cmd::FirmwareRetract(on) => {
                if on {
                    PreviewKind::Retract
                } else {
                    PreviewKind::Unretract
                }
            }
            Cmd::Tool(_) => PreviewKind::ToolChange,
            Cmd::Mark(Mark::ColorChange) => PreviewKind::ColorChange,
            Cmd::Mark(Mark::Pause) => PreviewKind::Pause,
            Cmd::Mark(Mark::CustomGcode) => PreviewKind::CustomGcode,
            _ => {
                state.apply(op);
                continue;
            }
        };
        let base = PreviewMove { kind, ..base };
        if let Some(seam) = wall.follow(&base) {
            show(
                &state,
                PreviewMove {
                    kind: PreviewKind::Seam,
                    feature: Feature::OuterWall,
                    to: seam,
                    seconds: 0.0,
                    ..base
                },
            );
        }
        if let Cmd::Move { to, dz, .. } = cmd {
            let span = state.span(to, dz);
            let chords = span.arc.as_ref().map_or(1, |arc| chords(arc.length(), arc.sweep));
            for c in 1..=chords {
                let (point, dz) = span.at(f64::from(c) / f64::from(chords));
                let to = place(point, state.z + dz);
                show(&state, PreviewMove { to, seconds: base.seconds / chords as f32, ..base });
            }
            state.apply(op);
        } else {
            // A new tool shows from its change on.
            state.apply(op);
            show(&state, base);
        }
    }
    let end = place(state.pos, state.z);
    if let Some(to) = wall.close(end) {
        let line = state.line;
        let seam = PreviewMove {
            op: layer.ops.len() as u32,
            kind: PreviewKind::Seam,
            feature: Feature::OuterWall,
            to,
            width: line.width,
            height: line.height,
            speed: state.feedrate / 60.0,
            seconds: 0.0,
        };
        show(&state, seam);
    }
}

fn place(point: Point, z: i32) -> [f32; 3] {
    let p = point.to_mm();
    [p.x as f32, p.y as f32, (f64::from(z) * MM_PER_UNIT) as f32]
}

/// How many chords show an arc of a length in units.
fn chords(length: f64, sweep: f64) -> u32 {
    let sweep = sweep.abs();
    if sweep == 0.0 {
        return 1;
    }
    let cos = 1.0 - DEVIATION / (length / sweep);
    // Even a tiny circle is drawn as one.
    let step = cos.clamp(0.5, 1.0).acos() * 2.0;
    (sweep / step).ceil().clamp(1.0, 10_000.0) as u32
}

/// Finds where outer walls close.
// Orca: GCodeProcessor.cpp::GCodeProcessor::process_G1, SeamsDetector
#[derive(Default)]
struct Wall {
    /// Where the outer wall begins that is being printed.
    start: Option<[f32; 3]>,
}

impl Wall {
    /// Looks at a move that has not run yet, with `to` at its start. Returns where the wall before it has its seam.
    fn follow(&mut self, next: &PreviewMove) -> Option<[f32; 3]> {
        let prints = next.kind == PreviewKind::Extrude;
        match next.feature {
            Feature::OuterWall if prints => match &mut self.start {
                None => self.start = Some(next.to),
                // The start of a scarf seam rises. What counts is where it is at full height.
                Some(start) if next.to[2] > start[2] => *start = next.to,
                Some(_) => {}
            },
            // Parts of an outer wall may hang over.
            Feature::OverhangWall if prints => {}
            _ => return self.close(next.to),
        }
        None
    }

    fn close(&mut self, end: [f32; 3]) -> Option<[f32; 3]> {
        let start = self.start.take()?;
        let gap: f32 = start.iter().zip(end).map(|(a, b)| (a - b).powi(2)).sum();
        (gap < SEAM_GAP * SEAM_GAP).then(|| std::array::from_fn(|i| 0.5 * (start[i] + end[i])))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stream::at;
    use crate::{Line, LineFlags};

    fn show(layer: &Layer, times: &LayerTimes) -> Vec<(u16, PreviewMove)> {
        let mut moves = vec![];
        preview(layer, times, |state, m| moves.push((state.tool, m)));
        moves
    }

    fn extrude(x: f64, y: f64) -> Cmd {
        Cmd::Move { kind: MoveKind::Extrude, to: at(x, y), dz: 0, e: 0.1 }
    }

    fn wall() -> Cmd {
        Cmd::Line(Line { feature: Feature::OuterWall, width: 0.42, height: 0.2, flags: LineFlags::NONE })
    }

    #[test]
    fn walls_have_seams_where_they_close() {
        let mut layer = Layer::default();
        layer.push(Cmd::Move { kind: MoveKind::Travel, to: at(1.0, 1.0), dz: 20_000, e: 0.0 });
        layer.push(wall());
        layer.push(Cmd::Feedrate(3000.0));
        for (x, y) in [(9.0, 1.0), (9.0, 9.0), (1.0, 1.1)] {
            layer.push(extrude(x, y));
        }
        layer.push(Cmd::Filament { e: -0.8 });
        layer.push(Cmd::Tool(1));
        // An open wall has none.
        layer.push(extrude(5.0, 5.0));
        let moves = show(&layer, &LayerTimes::default());
        use PreviewKind::*;
        let kinds: Vec<_> = moves.iter().map(|m| m.1.kind).collect();
        assert_eq!(kinds, [Travel, Extrude, Extrude, Extrude, Seam, Retract, ToolChange, Extrude]);
        let seam = moves[4].1;
        assert_eq!((seam.to, seam.width, seam.speed), ([1.0, 1.05, 0.2], 0.42, 50.0));
        assert_eq!((moves[5].0, moves[6].0), (0, 1));
    }

    #[test]
    fn arcs_become_chords() {
        let mut layer = Layer::default();
        layer.push(wall());
        layer.push(Cmd::Arc { center: at(10.0, 0.0), ccw: true });
        layer.push(extrude(20.0, 0.0));
        let times = LayerTimes { normal: vec![0.0, 0.0, 6.0], silent: vec![] };
        let moves = show(&layer, &times);
        assert!((20..60).contains(&moves.len()), "{}", moves.len());
        assert!(moves.iter().all(|m| m.1.op == 2));
        assert!((moves.iter().map(|m| m.1.seconds).sum::<f32>() - 6.0).abs() < 1e-4);
        for (_, m) in &moves {
            let radius = (m.to[0] - 10.0).hypot(m.to[1]);
            assert!((radius - 10.0).abs() < 1e-4);
        }
        assert_eq!(moves.last().expect("some").1.to, [20.0, 0.0, 0.0]);
    }
}
