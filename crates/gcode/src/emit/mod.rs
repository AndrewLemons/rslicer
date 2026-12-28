//! Writes the stream as G-code for any firmware.
//!
//! What the stream says is written here: moves, temperatures, tags for lines, layers and objects, and the progress. So
//! is all around the print: facts about it, thumbnails and the settings. Three things that go into the
//! [`Section::Start`] and [`Section::End`] layers next to the G-code of templates are made by functions, as the
//! estimate has to see them: [`object_definitions`], [`machine_limits`] and [`preamble`], and [`postamble`] for the
//! end.
//!
//! [`Section::Start`]: crate::Section::Start
//! [`Section::End`]: crate::Section::End

mod commands;
mod layer;
mod number;
mod progress;

use std::fmt::Write as _;
use std::io::{self, Write};

use rayon::prelude::*;
use rslicer_compat::{fixed, general};
use rslicer_config::{DynamicConfig, PrintConfig};

pub use commands::{machine_limits, object_definitions, postamble, preamble};
pub use layer::{can_skip_objects, object_set};

use crate::variables::FileStatistics;
use crate::{Cmd, Dialect, Estimate, Layer, LayerTimes, Mark, ObjectLabel, Section, Statistics};
use commands::Commands;
use layer::{Before, Labels};
use number::Numbered;
use progress::{Clock, Progress};

/// Line widths of one part of the settings, in mm, for the notes at the start of a file.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LineWidths {
    pub outer_wall: f64,
    pub inner_wall: f64,
    pub sparse_infill: f64,
    pub solid_infill: f64,
    pub top_surface: f64,
    /// If there are supports.
    pub support: Option<f64>,
    /// If it has a setting of its own.
    pub first_layer: Option<f64>,
}

/// A finished print and all that goes into its file.
#[derive(Clone, Copy)]
pub struct Document<'a> {
    pub config: &'a PrintConfig,
    /// All settings, to be kept in the file. Without them, none are written.
    pub settings: Option<&'a DynamicConfig>,
    /// The stream after all stages, with the times of its ops.
    pub layers: &'a [Layer],
    pub times: &'a [LayerTimes],
    pub estimate: &'a Estimate,
    pub statistics: &'a Statistics,
    /// What [`Cmd::Object`] refers to.
    pub objects: &'a [ObjectLabel],
    /// From [`crate::write_thumbnails`].
    pub thumbnails: &'a str,
    pub widths: &'a [LineWidths],
    /// From the template `gcode.file_header`. Goes to the very top.
    pub file_start: &'a str,
    /// Name and version of the program.
    pub generator: &'a str,
    /// Local time, as `2026-12-24 at 08:30:00`.
    pub created: &'a str,
    /// Temperatures of the bed and of the first nozzle on the first layer. Printers read them from the file.
    pub first_layer_temperatures: [i32; 2],
}

/// Turns layers into text, one by one and in any order.
pub struct Emitter<'a> {
    document: Document<'a>,
    objects: &'a [ObjectLabel],
    commands: Commands,
    dialect: Dialect,
    labels: Labels,
    progress: Progress,
    decimals: usize,
    e_decimals: usize,
    height: Option<f64>,
    /// Text that stands for facts which are known by now.
    deferred: Vec<(&'static str, String)>,
    /// By layer.
    before: Vec<Before>,
}

/// What a layer changes for those after it.
struct Summary {
    /// The extruder's coordinate started over within the layer.
    resets_e: bool,
    /// Length since then.
    e: f64,
    clock: Clock,
    /// Times from the start of the layer at which the print stops.
    stops: Vec<Clock>,
}

impl Summary {
    fn new(layer: &Layer, times: Option<&LayerTimes>, commands: &Commands) -> Self {
        let mut s = Self { resets_e: false, e: 0.0, clock: [0.0; 2], stops: vec![] };
        for step in layer.steps() {
            if let Some(times) = times {
                for (sum, times) in s.clock.iter_mut().zip([&times.normal, &times.silent]) {
                    *sum += times.get(step.index).copied().map_or(0.0, f64::from);
                }
            }
            let cmd = step.op.cmd();
            let reset = if step.is_effect { cmd == Cmd::Mark(Mark::ResetE) } else { commands.resets_e(cmd) };
            match cmd {
                _ if reset => (s.resets_e, s.e) = (true, 0.0),
                Cmd::Move { e, .. } | Cmd::Filament { e } => s.e += f64::from(e),
                Cmd::Mark(Mark::Pause | Mark::ColorChange) => s.stops.push(s.clock),
                _ => {}
            }
        }
        s
    }
}

