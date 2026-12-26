use rayon::prelude::*;
use rslicer_config::enums::OverhangThreshold;
use rslicer_config::{PrintConfig, print};

use super::{Rewriter, Stage};
use crate::{Cmd, Fan, Feature, Layer, LineFlags, Mark, MoveKind, Op, Section};

/// Speeds this close count as equal, in mm/s.
const EPSILON: f64 = 1e-4;

/// The settings that this stage reads.
#[derive(Clone, Debug, Default)]
struct Config {
    cooling: print::Cooling,
    fan: print::Fan,
    auxiliary_fan: Option<print::AuxiliaryFan>,
}

impl From<&PrintConfig> for Config {
    fn from(config: &PrintConfig) -> Self {
        Self {
            cooling: config.cooling.clone(),
            fan: config.fan.clone(),
            auxiliary_fan: config.capabilities.auxiliary_fan.then(|| config.auxiliary_fan.clone()),
        }
    }
}

/// Gives each layer time to cool: slows down lines of layers that would take too little time, and sets the fans.
// Orca: GCode/CoolingBuffer.cpp
pub struct Cooling {
    config: Config,
    /// Layers that are cooled together with the next ones.
    held: Vec<Layer>,
    fans: Fans,
    speed: f32,
}

impl Cooling {
    pub fn new(config: &PrintConfig) -> Self {
        Self { config: config.into(), held: vec![], fans: Fans::default(), speed: 0.0 }
    }
}

impl Stage for Cooling {
    fn run(&mut self, layers: Vec<Layer>, last: bool) -> Vec<Layer> {
        // Groups of layers that count as one.
        let mut groups: Vec<Vec<Layer>> = vec![];
        for layer in layers {
            let joins_next = layer.joins_next && layer.section == Section::Layer;
            self.held.push(layer);
            if !joins_next {
                groups.push(std::mem::take(&mut self.held));
            }
        }
        if last && !self.held.is_empty() {
            groups.push(std::mem::take(&mut self.held));
        }
        let slowed: Vec<Slowed> =
            groups.par_iter().map(|group| slow_down(&self.config.cooling, group)).collect();
        let mut done = vec![];
        for (mut group, slowed) in groups.into_iter().zip(slowed) {
            let mut lines = &slowed.lines[..];
            let below = group.last().map_or(0, |l| l.below);
            for (i, layer) in group.iter_mut().enumerate() {
                if layer.section == Section::Layer {
                    if i == 0 {
                        self.fans.set_levels(&self.config, layer.start.tool, below, slowed.time);
                    }
                    let own = lines.partition_point(|line| line.layer == i);
                    self.rewrite(layer, &lines[..own], below, slowed.time);
                    lines = &lines[own..];
                } else {
                    self.fans.follow(layer);
                    self.speed = layer.end().feedrate;
                }
            }
            done.append(&mut group);
        }
        done
    }
}

impl Cooling {
    /// Writes a layer with its new speeds, and commands for the fans.
    // Orca: CoolingBuffer.cpp::CoolingBuffer::apply_layer_cooldown
    fn rewrite(&mut self, layer: &mut Layer, lines: &[Line], below: u32, time: f64) {
        let mut out = Rewriter::new(layer, self.speed);
        let mut lines = lines.iter().peekable();
        let mut tool = layer.start.tool;
        let mut feature = layer.start.line;
        let mut is_over = false;
        self.fans.write_levels(&mut out);
        let prints = |op: &Op| matches!(op.cmd(), Cmd::Move { kind: MoveKind::Extrude, .. });
        for step in layer.steps() {
            let cmd = step.op.cmd();
            if let Cmd::Tool(t) = cmd {
                tool = t;
                self.fans.set_levels(&self.config, tool, below, time);
            }
            if step.is_effect {
                out.copy_effect(step.op);
                continue;
            }
            // After a tool change that a template made, this waits for the end of the text.
            match cmd {
                Cmd::Mark(Mark::ResumeFan) => {
                    // Between two objects nothing is left to cool, and the next layer sets its own speeds.
                    if !layer.ops[step.index..].iter().any(prints) {
                        self.fans.forget();
                        is_over = true;
                    } else {
                        self.fans.resume(&mut out);
                    }
                    continue;
                }
                _ if is_over => {}
                Cmd::Tool(_) => {}
                _ => self.fans.write_levels(&mut out),
            }
            match cmd {
                Cmd::Line(line) => feature = line,
                Cmd::Move { kind: MoveKind::Extrude, .. } => {
                    let speed = self.fans.speed_for(&self.config, tool, feature);
                    self.fans.write(&mut out, speed);
                    while lines.next_if(|line| line.end <= step.index).is_some() {}
                    let line = lines.peek().filter(|line| line.start <= step.index);
                    out.copy(step.op, line.map(|line| line.new_speed));
                    continue;
                }
                _ => {}
            }
            out.copy(step.op, None);
        }
        if !is_over {
            self.fans.write_levels(&mut out);
        }
        let (ops, speed) = out.finish();
        layer.ops = ops;
        self.speed = speed;
    }
}

