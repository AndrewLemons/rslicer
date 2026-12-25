use super::Stage;
use crate::stream::State;
use crate::{Cmd, Fan, Heater, Layer, Mark, MoveKind, Op};

/// Makes the print right even if the printer leaves out some of the objects.
///
/// Users can cancel an object during the print, and the firmware then ignores everything between the marks around it, or only
/// the moves, which depends on the firmware. What is said only there would be missing afterwards: a height, a speed, an
/// acceleration, a fan. So this follows what is certain whichever objects are left out, and states the rest again
/// before it is needed.
///
/// Extrusion needs nothing here: filament is pulled back equally far where an object begins and where it ends, and an absolute
/// coordinate starts over after each. The reference repeats only that and the height, at the start of a layer.
// Orca: GCode.cpp::GCode::change_layer (m_need_change_layer_lift_z), GCodeWriter.cpp::GCodeWriter::add_object_end_labels
pub struct Skips {
    now: Certain,
    /// What was certain where the current object began.
    before: Option<(Certain, State)>,
    /// The object that ended last and what was certain in it. If the same one goes on, it was not left out.
    last: Option<(u32, Certain)>,
    /// It is not an object, but something else for certain objects only.
    is_text: bool,
    /// Commands within the object without a place in the state, to be repeated behind it.
    once: Vec<Op>,
}

/// What the printer knows for sure. Its value is that of the stream's state.
#[derive(Clone, Copy, Debug)]
struct Certain {
    place: bool,
    height: bool,
    speed: bool,
    print_acceleration: bool,
    travel_acceleration: bool,
    jerk: bool,
    pressure_advance: bool,
    fans: [bool; 3],
    nozzle: bool,
    bed: bool,
}

const ALL: Certain = Certain {
    place: true,
    height: true,
    speed: true,
    print_acceleration: true,
    travel_acceleration: true,
    jerk: true,
    pressure_advance: true,
    fans: [true; 3],
    nozzle: true,
    bed: true,
};
const FANS: [Fan; 3] = [Fan::Part, Fan::Auxiliary, Fan::Exhaust];

impl Default for Skips {
    fn default() -> Self {
        Self { now: ALL, before: None, last: None, is_text: false, once: Vec::new() }
    }
}

impl Certain {
    fn or(self, other: Self) -> Self {
        Self {
            place: self.place || other.place,
            height: self.height || other.height,
            speed: self.speed || other.speed,
            print_acceleration: self.print_acceleration || other.print_acceleration,
            travel_acceleration: self.travel_acceleration || other.travel_acceleration,
            jerk: self.jerk || other.jerk,
            pressure_advance: self.pressure_advance || other.pressure_advance,
            fans: std::array::from_fn(|i| self.fans[i] || other.fans[i]),
            nozzle: self.nozzle || other.nozzle,
            bed: self.bed || other.bed,
        }
    }

    /// What is certain behind an object, which may have been left out.
    fn behind(self, state: &State, before: (Self, &State)) -> Self {
        let (then, old) = before;
        let fan = |i: usize| self.fans[i] && then.fans[i] && state.fans[i] == old.fans[i];
        Self {
            place: self.place && then.place && state.pos == old.pos,
            height: self.height && then.height && state.z == old.z,
            speed: self.speed && then.speed && state.feedrate == old.feedrate,
            print_acceleration: self.print_acceleration
                && then.print_acceleration
                && state.print_acceleration == old.print_acceleration,
            travel_acceleration: self.travel_acceleration
                && then.travel_acceleration
                && state.travel_acceleration == old.travel_acceleration,
            jerk: self.jerk && then.jerk && state.jerk == old.jerk,
            pressure_advance: self.pressure_advance
                && then.pressure_advance
                && state.pressure_advance == old.pressure_advance,
            fans: [fan(0), fan(1), fan(2)],
            nozzle: self.nozzle && then.nozzle && state.nozzle() == old.nozzle(),
            bed: self.bed && then.bed && state.bed == old.bed,
        }
    }

    /// Follows a command that the printer gets. `state` is the one before it.
    fn apply(&mut self, cmd: Cmd, state: &State) {
        match cmd {
            Cmd::Move { to, dz, .. } => {
                // Moves name X and Y together, or neither.
                self.place |= to != state.pos;
                self.height |= dz != 0;
            }
            Cmd::Feedrate(_) => self.speed = true,
            Cmd::Acceleration { print, travel, .. } => {
                self.print_acceleration |= print > 0.0;
                self.travel_acceleration |= travel > 0.0;
            }
            Cmd::Jerk { .. } => self.jerk = true,
            Cmd::PressureAdvance(_) => self.pressure_advance = true,
            Cmd::Fan(fan, _) => self.fans[fan as usize] = true,
            Cmd::Temperature { heater: Heater::Nozzle, tool, .. }
                if tool == Cmd::CURRENT_TOOL || tool == state.tool =>
            {
                self.nozzle = true;
            }
            Cmd::Temperature { heater: Heater::Bed, .. } => self.bed = true,
            _ => {}
        }
    }