/// How many of the next layers, given the number of ops in each, to format at once. A few for each thread, so that none waits
/// long for the others, but only one if they are large.
fn batch(ops: impl Iterator<Item = usize>, threads: usize) -> usize {
    /// Some 6 MB of text.
    const ENOUGH: usize = 1 << 18;
    let before = ops.scan(0, |sum, ops| Some(std::mem::replace(sum, *sum + ops)));
    before.take(threads * 4).enumerate().take_while(|&(i, sum)| i < threads || sum < ENOUGH).count()
}

impl<'a> Emitter<'a> {
    pub fn new(document: Document<'a>) -> Self {
        let Document { config, layers, times, estimate, .. } = document;
        let commands = Commands::new(config);
        let summaries: Vec<Summary> = layers
            .par_iter()
            .enumerate()
            .map(|(i, layer)| Summary::new(layer, times.get(i), &commands))
            .collect();
        let mut at = Before::default();
        let mut before = Vec::with_capacity(layers.len());
        let mut stops = vec![];
        for s in &summaries {
            before.push(at);
            stops.extend(s.stops.iter().map(|stop| [at.clock[0] + stop[0], at.clock[1] + stop[1]]));
            at.e = if s.resets_e { s.e } else { at.e + s.e };
            at.clock = [at.clock[0] + s.clock[0], at.clock[1] + s.clock[1]];
        }
        let precise = config.output.high_precision;
        let shows_progress = !config.output.omit_remaining_time;
        let totals = [
            shows_progress.then_some(estimate.normal.time),
            estimate.silent.filter(|_| shows_progress).map(|t| t.time),
        ];
        Self {
            document,
            objects: document.objects,
            dialect: Dialect::new(config),
            labels: Labels::new(config, document.objects),
            progress: Progress::new(totals, &stops),
            decimals: if precise { 4 } else { 3 },
            e_decimals: if precise { 6 } else { 5 },
            deferred: FileStatistics::new(estimate, document.statistics, config).tags(),
            before,
            commands,
            height: None,
        }
    }

    /// The height of the tallest object with the layers that print nothing, for the header. Without it, that of the
    /// last layer.
    pub fn with_height(mut self, height: f64) -> Self {
        self.height = Some(height);
        self
    }

    /// Appends the text of a layer. With `starts`, also adds the position in `out` at which the text of each op begins,
    /// to show the lines behind a move.
    pub fn layer(&self, index: usize, out: &mut String, starts: Option<&mut Vec<u32>>) {
        if let (Some(layer), Some(&before)) = (self.document.layers.get(index), self.before.get(index)) {
            layer::write(self, layer, self.document.times.get(index), before, out, starts);
        }
    }

    /// Writes the file. Layers are formatted in parallel, some at a time, so little text is in memory at once.
    pub fn write(&self, out: &mut impl Write) -> io::Result<()> {
        let mut out = Numbered::new(out, self.document.config.output.line_numbers);
        let mut text = String::new();
        self.head(&mut text)?;
        out.write(&text)?;
        let threads = rayon::current_num_threads();
        let mut texts = vec![String::new(); threads * 4];
        let layers = self.document.layers;
        let mut next = 0;
        while next < layers.len() {
            let count = batch(layers[next..].iter().map(|layer| layer.ops.len()), threads);
            texts[..count].par_iter_mut().enumerate().for_each(|(i, text)| {
                text.clear();
                self.layer(next + i, text, None);
            });
            for text in &texts[..count] {
                out.write(text)?;
            }
            next += count;
        }
        text.clear();
        self.tail(&mut text)?;
        out.write(&text)?;
        out.flush()
    }

    // Orca: GCode.cpp::GCode::_do_export
    fn head(&self, out: &mut String) -> io::Result<()> {
        let d = &self.document;
        let bambu = self.commands.bambu;
        push_lines(d.file_start, out);
        // The firmware for these screens only looks at the start of a file.
        let bigtree = d.config.output.thumbnails.contains("BTT_TFT");
        if !bigtree {
            self.facts(out);
        }
        if bambu {
            self.settings(out)?;
        } else {
            out.push_str(d.thumbnails);
        }
        for w in d.widths {
            let widths = [
                ("external perimeters", Some(w.outer_wall)),
                ("perimeters", Some(w.inner_wall)),
                ("infill", Some(w.sparse_infill)),
                ("solid infill", Some(w.solid_infill)),
                ("top infill", Some(w.top_surface)),
                ("support material", w.support),
                ("first layer", w.first_layer),
            ];
            for (name, width) in widths {
                if let Some(width) = width {
                    let _ = writeln!(out, "; {name} extrusion width = {}mm", fixed(width, 2));
                }
            }
            out.push('\n');
        }
        out.push_str("; EXECUTABLE_BLOCK_START\n");
        self.progress.start(out);
        Ok(())
    }