/// Fan speeds in percent, for the lines of one filament in one layer.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Levels {
    base: f64,
    overhang: Option<f64>,
    internal_bridge: Option<f64>,
    support_interface: Option<f64>,
    ironing: Option<f64>,
}

impl Levels {
    /// `below` counts the layers below, and `time` is that of the layer in seconds.
    fn new(config: &Config, tool: u16, below: u32, time: f64) -> Self {
        let i = usize::from(tool);
        let fan = &config.fan;
        let given = |percent: i32| (percent >= 0).then_some(f64::from(percent));
        let layer = i32::try_from(below).unwrap_or(i32::MAX);
        let off = fan.off_first_layers.at(i);
        let first = given(fan.first_layer_speed.at(i)).filter(|_| off <= 0);
        if layer == 0
            && let Some(base) = first
        {
            return Self { base, ..Self::default() };
        }
        if layer < off {
            return Self::default();
        }

        let (min, max) = (fan.min_speed.at(i), fan.max_speed.at(i));
        let (short, long) = (config.cooling.min_layer_time.at(i), fan.max_layer_time.at(i));
        let mut base = if time < short {
            max
        } else if time < long {
            let t = (time - short) / (long - short);
            // Exact if both are the same, so that rounding down keeps that speed.
            (max + t * (min - max)).floor()
        } else if fan.always_on.at(i) {
            min
        } else {
            0.0
        };
        let mut overhang = f64::from(fan.overhang.speed.at(i));
        // Up to a layer, the fan speeds rise.
        let full = fan.full_speed_layer.at(i);
        if layer + 1 < full {
            let rise = |speed: f64| {
                let speed = match first {
                    Some(from) => from + f64::from(layer) / f64::from(full - 1) * (speed - from),
                    None => speed * f64::from(layer + 1 - off) / f64::from(full - off),
                };
                (speed + 0.5).floor().clamp(0.0, 255.0)
            };
            base = rise(base);
            overhang = rise(overhang);
        }
        let overhang = (overhang > base).then_some(overhang);
        Self {
            base,
            overhang,
            internal_bridge: given(fan.internal_bridge_speed.at(i)).or(overhang),
            support_interface: given(fan.support_interface_speed.at(i)),
            ironing: given(fan.ironing_speed.at(i)),
        }
    }
}

/// What the fans do, as far as this stage has set them.
#[derive(Default)]
struct Fans {
    levels: Levels,
    part: Option<f64>,
    auxiliary: Option<f64>,
    new_auxiliary: Option<f64>,
    /// `levels` are new.
    changed: bool,
}

impl Fans {
    fn set_levels(&mut self, config: &Config, tool: u16, below: u32, time: f64) {
        self.levels = Levels::new(config, tool, below, time);
        self.changed = true;
        let i = usize::from(tool);
        let is_off = i64::from(below) < i64::from(config.fan.off_first_layers.at(i));
        let speed = |fan: &print::AuxiliaryFan| if is_off { 0.0 } else { f64::from(fan.speed.at(i)) };
        self.new_auxiliary = config.auxiliary_fan.as_ref().map(speed);
    }

