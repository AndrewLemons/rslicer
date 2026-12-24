//! Lets nozzles cool while others print, and heats them for their next turn.

use rslicer_config::PrintConfig;

use crate::interpreter::extruder_of;
use crate::preheat::{Edit, apply_all};
use crate::{Cmd, Heater, Layer, LayerTimes, MoveKind, Section};

/// °C. Nothing gets colder.
const ROOM: f64 = 25.0;
/// °C that start G-code leaves nozzles at until their first turn, as far as anybody knows.
const WAITING: f64 = 140.0;

/// Seconds that a nozzle may get hot too early, so that a stop comes between two lines.
const PATIENCE: f64 = 5.0;

/// An op of a layer, by index.
type Place = (usize, usize);

/// A nozzle that has nothing to do.
#[derive(Clone, Copy)]
struct Rest {
    from: Place,
    /// Seconds since the start of the print.
    since: f64,
    celsius: f64,
    /// What it printed last.
    filament: Option<u16>,
}

/// Lets each nozzle of a printer with several cool down from its last line to the next change to it, as far as it can be
/// hot again by then. That is what `enable_pre_heating` asks for, with rates in °C/s from the printer's profile.
///
/// Nozzles that ooze leave strings and blobs. This needs to know when things happen, so it comes after the estimate. New
/// ops take no time, and `times` stay in step with `layers`.
// Orca: GCodeProcessor.cpp::PreCoolingInjector
pub fn rest_idle(config: &PrintConfig, layers: &mut [Layer], times: &mut [LayerTimes]) {
    if !config.temperature.enable_pre_heating || config.extruders.nozzle_diameter.len() < 2 {
        return;
    }
    let planner = Planner { config, layers, times, edits: layers.iter().map(|_| vec![]).collect() };
    let edits = planner.plan();
    apply_all(layers, times, edits);
}

struct Planner<'a> {
    config: &'a PrintConfig,
    layers: &'a [Layer],
    times: &'a [LayerTimes],
    edits: Vec<Vec<(usize, Edit)>>,
}

