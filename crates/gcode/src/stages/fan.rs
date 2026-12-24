use std::collections::VecDeque;

use rslicer_config::PrintConfig;

use super::Stage;
use crate::{Cmd, Fan, Feature, Layer, MoveKind, Op, Section, Span};

const FULL: f32 = 100.0;
/// Without a lead, only larger rises in percent get a kick.
const MIN_KICK: f32 = 10.0;

/// Switches the part cooling fan ahead of time, because it takes a while to speed up, and gives it a kick at full speed
/// to overcome its inertia. Moves are split where that is needed.
///
/// Within each layer, only: what the fan does at the start of a layer is not known while the last one is printed.
// Orca: GCode/FanMover.cpp
pub struct FanLead {
    /// Seconds.
    lead: f64,
    only_overhangs: bool,
    /// Seconds at full speed for a rise by 100 %.
    kick: f64,
    /// Speeds in percent: the last one written, and the last one read.
    written: f32,
    read: f32,
    /// The end of the running kick: seconds from the last op read, and the speed to set then.
    kicking: Option<(f64, f32)>,
}

/// Something that is not written yet, because the fan may have to change before.
#[derive(Clone, Copy)]
struct Item {
    what: What,
    seconds: f64,
}

#[derive(Clone, Copy)]
enum What {
    /// Ops of the layer that stay together.
    Ops { first: u32, count: u32 },
    /// A move that may be split.
    Move { kind: MoveKind, span: Span, e: f32 },
    /// `speed` is written, and `aim` is the speed that is meant to be reached.
    Fan { speed: f32, aim: f32, is_kick: bool },
}

/// The layer while it is processed.
struct Queue<'a> {
    source: &'a [Op],
    items: VecDeque<Item>,
    seconds: f64,
    out: Vec<Op>,
}

impl Queue<'_> {
    fn push(&mut self, what: What, seconds: f64) {
        self.items.push_back(Item { what, seconds });
        self.seconds += seconds;
    }

    fn pop(&mut self) -> Option<Item> {
        let item = self.items.pop_front()?;
        self.seconds = if self.items.is_empty() { 0.0 } else { self.seconds - item.seconds };
        Some(item)
    }

    /// Inserts a fan command `seconds` after the start of an item, unless its end or start is close.
    fn insert(&mut self, at: usize, seconds: f64, fan: What) {
        let item = self.items[at];
        let share = if item.seconds > 0.0 { seconds / item.seconds } else { 0.0 };
        let fan = Item { what: fan, seconds: 0.0 };
        if share > 0.9 {
            self.items.insert(at + 1, fan);
        } else if share >= 0.1
            && let What::Move { kind, span, e } = item.what
            && let Some([a, b]) = split(span, share)
        {
            let parts = [(a, share), (b, 1.0 - share)].map(|(span, share)| Item {
                what: What::Move { kind, span, e: (f64::from(e) * share) as f32 },
                seconds: item.seconds * share,
            });
            self.items[at] = parts[0];
            self.items.insert(at + 1, fan);
            self.items.insert(at + 2, parts[1]);
        } else {
            self.items.insert(at, fan);
        }
    }

    /// Position after `seconds` from the front: the item, and the time within.
    fn find(&self, seconds: f64) -> Option<(usize, f64)> {
        let mut rest = seconds;
        for (i, item) in self.items.iter().enumerate() {
            if rest < item.seconds {
                return Some((i, rest));
            }
            rest -= item.seconds;
        }
        None
    }

    /// Drops fan commands below a speed that begin within some time from the front.
    fn drop_below(&mut self, limit: f32, seconds: f64) {
        let mut time = 0.0;
        self.items.retain(|item| {
            let inside = time < seconds;
            time += item.seconds;
            !(inside && matches!(item.what, What::Fan { aim, .. } if aim < limit))
        });
    }

    fn write(&mut self, item: Item, written: &mut f32) {
        match item.what {
            What::Ops { first, count } => {
                self.out.extend_from_slice(&self.source[first as usize..(first + count) as usize]);
            }
            What::Move { kind, span, e } => {
                if let Some(arc) = &span.arc {
                    self.out.push(Cmd::Arc { center: arc.center, ccw: arc.is_ccw() }.into());
                }
                self.out.push(Cmd::Move { kind, to: span.to, dz: span.dz, e }.into());
            }
            What::Fan { speed, aim, is_kick } => {
                if aim != *written || is_kick {
                    // The fan runs faster by now, so it needs no kick.
                    let speed = if is_kick && aim < *written { aim } else { speed };
                    self.out.push(Cmd::Fan(Fan::Part, speed).into());
                    *written = aim;
                }
            }
        }
    }
}

fn split(span: Span, share: f64) -> Option<[Span; 2]> {
    let (to, dz) = span.at(share);
    let parts = span.arc.map(|mut arc| {
        let mut rest = arc;
        (arc.end, arc.sweep) = (to, arc.sweep * share);
        (rest.start, rest.sweep) = (to, rest.sweep * (1.0 - share));
        [arc, rest]
    });
    // Parts with equal ends would be read as full circles.
    if span.arc.is_some() && (to == span.from || to == span.to) {
        return None;
    }
    Some([
        Span { from: span.from, to, dz, arc: parts.map(|p| p[0]) },
        Span { from: to, to: span.to, dz: span.dz - dz, arc: parts.map(|p| p[1]) },
    ])
}