    /// Follows custom G-code before and after the layers.
    fn follow(&mut self, layer: &Layer) {
        for step in layer.steps() {
            match step.op.cmd() {
                Cmd::Fan(Fan::Part, _) => self.part = None,
                Cmd::Fan(Fan::Auxiliary, _) => self.auxiliary = None,
                _ => {}
            }
        }
    }

    /// Sets the speeds that a layer or tool begins with.
    fn write_levels(&mut self, out: &mut Rewriter) {
        if std::mem::take(&mut self.changed) {
            self.write(out, self.levels.base);
            if self.new_auxiliary != self.auxiliary
                && let Some(speed) = self.new_auxiliary
            {
                out.ops.push(Cmd::Fan(Fan::Auxiliary, speed as f32).into());
            }
            self.auxiliary = self.new_auxiliary;
        }
    }

    fn write(&mut self, out: &mut Rewriter, speed: f64) {
        if self.part != Some(speed) {
            self.part = Some(speed);
            out.ops.push(Cmd::Fan(Fan::Part, speed as f32).into());
        }
    }

    /// The speeds are to be set again, even if they should be set already.
    fn forget(&mut self) {
        self.changed = true;
        (self.part, self.auxiliary) = (None, None);
    }

    /// Sets the speeds even if they should be set already.
    fn resume(&mut self, out: &mut Rewriter) {
        self.forget();
        self.write_levels(out);
    }

    fn speed_for(&self, config: &Config, tool: u16, line: crate::Line) -> f64 {
        let i = usize::from(tool);
        let levels = &self.levels;
        if line.flags.has(LineFlags::BELT_BAND) {
            return 0.0;
        }
        let bridges = config.fan.overhang.enabled.at(i);
        let hangs_over = match line.feature {
            Feature::Bridge | Feature::OverhangWall => true,
            Feature::OuterWall if config.fan.overhang.threshold.at(i) == OverhangThreshold::P0 => true,
            _ => line.flags.has(LineFlags::OVERHANG_FAN),
        };
        let special = match line.feature {
            _ if hangs_over && bridges && levels.overhang.is_some() => levels.overhang,
            Feature::InternalBridge if bridges => levels.internal_bridge,
            Feature::SupportInterface => levels.support_interface,
            Feature::Ironing => levels.ironing,
            _ => None,
        };
        special.unwrap_or(levels.base)
    }
}

/// Extruding moves in a row that share a speed.
#[derive(Clone, Copy, Debug)]
struct Line {
    layer: usize,
    /// Ops from the first to behind the last move.
    start: usize,
    end: usize,
    filament: usize,
    /// mm
    length: f64,
    /// mm/s
    speed: f64,
    /// mm/min
    new_speed: f32,
}

impl Line {
    fn time(&self) -> f64 {
        self.length / self.speed
    }
}

/// A group of layers after slowing down.
struct Slowed {
    /// Lines that may be slowed down, in order.
    lines: Vec<Line>,
    /// Seconds for all layers of the group.
    time: f64,
}

/// What a filament prints in a group of layers.
#[derive(Clone, Default)]
struct Part {
    /// Seconds that cannot be changed.
    fixed: f64,
    /// Lines that can be slowed down.
    lines: Vec<usize>,
    /// Seconds that they take.
    time: f64,
}