    fn facts(&self, out: &mut String) {
        let d = &self.document;
        let printed = || d.layers.iter().filter(|l| l.section == Section::Layer);
        let _ = write!(out, "; HEADER_BLOCK_START\n; generated by {} on {}\n", d.generator, d.created);
        if self.commands.bambu {
            let t = &d.estimate.normal;
            let _ = writeln!(
                out,
                "; model printing time: {}; total estimated time: {}",
                duration(t.time - t.preparing),
                duration(t.time)
            );
            self.first_layer_times(out);
        }
        let _ = writeln!(out, "; total layer number: {}", printed().count());
        if self.commands.bambu {
            let numbers: Vec<String> = self.labels.numbers.iter().map(u32::to_string).collect();
            let _ = writeln!(out, "; model label id: {}", numbers.join(","));
        }
        let material = &d.config.material;
        let list =
            |values: &[f64]| values.iter().map(|v| general(*v).to_string()).collect::<Vec<_>>().join(",");
        let _ = writeln!(out, "; filament_density: {}", list(&material.density));
        let _ = writeln!(out, "; filament_diameter: {}", list(&material.diameter));
        let height = self.height.unwrap_or_else(|| printed().map(|l| l.z).fold(0.0, f64::max));
        let _ = writeln!(out, "; max_z_height: {}", fixed(height, 2));
        let filaments = d.statistics.filaments.iter().enumerate().filter(|(_, f)| f.total() > 0.0);
        let used: Vec<String> = filaments.map(|(i, _)| (i + 1).to_string()).collect();
        let _ = write!(out, "; filament: {}\n; HEADER_BLOCK_END\n\n", used.join(","));
    }

    fn first_layer_times(&self, out: &mut String) {
        let e = self.document.estimate;
        for (mode, totals) in [("normal", Some(e.normal)), ("silent", e.silent)] {
            if let Some(t) = totals {
                let time = duration(t.first_layer);
                let _ = writeln!(out, "; estimated first layer printing time ({mode} mode) = {time}");
            }
        }
    }

    fn settings(&self, out: &mut String) -> io::Result<()> {
        let d = &self.document;
        let Some(settings) = d.settings.filter(|_| !d.config.output.omit_settings) else {
            return Ok(());
        };
        let mut block = Vec::new();
        rslicer_config::files::write_gcode_block(settings, &mut block)?;
        let block = String::from_utf8(block).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let [bed, nozzle] = d.first_layer_temperatures;
        // Old programs and firmware look for these names.
        let end = block.trim_end().rfind('\n').map_or(0, |i| i + 1);
        out.push_str(&block[..end]);
        let _ = writeln!(out, "; first_layer_bed_temperature = {bed}");
        if !self.commands.bambu {
            let area = settings.text(rslicer_config::keys::BED_PRINTABLE_AREA).unwrap_or_default();
            let _ = writeln!(out, "; bed_shape = {area}");
        }
        let _ = writeln!(out, "; first_layer_temperature = {nozzle}");
        if !self.commands.bambu {
            let height = d.config.layer.first_layer_height;
            let _ = writeln!(out, "; first_layer_height = {}", fixed(height, 3));
        }
        out.push_str(&block[end..]);
        out.push('\n');
        Ok(())
    }

    fn tail(&self, out: &mut String) -> io::Result<()> {
        let d = &self.document;
        let bambu = self.commands.bambu;
        self.progress.end(out);
        out.push_str("; EXECUTABLE_BLOCK_END\n\n");
        if !bambu {
            self.settings(out)?;
        }

        // Orca: GCode.cpp::DoExport::update_print_stats_and_format_filament_stats
        let filaments = &d.statistics.filaments;
        let last = filaments.iter().rposition(|f| f.total() > 0.0).map_or(0, |i| i + 1);
        let list = |value: &dyn Fn(&crate::FilamentUse) -> f64| {
            let values = filaments[..last].iter().map(|f| match f.total() {
                total if total > 0.0 => fixed(value(f), 2).to_string(),
                _ => "0".to_owned(),
            });
            values.collect::<Vec<_>>().join(", ")
        };
        let _ = writeln!(out, "; filament used [mm] = {}", list(&|f| f.length(f.total())));
        let _ = writeln!(out, "; filament used [cm3] = {}", list(&|f| f.total() * 1e-3));
        let (weight, cost) = d.statistics.weight_and_cost();
        if weight > 0.0 {
            let _ = writeln!(out, "; filament used [g] = {}", list(&|f| f.weight(f.total())));
        }
        if cost > 0.0 {
            let _ = writeln!(out, "; filament cost = {}", list(&|f| f.cost(f.total())));
        }
        if !bambu {
            let _ = writeln!(out, "; total filament used [g] = {}", fixed(weight, 2));
            let _ = writeln!(out, "; total filament cost = {}", fixed(cost, 2));
            if d.estimate.changes.filament_changes > 0 {
                let _ = writeln!(out, "; total filament change = {}", d.estimate.changes.filament_changes);
            }
            let layers = d.layers.iter().filter(|l| l.section == Section::Layer).count();
            let _ = writeln!(out, "; total layers count = {layers}");
            for (mode, totals) in [("normal", Some(d.estimate.normal)), ("silent", d.estimate.silent)] {
                if let Some(t) = totals {
                    let _ = writeln!(out, "; estimated printing time ({mode} mode) = {}", duration(t.time));
                }
            }
            self.first_layer_times(out);
        }
        Ok(())
    }
}

