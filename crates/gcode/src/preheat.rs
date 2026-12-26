//! Heating the next nozzle while another one still prints.

use rslicer_config::PrintConfig;

use crate::{Cmd, Heater, Layer, LayerTimes, Op, Section};

pub(crate) enum Edit {
    /// Puts the command in front of the op.
    Insert(Cmd),
    /// As `Insert`, with text that does the command.
    InsertText(String, Cmd),
    Remove,
}

/// Lets nozzles heat up `ooze_prevention.preheat_time` seconds before their turn. Printers with several nozzles that
/// let the idle ones cool down against oozing would have to wait otherwise.
///
/// This needs to know when things happen, so it comes after the estimate. New ops take no time, and `times` stay in step
/// with `layers`. To let a nozzle cool, the front end sets its standby temperature after a tool change; this is taken
/// back if the nozzle is due again so soon that it had better stay warm.
// Orca: GCodeProcessor.cpp::GCodeProcessor::run_post_process, process_line_T
pub fn preheat(config: &PrintConfig, layers: &mut [Layer], times: &mut [LayerTimes]) {
    let (ooze_prevention, temperature) = (&config.ooze_prevention, &config.temperature);
    let notes = &config.notes.printer;
    let is_xl = notes.contains("PRINTER_VENDOR_PRUSA3D") && notes.contains("PRINTER_MODEL_XL");
    let has_nozzles = !config.multi_material.single_extruder && config.material.diameter.len() > 1;
    if !ooze_prevention.enabled || ooze_prevention.preheat_time <= 0.0 || !(is_xl || has_nozzles) {
        return;
    }
    let steps = ooze_prevention.preheat_steps.max(1);
    let mut edits: Vec<Vec<(usize, Edit)>> = layers.iter().map(|_| vec![]).collect();
    for l in 0..layers.len() {
        if layers[l].section != Section::Layer {
            continue;
        }
        for (i, op) in layers[l].ops.iter().enumerate() {
            let Cmd::Tool(tool) = op.cmd() else { continue };
            let list =
                if layers[l].index == 0 { &temperature.first_layer_nozzle } else { &temperature.nozzle };
            let heat = Cmd::Temperature {
                heater: Heater::Nozzle,
                tool,
                celsius: list.at(tool.into()) as f32,
                wait: false,
            };
            let mut back = Backtrack { layers, times, layer: l, op: i, normal: 0.0, silent: 0.0 };
            let mut last = 0.0;
            for step in 1..=steps {
                let due = ooze_prevention.preheat_time * f64::from(step) / f64::from(steps);
                let found = back.go(due, tool, |layer, op| edits[layer].push((op, Edit::Remove)));
                if !found {
                    break;
                }
                // Moves can take so long that two steps end up in the same place.
                if back.normal == last {
                    continue;
                }
                last = back.normal;
                let edit = if is_xl {
                    let silent = match times[l].silent.is_empty() {
                        true => String::new(),
                        false => format!(" Q{}", back.silent.round()),
                    };
                    let celsius = list.at(tool.into());
                    Edit::InsertText(
                        format!("M104.1 T{tool} P{}{silent} S{celsius}\n", back.normal.round()),
                        heat,
                    )
                } else {
                    Edit::Insert(heat)
                };
                edits[back.layer].push((gap_before(&layers[back.layer], back.op), edit));
            }
        }
    }
    apply_all(layers, times, edits);
}

/// Makes changes to layers, each before the op with its index.
pub(crate) fn apply_all(layers: &mut [Layer], times: &mut [LayerTimes], edits: Vec<Vec<(usize, Edit)>>) {
    if edits.iter().all(Vec::is_empty) {
        return;
    }
    for ((layer, times), edits) in layers.iter_mut().zip(times).zip(edits) {
        if !edits.is_empty() {
            apply(layer, times, edits);
        }
    }
    let mut end = None;
    for layer in layers {
        if let Some(end) = end {
            layer.start = end;
        }
        end = Some(layer.end());
    }
}