impl FanLead {
    /// `None` if the settings do not ask for it.
    pub fn new(config: &PrintConfig) -> Option<Self> {
        let cooling = &config.cooling;
        let (lead, kick) = (cooling.fan_speedup_time.abs(), cooling.fan_kickstart.max(0.0));
        (lead > 0.0 || kick > 0.0).then_some(Self {
            lead,
            only_overhangs: cooling.fan_speedup_overhangs,
            kick,
            written: 0.0,
            read: 0.0,
            kicking: None,
        })
    }

    fn layer(&mut self, layer: &mut Layer) {
        let source = std::mem::take(&mut layer.ops);
        layer.ops.clone_from(&source);
        let mut queue = Queue {
            source: &source,
            items: VecDeque::new(),
            seconds: 0.0,
            out: Vec::with_capacity(source.len() + 16),
        };
        let mut state = layer.start.clone();
        let mut at = 0;
        while let Some(op) = source.get(at) {
            let cmd = op.cmd();
            let first = at as u32;
            let mut end = at + 1;
            match cmd {
                Cmd::Raw { effects, .. } => {
                    end = (end + effects as usize).min(source.len());
                    let mut fan = None;
                    let mut seconds = 0.0;
                    for &op in &source[at..end] {
                        match op.cmd() {
                            Cmd::Fan(Fan::Part, speed) => fan = Some(speed),
                            Cmd::Move { to, dz, .. } if state.feedrate > 0.0 => {
                                seconds += state.span(to, dz).length() / f64::from(state.feedrate) * 60.0;
                            }
                            _ => {}
                        }
                        state.apply(op);
                    }
                    queue.push(What::Ops { first, count: (end - at) as u32 }, seconds);
                    if let Some(speed) = fan {
                        // Nothing moves across commands that are not ours.
                        while let Some(item) = queue.pop() {
                            queue.write(item, &mut self.written);
                        }
                        self.kicking = None;
                        (self.written, self.read) = (speed, speed);
                    } else {
                        self.advance(&mut queue, seconds);
                    }
                    at = end;
                    continue;
                }
                Cmd::Fan(Fan::Part, speed) => self.switch(&mut queue, speed, state.line.feature),
                // Goes along with its move.
                Cmd::Arc { .. } => {}
                Cmd::Move { kind, to, dz, e } => {
                    let span = state.span(to, dz);
                    let seconds = if state.feedrate > 0.0 {
                        span.length() / f64::from(state.feedrate) * 60.0
                    } else {
                        0.0
                    };
                    queue.push(What::Move { kind, span, e }, seconds);
                    self.advance(&mut queue, seconds);
                }
                _ => {
                    queue.push(What::Ops { first, count: 1 }, 0.0);
                    self.advance(&mut queue, 0.0);
                }
            }
            state.apply(*op);
            at = end;
        }
        while let Some(item) = queue.pop() {
            queue.write(item, &mut self.written);
        }
        layer.ops = queue.out;
    }

    /// Time passes: ends the kick, and writes what is too old to be changed.
    fn advance(&mut self, queue: &mut Queue, seconds: f64) {
        if let Some((rest, speed)) = &mut self.kicking {
            if *rest < seconds {
                let what = What::Fan { speed: *speed, aim: *speed, is_kick: true };
                queue.insert(queue.items.len() - 1, *rest, what);
                self.kicking = None;
            } else {
                *rest -= seconds;
            }
        }
        while let Some(front) = queue.items.front()
            && queue.seconds - front.seconds >= self.lead
            && let Some(item) = queue.pop()
        {
            queue.write(item, &mut self.written);
        }
    }

    /// Changes the speed, from now on or from `lead` ago.
    fn switch(&mut self, queue: &mut Queue, speed: f32, feature: Feature) {
        self.kicking = None;
        let rises = speed > std::mem::replace(&mut self.read, speed);
        let target = What::Fan { speed, aim: speed, is_kick: false };
        if !rises {
            queue.push(target, 0.0);
            return;
        }
        if self.lead > 0.0 && (!self.only_overhangs || feature == Feature::OverhangWall) {
            // On the way up, the fan does not slow down any more.
            queue.drop_below(speed, f64::INFINITY);
            let early = queue.seconds - self.lead;
            if early > 0.0
                && let Some((item, time)) = queue.find(early)
            {
                queue.insert(item, time, target);
                while !matches!(queue.items.front(), None | Some(Item { what: What::Fan { .. }, .. }))
                    && let Some(item) = queue.pop()
                {
                    queue.write(item, &mut self.written);
                }
            } else {
                queue.items.push_front(Item { what: target, seconds: 0.0 });
            }
            queue.pop();
            let rise = speed - self.written;
            if self.kick > 0.0 && rise > 0.0 {
                let kick = self.kick * f64::from(rise) / 100.0;
                queue.drop_below(f32::INFINITY, kick);
                queue.out.push(Cmd::Fan(Fan::Part, FULL).into());
                let target = What::Fan { speed, aim: speed, is_kick: true };
                match queue.find(kick) {
                    Some((item, time)) => queue.insert(item, time, target),
                    None => self.kicking = Some((kick - queue.seconds, speed)),
                }
            } else {
                queue.out.push(Cmd::Fan(Fan::Part, speed).into());
            }
            self.written = speed;
        } else if self.kick > 0.0 && speed - self.written > MIN_KICK {
            let rise = f64::from(speed - self.written);
            queue.push(What::Fan { speed: FULL, aim: speed, is_kick: true }, 0.0);
            self.kicking = Some((self.kick * rise / 100.0, speed));
        } else {
            queue.push(target, 0.0);
        }
    }
}