/// Comments in custom G-code that programs would take for tags of the slicer, in order. The user should be warned about
/// them: previews show the wrong lines, and printers may see layers where none begin.
// Orca: GCodeProcessor.cpp::GCodeProcessor::contains_reserved_tags
pub fn reserved_tags<'a>(config: &PrintConfig, text: &'a str) -> impl Iterator<Item = &'a str> {
    const BAMBU: [&str; 9] = [
        " FEATURE: ",
        " WIPE_START",
        " WIPE_END",
        " LAYER_HEIGHT: ",
        " LINE_WIDTH: ",
        " CHANGE_LAYER",
        " COLOR_CHANGE",
        " PAUSE_PRINTING",
        " CUSTOM_GCODE",
    ];
    const OTHERS: [&str; 9] = [
        "TYPE:",
        "WIPE_START",
        "WIPE_END",
        "HEIGHT:",
        "WIDTH:",
        "LAYER_CHANGE",
        "COLOR_CHANGE",
        "PAUSE_PRINT",
        "CUSTOM_GCODE",
    ];
    const SHARED: [&str; 7] = [
        "_GP_",
        "_DURING_PRINT_EXHAUST_FAN",
        " MANUAL_TOOL_CHANGE ",
        " WIPE_TOWER_START",
        " WIPE_TOWER_END",
        " PA_CHANGE:",
        "@PRINT_TIME_",
    ];
    let own = if crate::interpreter::is_bambu(config) { BAMBU } else { OTHERS };
    text.lines().filter_map(move |line| {
        let comment = line.trim_start().strip_prefix(';')?;
        own.iter().chain(&SHARED).any(|tag| comment.starts_with(tag)).then_some(comment)
    })
}

fn push_lines(text: &str, out: &mut String) {
    out.push_str(text);
    if !text.is_empty() && !text.ends_with('\n') {
        out.push('\n');
    }
}

/// `1d 2h 3m 4s`, without units that are zero in front.
// Orca: Utils.hpp::get_time_dhms
pub fn duration(seconds: f64) -> String {
    let whole = seconds.max(0.0) as u64;
    let (d, h, m, s) = (whole / 86400, whole / 3600 % 24, whole / 60 % 60, whole % 60);
    match (d, h, m) {
        (0, 0, 0) => format!("{s}s"),
        (0, 0, _) => format!("{m}m {s}s"),
        (0, ..) => format!("{h}h {m}m {s}s"),
        _ => format!("{d}d {h}h {m}m {s}s"),
    }
}

/// `1d2h3m`, for file names. Seconds only show below an hour.
// Orca: Utils.hpp::short_time
pub fn short_duration(seconds: f64) -> String {
    let whole = seconds.max(0.0) as u64;
    if whole < 3600 {
        return duration(seconds).replace(' ', "");
    }
    let minutes = (whole + 30) / 60;
    let (d, h, m) = (minutes / 1440, minutes / 60 % 24, minutes % 60);
    if d > 0 { format!("{d}d{h}h{m}m") } else { format!("{h}h{m}m") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_layers_are_formatted_in_small_batches() {
        let of = |ops: &[usize]| batch(ops.iter().copied(), 4);
        assert_eq!(of(&[]), 0);
        assert_eq!(of(&[10; 3]), 3);
        assert_eq!(of(&[10; 100]), 16);
        assert_eq!(of(&[1_000_000; 100]), 4, "no thread is without work");
        assert_eq!(of(&[10, 10, 10, 10, 10, 1_000_000, 10]), 6);
    }
}