// Orca: CoolingBuffer.cpp::CoolingBuffer::parse_layer_gcode, CoolingBuffer::calculate_layer_slowdown
fn slow_down(config: &print::Cooling, layers: &[Layer]) -> Slowed {
    let mut parts: Vec<Part> = vec![];
    let mut lines: Vec<Line> = vec![];
    // Nothing before the first line counts, as the last layer cools meanwhile, too.
    let mut has_begun = false;
    for (number, layer) in layers.iter().enumerate() {
        if layer.section != Section::Layer {
            continue;
        }
        let mut state = layer.start.clone();
        let mut open = false;
        for step in layer.steps() {
            let filament = usize::from(state.tool);
            if parts.len() <= filament {
                parts.resize(filament + 1, Part::default());
            }
            let part = &mut parts[filament];
            let speed = f64::from(state.feedrate) / 60.0;
            match step.op.cmd() {
                Cmd::Move { kind, to, dz, .. } => {
                    let feature = state.line.feature;
                    let prints = kind == MoveKind::Extrude
                        && !step.is_effect
                        && !matches!(feature, Feature::PrimeTower | Feature::Custom);
                    has_begun |= prints;
                    let length = state.span(to, dz).length();
                    if !has_begun || length == 0.0 || speed <= 0.0 {
                        // Takes no time that counts.
                    } else if !prints
                        || (feature == Feature::OuterWall && config.keep_outer_wall_speed.at(filament))
                    {
                        open = false;
                        part.fixed += length / speed;
                    } else {
                        match lines.last_mut().filter(|_| open) {
                            Some(line) => {
                                line.end = step.index + 1;
                                line.length += length;
                            }
                            None => lines.push(Line {
                                layer: number,
                                start: step.index,
                                end: step.index + 1,
                                filament,
                                length,
                                speed,
                                new_speed: state.feedrate,
                            }),
                        }
                        open = true;
                    }
                }
                Cmd::Filament { e } => {
                    open = false;
                    if has_begun && speed > 0.0 {
                        part.fixed += f64::from(e.abs()) / speed;
                    }
                }
                // Printers skip waits of custom G-code that they do not need, such as for the pictures of a time-lapse.
                Cmd::Dwell(seconds) if has_begun && !step.is_effect => part.fixed += f64::from(seconds),
                // Lines go on around the center of an arc, and through settings that do not matter here.
                Cmd::Arc { .. } | Cmd::PressureAdvance(_) | Cmd::Limit(..) => {}
                _ => open = false,
            }
            state.apply(step.op);
        }
    }

    // What cooling does not touch.
    let mut fixed = 0.0;
    let mut slow: Vec<usize> = vec![];
    for (i, line) in lines.iter().enumerate() {
        let (part, min) = (&mut parts[line.filament], config.min_speed.at(line.filament));
        if config.slow_down.at(line.filament) && line.speed > min {
            part.lines.push(i);
            part.time += line.time();
        } else {
            part.fixed += line.time();
        }
    }
    for (filament, part) in parts.iter().enumerate() {
        fixed += part.fixed;
        if !part.lines.is_empty() {
            slow.push(filament);
        }
    }
    slow.sort_by(|&a, &b| config.min_layer_time.at(a).total_cmp(&config.min_layer_time.at(b)));
    // A filament that needs more time slows down along with those that need less.
    for i in 0..slow.len() {
        let rest = &slow[i..];
        let total = fixed + rest.iter().map(|&f| parts[f].time).sum::<f64>();
        let goal = config.min_layer_time.at(slow[i]) * 1.001;
        if total <= goal {
            let mut group: Vec<(usize, f64)> = rest
                .iter()
                .flat_map(|&f| parts[f].lines.iter().map(move |&l| (l, config.min_speed.at(f))))
                .collect();
            stretch(&mut lines, &mut group, goal - total);
            for &f in rest {
                parts[f].time = parts[f].lines.iter().map(|&l| lines[l].time()).sum();
            }
        }
        fixed += parts[slow[i]].time;
    }
    for line in &mut lines {
        if (line.speed - f64::from(line.new_speed) / 60.0).abs() > 1e-9 {
            line.new_speed = (60.0 * line.speed + 0.5).floor() as f32;
        }
    }
    Slowed { lines, time: fixed }
}