impl Planner<'_> {
    fn plan(mut self) -> Vec<Vec<(usize, Edit)>> {
        let layers = self.layers;
        let Some(first) = layers.iter().position(|l| l.section == Section::Layer) else {
            return self.edits;
        };
        let extruders = self.config.extruders.nozzle_diameter.len();
        let waiting = Rest { from: (first, 0), since: 0.0, celsius: WAITING, filament: None };
        let mut rests = vec![Some(waiting); extruders];
        let mut tool = layers[first].start.tool;
        if let Some(rest) = rests.get_mut(extruder_of(self.config, tool.into())) {
            *rest = None;
        }
        let mut celsius = self.temperature(tool, true);
        let mut clock = 0.0;
        for (l, layer) in layers.iter().enumerate().skip(first).filter(|(_, l)| l.section == Section::Layer) {
            let mut raw = (0, 0.0);
            for step in layer.steps() {
                // Nothing fits into the text of a template.
                if !step.is_effect {
                    raw = (step.index, clock);
                }
                match step.op.cmd() {
                    Cmd::Temperature {
                        heater: Heater::Nozzle, tool: Cmd::CURRENT_TOOL, celsius: c, ..
                    } => {
                        celsius = c.into();
                    }
                    Cmd::Tool(next) if next != tool => {
                        let [old, new] = [tool, next].map(|f| extruder_of(self.config, f.into()));
                        if old != new
                            && let Some(rest) = rests.get_mut(new).and_then(Option::take)
                        {
                            self.warm_up(rest, (l, raw.0), raw.1, next, layer.index == 0);
                            if let Some(slot) = rests.get_mut(old) {
                                let from = (l, raw.0);
                                *slot = Some(Rest { from, since: raw.1, celsius, filament: Some(tool) });
                            }
                        }
                        celsius = self.temperature(next, layer.index == 0);
                        tool = next;
                    }
                    _ => {}
                }
                clock += self.time(l, step.index);
            }
        }
        for rest in rests.into_iter().flatten() {
            if let Some(filament) = rest.filament {
                self.cool(&rest, ROOM, filament);
            }
        }
        self.edits
    }

    fn time(&self, layer: usize, op: usize) -> f64 {
        self.times[layer].normal.get(op).copied().unwrap_or(0.0).into()
    }

    fn temperature(&self, filament: u16, is_first_layer: bool) -> f64 {
        let t = &self.config.temperature;
        let list = if is_first_layer { &t.nozzle_temperature_initial_layer } else { &t.nozzle_temperature };
        list.at(filament.into()).into()
    }

    /// Lets a nozzle cool as far as it can be hot again at `to`, which is at `until` seconds.
    fn warm_up(&mut self, rest: Rest, to: Place, until: f64, next: u16, is_first_layer: bool) {
        let t = &self.config.temperature;
        let extruder = extruder_of(self.config, next.into());
        let rate = |rate: f64| if rate > 0.0 { rate } else { 1.0 };
        let cooling = rate(t.hotend_cooling_rate.at(extruder));
        let heating = rate(t.hotend_heating_rate.at(extruder));
        // The printer does the rest while it changes. The first layer gets no such help, as it has to stick.
        let delta = if is_first_layer { 0.0 } else { t.filament_preheat_temperature_delta.at(next.into()) };
        let target = self.temperature(next, is_first_layer) - delta;
        let (now, gap) = (rest.celsius, until - rest.since);
        let low = (now * heating + target * cooling - gap * cooling * heating) / (cooling + heating);
        let low = low.max(ROOM);
        if low >= target {
            // It has no time to get colder than it should be next.
            return self.cool(&rest, target, next);
        }
        let Some((start, time)) = self.quiet_place(rest.from, to, until, until - (target - low) / heating)
        else {
            return self.cool(&rest, target, next);
        };
        // The text of a change can end after the best moment.
        let low = low.max(target - (until - time) * heating).round();
        if low < now {
            self.cool(&rest, low, rest.filament.unwrap_or(next));
        } else if target <= now {
            return self.cool(&rest, target, next);
        }
        let racks = self.config.extruders.extruder_max_nozzle_count.at(extruder) > 1;
        // Not if the objects that need the filament are skipped
        let condition = format!("M632 S{next}{} W\n", if racks { " N R" } else { "" });
        let command = self.command(extruder, target, "Multi extruder pre heating");
        self.insert(start, format!("{condition}{command}M633\n"), next, target);
    }

    fn cool(&mut self, rest: &Rest, celsius: f64, filament: u16) {
        if celsius < rest.celsius {
            let extruder = extruder_of(self.config, filament.into());
            let text = self.command(extruder, celsius, "Multi extruder pre cooling");
            self.insert(rest.from, text, filament, celsius);
        }
    }

    fn command(&self, extruder: usize, celsius: f64, why: &str) -> String {
        let physical = self.config.extruders.physical_extruder_map.get(extruder).copied();
        let physical = physical.unwrap_or(extruder as i32);
        // `N0` marks what slicers add.
        format!("M400\nM104 T{physical} S{celsius:.0} N0 ;{why}\n")
    }

    fn insert(&mut self, (layer, op): Place, text: String, tool: u16, celsius: f64) {
        let effect =
            Cmd::Temperature { heater: Heater::Nozzle, tool, celsius: celsius.round() as f32, wait: false };
        self.edits[layer].push((op, Edit::InsertText(text, effect)));
    }

    /// The last place before the time `due`, or the first after it, where a stop does little harm: not in a block that the
    /// firmware may skip, and if there is one soon, between two lines. Also returns its time. `to` is where the time is
    /// `until`.
    fn quiet_place(&self, from: Place, to: Place, until: f64, due: f64) -> Option<(Place, f64)> {
        let (mut l, mut op) = to;
        let mut clock = until;
        // Where ops can go in front of others: neither into the text of a template nor between an arc and its move.
        let gaps = |l: usize| -> Vec<bool> {
            let layer: &Layer = &self.layers[l];
            let is_arc = |op: usize| op > 0 && matches!(layer.ops[op - 1].cmd(), Cmd::Arc { .. });
            layer.steps().map(|step| !step.is_effect && !is_arc(step.index)).collect()
        };
        let mut is_gap = gaps(l);
        let mut is_skippable = false;
        let mut found: Option<(Place, f64)> = None;
        while (l, op) > from {
            if op == 0 {
                l -= 1;
                op = self.layers[l].ops.len();
                is_gap = gaps(l);
                continue;
            }
            op -= 1;
            clock -= self.time(l, op);
            let layer = &self.layers[l];
            let cmd = layer.ops[op].cmd();
            if let Cmd::Raw { start, len, .. } = cmd {
                let text = layer.raw_text(start, len);
                match (text.rfind("M632"), text.rfind("M633")) {
                    (None, Some(_)) => is_skippable = true,
                    (Some(start), end) if end.is_none_or(|end| end < start) => is_skippable = false,
                    _ => {}
                }
            }
            if let Some(place) = found.filter(|place| place.1 <= due && clock <= due - PATIENCE) {
                return Some(place);
            }
            let is_line = matches!(cmd, Cmd::Move { kind: MoveKind::Extrude, .. });
            // One place is enough while there is time left.
            let is_wanted = !is_line || found.is_none_or(|place| place.1 > due);
            if !is_skippable && (l, op) > from && is_wanted && is_gap[op] {
                found = Some(((l, op), clock));
                if !is_line && clock <= due {
                    return found;
                }
            }
        }
        found
    }
}
