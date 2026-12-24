//! The stream as a preview shows it: straight moves and events, each with where, how wide and how fast.

use rayon::prelude::*;
use rslicer_geometry::{Arc, MM_PER_UNIT, Point};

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

/// Chords of one arc at most. A circle as large as any printer is still off by less than a tenth of a mm.
const ARC_CHORDS: usize = 256;

/// Chords of all arcs of a file together before they are shown more coarsely, and what each may have in any case. Large real
/// files have a few million; a short line in the file must not cost much more than a long one.
const FILE_CHORDS: usize = 8_000_000;
const ALWAYS: usize = 2;

/// In units. No printer can follow an arc of 10 m, so it is a straight line, or was made to lead far away.
const MAX_RADIUS: f64 = 10_000.0 / MM_PER_UNIT;

/// How finely the preview of a file shows its arcs, so that no file can ask for moves without limit.
#[derive(Clone, Copy, Debug)]
pub struct Detail {
    chords: u32,
}

impl Detail {
    /// Looks at all layers of a file.
    pub fn of(layers: &[Layer]) -> Self {
        Self::within(layers, FILE_CHORDS)
    }

    fn within(layers: &[Layer], limit: usize) -> Self {
        // How many arcs want each number of chords.
        let count = |mut wanted: Vec<usize>, layer: &Layer| {
            if layer.ops.iter().any(|op| matches!(op.cmd(), Cmd::Arc { .. })) {
                let mut state = layer.start.clone();
                for &op in &layer.ops {
                    if let Cmd::Move { to, .. } = op.cmd()
                        && let Some(arc) = state.arc_to(to)
                    {
                        wanted[chords(&arc) as usize] += 1;
                    }
                    state.apply(op);
                }
            }
            wanted
        };
        let none = || vec![0; ARC_CHORDS + 1];
        let add = |a: Vec<usize>, b: Vec<usize>| a.iter().zip(&b).map(|(a, b)| a + b).collect();
        let wanted = layers.par_iter().fold(none, count).reduce(none, add);
        let mut left: usize = wanted.iter().sum();
        let (mut total, mut cap) = (0, 0);
        // Another chord for all arcs that want one more.
        while cap < ARC_CHORDS && left > 0 && (cap < ALWAYS || total + left <= limit) {
            total += left;
            cap += 1;
            left -= wanted[cap];
        }
        Self { chords: if left == 0 { ARC_CHORDS } else { cap } as u32 }
    }
}

/// How close the ends of a wall are where it has a seam, in mm.
const SEAM_GAP: f32 = 0.25;

/// Calls `show` with each move of a layer and the state it runs in: tool, fans, temperature, acceleration and so on.
/// Layers do not depend on each other, so many can be converted at once.
///
/// `times` are the layer's own, or empty if unknown. `detail` is that of the whole file.
pub fn preview(layer: &Layer, times: &LayerTimes, detail: Detail, mut show: impl FnMut(&State, PreviewMove)) {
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
            let chords = span.arc.as_ref().map_or(1, |arc| chords(arc).min(detail.chords));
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

/// How many chords show an arc well.
fn chords(arc: &Arc) -> u32 {
    let sweep = arc.sweep.abs();
    let radius = arc.length() / sweep;
    // Also if it is not a number.
    if !(sweep > 0.0 && radius < MAX_RADIUS) {
        return 1;
    }
    let cos = 1.0 - DEVIATION / radius;
    // Even a tiny circle is drawn as one.
    let step = cos.clamp(0.5, 1.0).acos() * 2.0;
    (sweep / step).ceil().clamp(1.0, ARC_CHORDS as f64) as u32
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
        preview(layer, times, Detail::of(std::slice::from_ref(layer)), |state, m| {
            moves.push((state.tool, m))
        });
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

    /// Full circles are the shortest lines that make many moves.
    #[test]
    fn files_full_of_arcs_do_not_fill_the_memory() {
        let mut layer = Layer::default();
        let circle = |layer: &mut Layer, x: f64| {
            layer.push(Cmd::Arc { center: at(x, 0.0), ccw: true });
            layer.push(extrude(0.0, 0.0));
        };
        circle(&mut layer, 1e6);
        assert_eq!(show(&layer, &LayerTimes::default()).len(), 1);
        circle(&mut layer, 5000.0);
        assert_eq!(show(&layer, &LayerTimes::default()).len(), 1 + ARC_CHORDS);
        for _ in 0..998 {
            circle(&mut layer, 100.0);
        }
        let layers = [layer.clone(), layer];
        let count = |limit| {
            let (detail, mut count) = (Detail::within(&layers, limit), 0);
            layers.iter().for_each(|l| preview(l, &LayerTimes::default(), detail, |_, _| count += 1));
            count
        };
        assert!(count(usize::MAX) > 200_000);
        assert!((90_000..=100_000).contains(&count(100_000)));
        assert_eq!(count(0), ALWAYS * 1998 + 2);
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