/// Goes back in time from an op.
struct Backtrack<'a> {
    layers: &'a [Layer],
    times: &'a [LayerTimes],
    /// All ops from this one on are behind.
    layer: usize,
    op: usize,
    /// Seconds from here to where it began.
    normal: f64,
    silent: f64,
}

impl Backtrack<'_> {
    /// Goes on until `seconds` before the start, or to the first printed layer. Reports where the tool is told to cool
    /// down, and returns whether it was not in use in that time.
    fn go(&mut self, seconds: f64, tool: u16, mut cools: impl FnMut(usize, usize)) -> bool {
        while self.normal < seconds {
            if self.op == 0 {
                // The start G-code chose the first tool, which is still warm then.
                if self.layer == 0 || self.layers[self.layer - 1].section != Section::Layer {
                    return self.layers[self.layer].start.tool != tool;
                }
                self.layer -= 1;
                self.op = self.layers[self.layer].ops.len();
                continue;
            }
            let at = self.op - 1;
            match self.layers[self.layer].ops[at].cmd() {
                Cmd::Tool(t) if t == tool => return false,
                Cmd::Temperature { heater: Heater::Nozzle, tool: t, wait: false, .. }
                    if t == tool && !is_effect(&self.layers[self.layer], at) =>
                {
                    cools(self.layer, at);
                }
                _ => {}
            }
            self.op = at;
            let times = &self.times[self.layer];
            self.normal += f64::from(times.normal.get(at).copied().unwrap_or(0.0));
            self.silent += f64::from(times.silent.get(at).copied().unwrap_or(0.0));
        }
        true
    }
}

/// The raw text that an op is an effect of.
fn raw_of(layer: &Layer, op: usize) -> Option<usize> {
    let mut raw = None;
    for step in layer.steps().take(op + 1) {
        if !step.is_effect {
            raw = Some(step.index);
        }
    }
    raw.filter(|&r| r != op)
}

fn is_effect(layer: &Layer, op: usize) -> bool {
    raw_of(layer, op).is_some()
}

/// The next place at or before an op where another op can go: neither within raw text nor between an arc and its move.
fn gap_before(layer: &Layer, op: usize) -> usize {
    if op == 0 || op >= layer.ops.len() {
        return op;
    }
    let op = raw_of(layer, op).unwrap_or(op);
    if op > 0 && matches!(layer.ops[op - 1].cmd(), Cmd::Arc { .. }) { op - 1 } else { op }
}

fn apply(layer: &mut Layer, times: &mut LayerTimes, mut edits: Vec<(usize, Edit)>) {
    edits.sort_by_key(|e| e.0);
    let mut ops: Vec<Op> = Vec::with_capacity(layer.ops.len() + 2 * edits.len());
    // Where each op came from, so that the times can follow.
    let mut origins: Vec<Option<usize>> = Vec::with_capacity(ops.capacity());
    let mut edits = edits.into_iter().peekable();
    for i in 0..=layer.ops.len() {
        let mut keep = i < layer.ops.len();
        while let Some((_, edit)) = edits.next_if(|e| e.0 == i) {
            match edit {
                Edit::Remove => keep = false,
                Edit::Insert(cmd) => {
                    ops.push(cmd.into());
                    origins.push(None);
                }
                Edit::InsertText(text, cmd) => {
                    let raw = Cmd::Raw { start: layer.text.len() as u32, len: text.len() as u32, effects: 1 };
                    layer.text.push_str(&text);
                    ops.extend([Op::from(raw), Op::from(cmd)]);
                    origins.extend([None, None]);
                }
            }
        }
        if keep {
            ops.push(layer.ops[i]);
            origins.push(Some(i));
        }
    }
    layer.ops = ops;
    for list in [&mut times.normal, &mut times.silent] {
        if !list.is_empty() {
            *list = origins.iter().map(|o| o.map_or(0.0, |i| list[i])).collect();
        }
    }
}