    /// States the settings that a move depends on.
    fn state_settings(&mut self, state: &State, extrudes: bool, out: &mut Vec<Op>) {
        let doubtful = |is_certain: bool, value: f32| if is_certain { 0.0 } else { value };
        let print = doubtful(self.print_acceleration, state.print_acceleration);
        let travel = doubtful(self.travel_acceleration, state.travel_acceleration);
        self.print_acceleration = true;
        self.travel_acceleration = true;
        if print.max(travel) > 0.0 {
            out.push(Cmd::Acceleration { print, travel, retract: 0.0 }.into());
        }
        let mut say = |is_certain: &mut bool, value: f32, cmd: Cmd| {
            // Zero was never set.
            if !std::mem::replace(is_certain, true) && value > 0.0 {
                out.push(cmd.into());
            }
        };
        say(&mut self.jerk, state.jerk, Cmd::Jerk { x: state.jerk, y: state.jerk });
        if !extrudes {
            return;
        }
        say(&mut self.pressure_advance, 1.0, Cmd::PressureAdvance(state.pressure_advance));
        for (fan, is_certain) in FANS.into_iter().zip(&mut self.fans) {
            say(is_certain, 1.0, Cmd::Fan(fan, state.fans[fan as usize]));
        }
        let heat =
            |heater, celsius| Cmd::Temperature { heater, tool: Cmd::CURRENT_TOOL, celsius, wait: false };
        say(&mut self.nozzle, state.nozzle(), heat(Heater::Nozzle, state.nozzle()));
        say(&mut self.bed, state.bed, heat(Heater::Bed, state.bed));
    }
}

impl Skips {
    /// `id` is that of the object, if it is one.
    fn begin(&mut self, state: &State, id: Option<u32>) {
        self.is_text = id.is_none();
        self.before = Some((self.now, state.clone()));
        if let Some((_, then)) = self.last.take().filter(|&(last, _)| Some(last) == id) {
            self.now = self.now.or(then);
        }
    }

    fn end(&mut self, state: &State, id: Option<u32>, out: &mut Vec<Op>) {
        self.last = id.map(|id| (id, self.now));
        if let Some((then, old)) = self.before.take() {
            self.now = self.now.behind(state, (then, &old));
        }
        out.append(&mut self.once);
    }

    /// States what the next move needs. `is_arc` if it runs along one.
    fn prepare(&mut self, cmd: Cmd, is_arc: bool, state: &State, out: &mut Vec<Op>) {
        let extrudes = matches!(cmd, Cmd::Move { kind: MoveKind::Extrude, .. });
        self.now.state_settings(state, extrudes, out);
        if !std::mem::replace(&mut self.now.speed, true) {
            out.push(Cmd::Mark(Mark::RestateSpeed).into());
        }
        // Filament moves anywhere.
        let Cmd::Move { kind, to, dz, .. } = cmd else { return };
        if kind == MoveKind::Travel {
            // It names the point that it goes to. One that only rises must not lead to where the object ended.
            if !self.now.height && dz == 0 && to != state.pos {
                self.now.height = true;
                out.push(Cmd::Mark(Mark::RestateHeight).into());
            }
            if !(is_arc && to != state.pos) {
                return;
            }
        }
        if !self.now.height {
            out.push(Cmd::Mark(Mark::RestateHeight).into());
        }
        if !self.now.place {
            out.push(Cmd::Mark(Mark::RestatePlace).into());
        }
        (self.now.height, self.now.place) = (true, true);
    }

    fn layer(&mut self, layer: &mut Layer) {
        let mut state = layer.start.clone();
        let old = std::mem::take(&mut layer.ops);
        let mut out: Vec<Op> = Vec::with_capacity(old.len() + 16);
        let mut effects = 0;
        for (i, &op) in old.iter().enumerate() {
            let cmd = op.cmd();
            if effects > 0 {
                effects -= 1;
                self.now.apply(cmd, &state);
                state.apply(op);
                out.push(op);
                continue;
            }
            match cmd {
                Cmd::Object { start: true, id } => self.begin(&state, Some(id)),
                Cmd::Object { start: false, id } => {
                    out.push(op);
                    self.end(&state, Some(id), &mut out);
                    continue;
                }
                Cmd::Arc { .. } => {
                    if let Some(next) = old.get(i + 1).filter(|next| next.is_move()) {
                        self.prepare(next.cmd(), true, &state, &mut out);
                    }
                }
                Cmd::Move { .. } if state.is_arc_next() => {}
                Cmd::Move { .. } | Cmd::Filament { .. } => self.prepare(cmd, false, &state, &mut out),
                Cmd::Limit(..) | Cmd::FlowFactor(_) if self.before.is_some() => self.once.push(op),
                Cmd::Raw { start, len, effects: count } => {
                    effects = count;
                    let text = layer.raw_text(start, len);
                    let next = &old[i + 1..(i + 1 + count as usize).min(old.len())];
                    if next.iter().any(|op| op.is_move()) {
                        self.now.state_settings(&state, true, &mut out);
                    }
                    // Relative moves start from wherever the nozzle is.
                    if !self.now.height && text.contains("G91") {
                        self.now.height = true;
                        out.push(Cmd::Mark(Mark::RestateHeight).into());
                    }
                    // Changes of filament for certain objects only.
                    if self.before.is_none() && text.lines().any(|line| line.starts_with("M624")) {
                        self.begin(&state, None);
                    } else if self.is_text && text.lines().any(|line| line.starts_with("M625")) {
                        self.end(&state, None, &mut out);
                    }
                }
                _ => {}
            }
            self.now.apply(cmd, &state);
            state.apply(op);
            out.push(op);
        }
        layer.ops = out;
    }
}

impl Stage for Skips {
    fn run(&mut self, mut layers: Vec<Layer>, _: bool) -> Vec<Layer> {
        layers.iter_mut().for_each(|layer| self.layer(layer));
        layers
    }
}
