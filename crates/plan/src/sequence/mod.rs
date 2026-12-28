//! The order of objects, islands and lines, and the moves that result.
//!
//! [`sequence`] works through the layers of a [`ToolPlan`](crate::tools::ToolPlan) from the bottom up. For some dozens
//! of layers at once, it finds out in parallel what surrounds the lines; then it writes the moves one after the other,
//! as each depends on where the nozzle is and what the machine was told before.

mod filaments;
mod input;
mod layers;
mod lines;
mod picture;
mod schedule;
mod speeds;
mod start;
mod surroundings;
mod tour;
mod tower;
mod writer;

use rslicer_config::keys;
use std::collections::VecDeque;

use rslicer_gcode::Section;
use rslicer_gcode::variables::{PrintVariables, Templates};
use rslicer_print::{FilamentId, Job, SliceError};

pub use input::{Brim, Copy, Input, Object, Skirt};
use layers::Printer;
use schedule::PrintLayer;
use surroundings::Prepared;
use writer::Writer;

use crate::travel::{FilamentMotion, Nozzle};

/// Layers that are worked on at once, for each thread.
const BATCH_PER_THREAD: usize = 4;

/// The stream of a print, layer by layer: a [`Section::Start`], one layer for each height, and a [`Section::End`].
///
/// It is ready for the [stages](rslicer_gcode::stages::Pipeline). After an error it ends.
pub struct Sequence<'a> {
    job: Job,
    input: &'a Input,
    printer: Option<Printer<'a>>,
    layers: Vec<PrintLayer<'a>>,
    next: usize,
    prepared: VecDeque<Prepared>,
    file_start: String,
}

/// Puts everything that a print consists of in order, as a stream of moves.
///
/// Fails right away if there is nothing to print, or nothing on the bed.
// Orca: GCode.cpp::GCode::_do_export
pub fn sequence<'a>(job: &Job, input: &'a Input) -> Result<Sequence<'a>, SliceError> {
    let layers = schedule::schedule(job, input)?;
    let variables = start::variables(input, &layers);
    let filaments = (0..input.tools.filament_count())
        .map(|f| FilamentMotion::new(&input.config, &input.tools, FilamentId::from_index(f)))
        .collect();
    let nozzle = Nozzle::new(&input.config, filaments);
    let file_start = file_start(input, &variables)?;
    let templates = Templates::new(&*input.settings, &input.templates, &variables, 0);
    let mut printer = Printer::new(input, Writer::new(input, nozzle, templates), &layers);
    printer.start(&layers[0], &input.labels())?;
    Ok(Sequence {
        job: job.clone(),
        input,
        printer: Some(printer),
        layers,
        next: 0,
        prepared: VecDeque::new(),
        file_start,
    })
}

fn file_start(input: &Input, variables: &PrintVariables) -> Result<String, SliceError> {
    let templates = Templates::new(&*input.settings, &input.templates, variables, 0);
    let filaments =
        vec![FilamentMotion::new(&input.config, &input.tools, FilamentId(0)); input.tools.filament_count()];
    let mut writer = Writer::new(input, Nozzle::new(&input.config, filaments), templates);
    writer.render(keys::GCODE_FILE_HEADER.id, &input.config.gcode.file_header, &())
}

impl Sequence<'_> {
    /// Layers of the print, without start and end.
    pub fn layer_count(&self) -> usize {
        self.layers.len()
    }

    /// The text for the start of the file, from the template `gcode.file_header`.
    pub fn file_start(&self) -> &str {
        &self.file_start
    }

    fn step(&mut self) -> Result<Option<rslicer_gcode::Layer>, SliceError> {
        self.job.check()?;
        let Some(mut printer) = self.printer.take() else { return Ok(None) };
        let Some(layer) = self.layers.get(self.next) else {
            let last =
                printer.writer.nozzle.next_layer(Section::End, self.next as u32, printer.writer.layer_z, 0.0);
            if self.next == self.layers.len() {
                // The last layer goes out before the end is made.
                printer.finish()?;
                self.next += 1;
                self.printer = Some(printer);
                return Ok(Some(last));
            }
            return Ok(Some(last));
        };
        if self.prepared.is_empty() {
            let batch = rayon::current_num_threads() * BATCH_PER_THREAD;
            let batch = &self.layers[self.next..self.layers.len().min(self.next + batch)];
            let input = self.input;
            use rayon::prelude::*;
            self.prepared = batch.par_iter().map(|l| Prepared::new(input, l)).collect::<Vec<_>>().into();
        }
        let Some(prepared) = self.prepared.pop_front() else { return Ok(None) };
        let (index, z) = (self.next as u32, layer.tools.z);
        printer.ahead = printer.numbers_ahead(layer, &self.layers[self.next + 1..], &self.prepared);
        let before = self.next.checked_sub(1).map(|i| self.layers[i].only);
        if let Some(before) = before
            && before != layer.only
        {
            let objects = self.layers[..self.next].chunk_by(|a, b| a.only == b.only).count();
            printer.next_object(objects, layer)?;
        }
        let done = printer.writer.nozzle.next_layer(Section::Layer, index, z, layer.tools.height as f32);
        printer.layer(layer, &prepared)?;
        self.next += 1;
        self.printer = Some(printer);
        Ok(Some(done))
    }
}

impl Iterator for Sequence<'_> {
    type Item = Result<rslicer_gcode::Layer, SliceError>;

    fn next(&mut self) -> Option<Self::Item> {
        self.step().transpose()
    }
}

#[cfg(test)]
mod tests;
