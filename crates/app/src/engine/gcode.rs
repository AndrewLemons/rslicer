//! G-code as text: written on demand, so that the text of a large print never sits in memory for the preview's sake.

use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rslicer_config::{DynamicConfig, PrintConfig};
use rslicer_engine::Print;
use rslicer_gcode::emit::{Document, Emitter};
use rslicer_gcode::{
    Approval, Counter, Destination, Detail, Estimate, EstimateConfig, Estimator, GcodeFile, Layer,
    LayerTimes, Scripts, Statistics, post_process, preview,
};

use super::toolpath::Parts;
use super::{EngineError, JobCtx};

/// The commands behind a toolpath.
pub struct Gcode {
    source: Source,
    parts: Parts,
    detail: Detail,
}

pub(super) enum Source {
    Print(Arc<Print>),
    File(Box<Viewed>),
}

/// A file that another run or program made.
pub(super) struct Viewed {
    pub file: GcodeFile,
    pub config: PrintConfig,
    pub times: Vec<LayerTimes>,
    pub estimate: Estimate,
    pub statistics: Statistics,
}

/// The text of one layer of a toolpath.
#[derive(Debug, Default)]
pub struct LayerText {
    pub text: String,
    /// Where each line starts.
    lines: Vec<u32>,
    /// The line of each move of the layer.
    moves: Vec<u32>,
}

impl LayerText {
    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub fn line(&self, index: usize) -> &str {
        let at = |i: usize| self.lines.get(i).map_or(self.text.len(), |at| *at as usize);
        self.text[at(index)..at(index + 1)].trim_end()
    }

    /// The lines with these letters in them, big or small.
    pub fn lines_with(&self, wanted: &str) -> Vec<usize> {
        let wanted = wanted.to_ascii_lowercase();
        (0..self.len()).filter(|line| self.line(*line).to_ascii_lowercase().contains(&wanted)).collect()
    }

    /// The line that performs a move, counted from the first one of the layer.
    pub fn line_of_move(&self, index: usize) -> usize {
        self.moves.get(index).or(self.moves.last()).map_or(0, |line| *line as usize)
    }
}

impl Viewed {
    pub fn new(file: GcodeFile) -> Self {
        let config = file.probe.print_config();
        let (times, estimate) = Estimator::run(EstimateConfig::new(&config, false), &file.layers);
        let mut counter = Counter::new(&config);
        file.layers.iter().zip(&times).for_each(|(layer, times)| counter.add(layer, times));
        Self { statistics: counter.finish(), file, config, times, estimate }
    }
}

impl Gcode {
    pub(super) fn new(source: Source, parts: Parts) -> Self {
        let layers = match &source {
            Source::Print(print) => &print.layers,
            Source::File(viewed) => &viewed.file.layers,
        };
        Self { detail: Detail::of(layers), source, parts }
    }

    fn layers(&self) -> (&[Layer], &[LayerTimes]) {
        match &self.source {
            Source::Print(print) => (&print.layers, &print.times),
            Source::File(viewed) => (&viewed.file.layers, &viewed.times),
        }
    }