impl Stage for FanLead {
    fn run(&mut self, mut layers: Vec<Layer>, _: bool) -> Vec<Layer> {
        for layer in &mut layers {
            if layer.section == Section::Layer {
                self.layer(layer);
            } else {
                self.written = layer.end().fans[Fan::Part as usize];
                self.read = self.written;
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

    fn stage(lead: f64, kick: f64, only_overhangs: bool) -> FanLead {
        let mut config = PrintConfig::default();
        config.cooling.fan_speedup_time = lead;
        config.cooling.fan_kickstart = kick;
        config.cooling.fan_speedup_overhangs = only_overhangs;
        FanLead::new(&config).unwrap()
    }

    enum Do {
        /// Seconds of printing.
        Print(f64),
        Fan(f32),
        Feature(Feature),
    }
    use Do::{Fan as Speed, Feature as Type, Print};

    fn layer(steps: &[Do]) -> Layer {
        let mut layer = Layer::new(Section::Layer, 1, 0.4, 0.2, State::default());
        layer.push(Cmd::Feedrate(600.0));
        let mut x = 0.0;
        for step in steps {
            layer.push(match *step {
                Print(seconds) => {
                    x += 10.0 * seconds;
                    Cmd::Move { kind: MoveKind::Extrude, to: at(x, 0.0), dz: 0, e: seconds as f32 }
                }
                Speed(speed) => Cmd::Fan(Fan::Part, speed),
                Type(feature) => Cmd::Line(Line { feature, ..Line::default() }),
            });
        }
        layer
    }

    /// When the fan changes, in seconds, and its new speed.
    fn fans(mut stage: FanLead, steps: &[Do]) -> Vec<(f64, f32)> {
        let layer = stage.run(vec![layer(steps)], true).remove(0);
        let mut time = 0.0;
        let mut found = vec![];
        let mut e = 0.0;
        layer.walk(|state, cmd| match cmd {
            Cmd::Move { to, e: part, .. } => {
                time += state.length_to(to) / 10.0;
                e += f64::from(part);
            }
            Cmd::Fan(_, speed) => found.push(((time * 1000.0).round() / 1000.0, speed)),
            _ => {}
        });
        assert!((time - e).abs() < 1e-4);
        found
    }

    #[test]
    fn rises_early_and_falls_on_time() {
        let steps = [Print(4.0), Speed(80.0), Print(3.0), Speed(20.0), Print(4.0)];
        assert_eq!(fans(stage(1.0, 0.0, false), &steps), [(3.0, 80.0), (7.0, 20.0)]);
        // There is no time before the start of the layer.
        assert_eq!(fans(stage(9.0, 0.0, false), &steps), [(0.0, 80.0), (7.0, 20.0)]);
    }

    #[test]
    fn skips_a_short_fall() {
        let steps = [Print(4.0), Speed(80.0), Print(3.0), Speed(20.0), Print(0.5), Speed(90.0), Print(4.0)];
        assert_eq!(fans(stage(1.0, 0.0, false), &steps), [(3.0, 80.0), (6.5, 90.0)]);
    }

    #[test]
    fn leads_only_overhangs_if_asked() {
        let steps =
            [Print(4.0), Speed(50.0), Print(3.0), Type(Feature::OverhangWall), Speed(80.0), Print(4.0)];
        assert_eq!(fans(stage(1.0, 0.0, true), &steps), [(4.0, 50.0), (6.0, 80.0)]);
    }

    #[test]
    fn kicks() {
        let steps = [Print(4.0), Speed(50.0), Print(3.0)];
        assert_eq!(fans(stage(0.0, 1.0, false), &steps), [(4.0, 100.0), (4.5, 50.0)]);
        assert_eq!(fans(stage(1.0, 1.0, false), &steps), [(3.0, 100.0), (3.5, 50.0)]);
        // The kick outlasts what has been printed so far.
        assert_eq!(fans(stage(1.0, 4.0, false), &steps), [(3.0, 100.0), (5.0, 50.0)]);
        // A small rise needs none.
        assert_eq!(fans(stage(0.0, 1.0, false), &[Print(1.0), Speed(8.0), Print(1.0)]), [(1.0, 8.0)]);
    }
}