/// Slows lines down until they take `seconds` longer, or are as slow as they may be. The fastest lines slow down first,
/// to a common speed.
///
/// `group` has the lines with their lowest speeds.
// Orca: CoolingBuffer.cpp::extruder_range_slow_down_non_proportional
fn stretch(lines: &mut [Line], group: &mut Vec<(usize, f64)>, seconds: f64) {
    // Without a lowest speed, all lines keep their proportions.
    if group.iter().any(|g| g.1 <= 0.0) {
        group.retain(|g| g.1 <= 0.0);
        let time: f64 = group.iter().map(|&(l, _)| lines[l].time()).sum();
        for &(l, _) in &*group {
            lines[l].speed *= time / (time + seconds);
        }
        return;
    }
    // Between two of these speeds, the same lines slow down.
    let mut levels: Vec<f64> = group.iter().flat_map(|&(l, min)| [lines[l].speed, min]).collect();
    levels.sort_by(|a, b| b.total_cmp(a));
    levels.dedup_by(|a, b| (*a - *b).abs() < EPSILON);
    let mut limit = *levels.last().unwrap_or(&0.0);
    // Added time if no line is faster than `level`: the length of the lines that this slows down, and other time.
    let added = |level: f64| {
        let (mut length, mut time) = (0.0, 0.0);
        for &(l, min) in &*group {
            let line = &lines[l];
            if line.speed > level.max(min) {
                if min >= level {
                    time += line.length / min;
                } else {
                    length += line.length;
                }
                time -= line.time();
            }
        }
        (length, time)
    };
    // Lower levels add more time.
    let enough = levels.partition_point(|&level| {
        let (length, time) = added(level);
        length / level + time < seconds
    });
    if enough < levels.len() && enough > 0 {
        // Just above the level that adds enough, the same lines are slowed down.
        let above = levels[enough - 1];
        let inside = 0.5 * (above + levels[enough]);
        let (length, time) = added(inside);
        limit = (length / (seconds - time)).clamp(levels[enough], above);
    } else if enough == 0 {
        limit = levels.first().copied().unwrap_or(limit);
    }
    for &(l, min) in &*group {
        let line = &mut lines[l];
        line.speed = line.speed.min(limit.max(min));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stream::at;
    use crate::{Dialect, Interpreter, Line as Style, State};
    use rslicer_config::List;

    /// Lines of 100 mm with their feature, tool and speed in mm/s.
    fn layer(index: u32, lines: &[(Feature, u16, f32)]) -> Layer {
        let mut layer = Layer::new(Section::Layer, index, 0.2, 0.2, State::default());
        let mut tool = 0;
        for (i, &(feature, t, speed)) in lines.iter().enumerate() {
            let y = i as f64;
            if t != tool {
                layer.push(Cmd::Tool(t));
                tool = t;
            }
            layer.push(Cmd::Feedrate(60_000.0));
            layer.push(Cmd::Move { kind: MoveKind::Travel, to: at(0.0, y), dz: 0, e: 0.0 });
            layer.push(Cmd::Line(Style { feature, ..Style::default() }));
            layer.push(Cmd::Feedrate(speed * 60.0));
            layer.push(Cmd::Move { kind: MoveKind::Extrude, to: at(100.0, y), dz: 0, e: 3.0 });
        }
        layer
    }

    fn config() -> PrintConfig {
        let mut config = PrintConfig::default();
        let (cooling, fan) = (&mut config.cooling, &mut config.fan);
        cooling.slow_down = List::from(vec![true]);
        cooling.keep_outer_wall_speed = List::from(vec![false]);
        cooling.min_layer_time = List::from(vec![10.0]);
        fan.max_layer_time = List::from(vec![20.0]);
        cooling.min_speed = List::from(vec![10.0]);
        fan.min_speed = List::from(vec![20.0]);
        fan.max_speed = List::from(vec![100.0]);
        fan.off_first_layers = List::from(vec![1]);
        fan.full_speed_layer = List::from(vec![0]);
        fan.always_on = List::from(vec![true]);
        fan.overhang.enabled = List::from(vec![true]);
        fan.overhang.speed = List::from(vec![90]);
        config
    }

    /// Speeds in mm/s and part fan at each printed line.
    fn cooled(config: &PrintConfig, layers: Vec<Layer>) -> Vec<Vec<(f32, f32)>> {
        let mut pipeline = super::super::Pipeline::with_stages(vec![Box::new(Cooling::new(config))]);
        let mut done = pipeline.push(layers);
        done.extend(pipeline.finish());
        done.iter()
            .map(|layer| {
                let mut lines = vec![];
                layer.walk(|state, cmd| {
                    if let Cmd::Move { kind: MoveKind::Extrude, .. } = cmd {
                        lines.push((state.feedrate / 60.0, state.fans[0]));
                    }
                });
                lines
            })
            .collect()
    }

    fn speeds(config: &PrintConfig, lines: &[(Feature, u16, f32)]) -> Vec<f32> {
        cooled(config, vec![layer(5, lines)])[0].iter().map(|l| l.0).collect()
    }

    const WALL: Feature = Feature::InnerWall;

    #[test]
    fn slows_the_fastest_lines_first() {
        // 1 s + 5 s, and the travel between them. The fast line gets the rest of the 10 s.
        let after = speeds(&config(), &[(WALL, 0, 100.0), (WALL, 0, 20.0)]);
        assert!((after[0] - 100.0 / 4.91).abs() < 0.01 && after[1] == 20.0, "{after:?}");
        let after = speeds(&config(), &[(WALL, 0, 100.0), (WALL, 0, 50.0)]);
        assert!(after[0] == after[1] && (after[0] - 200.0 / 9.91).abs() < 0.01, "{after:?}");
    }

    #[test]
    fn waits_of_custom_gcode_do_not_cool() {
        let lines = [(WALL, 0, 100.0), (WALL, 0, 100.0)];
        let mut waiting = layer(5, &lines);
        let mut interpreter = Interpreter::new(Dialect::new(&config()));
        interpreter.custom(&mut waiting, "M622 J1\nM400 P3000\nM623");
        assert!(waiting.ops.iter().any(|op| op.cmd() == Cmd::Dwell(3.0)));
        assert_eq!(
            cooled(&config(), vec![waiting])[0].iter().map(|l| l.0).collect::<Vec<_>>(),
            speeds(&config(), &lines)
        );
    }

    #[test]
    fn stops_at_the_lowest_speed() {
        assert_eq!(speeds(&config(), &[(WALL, 0, 100.0)]), [10.0]);
        let mut slowest = config();
        slowest.cooling.min_speed = List::from(vec![15.0]);
        // The slow line takes 8.33 s, and the travel to it 0.1 s.
        let after = speeds(&slowest, &[(WALL, 0, 100.0), (WALL, 0, 12.0)]);
        assert!((after[0] - 63.4).abs() < 0.1 && after[1] == 12.0, "{after:?}");
        assert_eq!(speeds(&slowest, &[(WALL, 0, 12.0)]), [12.0]);
    }

    #[test]
    fn keeps_proportions_without_a_lowest_speed() {
        let mut config = config();
        config.cooling.min_speed = List::from(vec![0.0]);
        let after = speeds(&config, &[(WALL, 0, 100.0), (WALL, 0, 50.0)]);
        assert!((after[0] / after[1] - 2.0).abs() < 0.01 && after[0] < 40.0, "{after:?}");
    }

    #[test]
    fn spares_what_should_not_slow_down() {
        let mut config = config();
        config.cooling.keep_outer_wall_speed = List::from(vec![true]);
        let lines = [(Feature::OuterWall, 0, 100.0), (WALL, 0, 100.0)];
        let after = speeds(&config, &lines);
        assert!(after[0] == 100.0 && after[1] < 15.0, "{after:?}");
        config.cooling.slow_down = List::from(vec![false]);
        assert_eq!(speeds(&config, &lines), [100.0, 100.0]);
        assert_eq!(speeds(&config, &[(Feature::PrimeTower, 0, 100.0)]), [100.0]);
    }

    #[test]
    fn filaments_have_their_own_times() {
        let mut config = config();
        config.cooling.min_layer_time = List::from(vec![3.0, 10.0]);
        // The first filament needs 3 s for the layer, which it gets. The second slows down alone for its 10 s.
        let after = speeds(&config, &[(WALL, 0, 50.0), (WALL, 1, 50.0)]);
        assert!(after[0] == 50.0 && after[1] < 15.0, "{after:?}");
    }

    #[test]
    fn layers_join() {
        let mut support = layer(5, &[(Feature::Support, 0, 19.0)]);
        support.joins_next = true;
        let after = cooled(&config(), vec![support, layer(6, &[(WALL, 0, 19.0)])]);
        assert_eq!([after[0][0].0, after[1][0].0], [19.0, 19.0]);
    }

    #[test]
    fn fan_follows_layer_time_and_feature() {
        let config = config();
        let fan = |index, lines: &[(Feature, u16, f32)]| -> Vec<f32> {
            cooled(&config, vec![layer(index, lines)])[0].iter().map(|l| l.1).collect()
        };
        assert_eq!(fan(0, &[(WALL, 0, 100.0), (Feature::Bridge, 0, 100.0)]), [0.0, 0.0]);
        // 30 s
        let slow = (WALL, 0, 10.0);
        assert_eq!(fan(5, &[slow, slow, slow]), [20.0; 3]);
        // 12.5 s
        assert_eq!(fan(5, &[(WALL, 0, 8.0)])[0], 80.0);
        assert_eq!(fan(5, &[slow, slow, (Feature::Bridge, 0, 10.0), slow]), [20.0, 20.0, 90.0, 20.0]);
    }

    #[test]
    fn fan_rises_over_layers() {
        let mut config = config();
        config.fan.full_speed_layer = List::from(vec![5]);
        let fans = |config: &PrintConfig| -> Vec<f32> {
            let layers = (0..6).map(|i| layer(i, &[(WALL, 0, 100.0)])).collect();
            cooled(config, layers).iter().map(|l| l[0].1).collect()
        };
        assert_eq!(fans(&config), [0.0, 25.0, 50.0, 75.0, 100.0, 100.0]);
        config.fan.off_first_layers = List::from(vec![0]);
        config.fan.first_layer_speed = List::from(vec![60]);
        assert_eq!(fans(&config), [60.0, 70.0, 80.0, 90.0, 100.0, 100.0]);
    }

    #[test]
    fn fans_resume_only_where_more_is_printed() {
        let mut config = config();
        config.fan.min_speed = List::from(vec![100.0]);
        config.capabilities.auxiliary_fan = true;
        config.auxiliary_fan.speed = List::from(vec![70]);
        // How often fans are set in a layer with these ops at its end, and in the next one.
        let fans = |ops: &[Cmd]| -> Vec<usize> {
            let mut changed = layer(5, &[(WALL, 0, 100.0)]);
            ops.iter().for_each(|&op| changed.push(op));
            let mut pipeline = super::super::Pipeline::with_stages(vec![Box::new(Cooling::new(&config))]);
            let mut done = pipeline.push(vec![changed, layer(6, &[(WALL, 0, 100.0)])]);
            done.extend(pipeline.finish());
            let is_fan = |op: &&Op| matches!(op.cmd(), Cmd::Fan(..));
            done.iter().map(|l| l.ops.iter().filter(is_fan).count()).collect()
        };
        let line = Cmd::Move { kind: MoveKind::Extrude, to: at(0.0, 0.0), dz: 0, e: 3.0 };
        let resume = Cmd::Mark(Mark::ResumeFan);
        assert_eq!(fans(&[]), [2, 0]);
        assert_eq!(fans(&[resume, line]), [4, 0]);
        assert_eq!(fans(&[resume, Cmd::Tool(0)]), [2, 2]);
    }

    #[test]
    fn a_constant_fan_speed_is_kept() {
        let mut config = config();
        config.fan.min_speed = List::from(vec![100.0]);
        config.fan.max_speed = List::from(vec![100.0]);
        for time in 0..1000 {
            let levels = Levels::new(&(&config).into(), 0, 9, 4.0 + 0.0137 * f64::from(time));
            assert_eq!(levels.base, 100.0, "{time}");
        }
    }
}