    fn emitter(&self) -> Emitter<'_> {
        match &self.source {
            Source::Print(print) => print.emitter(""),
            Source::File(viewed) => Emitter::new(Document {
                config: &viewed.config,
                settings: None,
                layers: &viewed.file.layers,
                times: &viewed.times,
                estimate: &viewed.estimate,
                statistics: &viewed.statistics,
                objects: &viewed.file.objects,
                thumbnails: "",
                widths: &[],
                file_start: "",
                generator: "",
                created: "",
                first_layer_temperatures: [0; 2],
            }),
        }
    }

    /// The commands of a layer of the toolpath.
    pub fn layer(&self, index: usize) -> LayerText {
        let Some(part) = self.parts.get(index) else { return LayerText::default() };
        let (emitter, (layers, times)) = (self.emitter(), self.layers());
        let mut out = LayerText::default();
        let mut moves = Vec::new();
        for i in part.clone() {
            let mut starts = Vec::with_capacity(layers[i].ops.len());
            emitter.layer(i, &mut out.text, Some(&mut starts));
            let unknown = LayerTimes::default();
            // An op may need several lines, such as one for the speed, and the last one moves. What a piece of custom
            // G-code does is only known to be somewhere in it.
            let end = out.text.len() as u32;
            let mut at: Vec<u32> =
                starts.iter().skip(1).copied().chain([end]).map(|e| e.max(1) - 1).collect();
            for step in layers[i].steps().filter(|step| step.is_effect) {
                at[step.index] = starts[step.index];
            }
            preview(&layers[i], times.get(i).unwrap_or(&unknown), self.detail, |_, m| {
                moves.push(at.get(m.op as usize).copied().unwrap_or_default());
            });
        }
        let ends = out.text.bytes().enumerate().filter(|(_, b)| *b == b'\n').map(|(i, _)| i as u32 + 1);
        out.lines = std::iter::once(0).chain(ends).filter(|at| (*at as usize) < out.text.len()).collect();
        let line = |at: u32| out.lines.partition_point(|start| *start <= at).saturating_sub(1) as u32;
        out.moves = moves.into_iter().map(line).collect();
        out
    }

    /// Writes the file, unless this is one that was opened. It is either complete or not there. Returns where it is, which
    /// scripts for finished files may change.
    pub fn save(
        &self,
        thumbnails: &str,
        path: &Path,
        scripting: &Scripting,
        ctx: &JobCtx,
    ) -> Result<PathBuf, EngineError> {
        let Source::Print(print) = &self.source else {
            return Err(EngineError::Other(
                "This file was opened, not sliced. There is nothing to export.".into(),
            ));
        };
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        // In the same folder, so that moving it cannot fail halfway.
        let partial = path.with_file_name(format!(".{name}.{}.part", std::process::id()));
        let failed = |source: io::Error| match ctx.check() {
            Err(cancelled) => EngineError::Cancelled(cancelled),
            Ok(()) => EngineError::Write { path: path.into(), source },
        };
        let result = (|| {
            let file = Watched { out: File::create(&partial).map_err(failed)?, ctx };
            let mut out = BufWriter::with_capacity(1 << 20, file);
            print.write(thumbnails, &mut out).map_err(failed)?;
            out.into_inner().map_err(|e| failed(e.into_error()))?;
            let mut path = path.to_owned();
            if let Scripting::Run(approval) = scripting {
                if !Scripts::of(&print.settings).is_empty() {
                    ctx.progress(0.9, "Running scripts");
                }
                let destination = Destination::File(std::path::absolute(&path).map_err(failed)?);
                let destination = post_process(&partial, &print.settings, approval, destination);
                if let Destination::File(to) = destination.map_err(|e| EngineError::Other(e.to_string()))? {
                    path = to;
                }
            }
            std::fs::rename(&partial, &path).map_err(failed)?;
            Ok(path)
        })();
        if result.is_err() {
            _ = std::fs::remove_file(&partial);
        }
        result
    }

    /// The commands that its settings want to run on the finished file.
    pub fn scripts(&self) -> Option<Scripts> {
        Some(Scripts::of(&self.print()?.settings))
    }

    /// The settings it was made with. Files of other programs may not have them.
    pub fn settings(&self) -> Option<&DynamicConfig> {
        match &self.source {
            Source::Print(print) => Some(&print.settings),
            Source::File(viewed) => viewed.file.probe.config.as_ref(),
        }
    }

    pub fn print(&self) -> Option<&Arc<Print>> {
        match &self.source {
            Source::Print(print) => Some(print),
            Source::File(_) => None,
        }
    }
}

/// What becomes of the commands when a file is written.
#[derive(Clone, Debug)]
pub enum Scripting {
    Run(Approval),
    /// Write the file as if there were none.
    Skip,
}

/// Stops writing when the job is cancelled.
struct Watched<'a> {
    out: File,
    ctx: &'a JobCtx,
}

impl Write for Watched<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.ctx.check().map_err(io::Error::other)?;
        self.out.write(data)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}
