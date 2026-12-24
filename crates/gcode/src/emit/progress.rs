//! `M73`: how much of the print is done, and how long the rest takes.

use std::fmt::Write;

use crate::LayerTimes;

/// Seconds since the start, in normal and silent mode.
pub(super) type Clock = [f64; 2];

pub(super) struct Progress {
    /// For normal and silent mode, those that are to be written.
    modes: [Option<Mode>; 2],
}

#[derive(Default)]
struct Mode {
    total: f64,
    /// Times at which the print stops for the user.
    stops: Vec<f64>,
}

/// Percent done, and minutes to the end and to the next stop.
type Shown = (u32, u32, Option<u32>);

fn minutes(seconds: f64) -> u32 {
    ((seconds + 0.5) / 60.0).max(0.0) as u32
}

impl Progress {
    /// `None` for a mode without estimate.
    pub fn new(totals: [Option<f64>; 2], stops: &[Clock]) -> Self {
        let mode =
            |i: usize| totals[i].map(|total| Mode { total, stops: stops.iter().map(|s| s[i]).collect() });
        Self { modes: [mode(0), mode(1)] }
    }

    fn shown(&self, mode: usize, at: f64) -> Option<Shown> {
        let mode = self.modes[mode].as_ref()?;
        // Printers take 100 % for the end.
        let percent = if mode.total > 0.0 { (100.0 * at / mode.total).min(99.0) as u32 } else { 0 };
        let next = mode.stops.partition_point(|s| *s <= at);
        Some((percent, minutes(mode.total - at), mode.stops.get(next).map(|s| minutes(s - at))))
    }

    pub fn start(&self, out: &mut String) {
        for mode in 0..2 {
            if let Some(shown) = self.shown(mode, 0.0) {
                write(mode, None, shown, out);
            }
        }
    }

    pub fn end(&self, out: &mut String) {
        for (mode, _) in self.modes.iter().enumerate().filter(|(_, m)| m.is_some()) {
            write(mode, None, (100, 0, None), out);
        }
    }
}

// Orca: GCodeProcessor.cpp::GCodeProcessor::run_post_process
fn write(mode: usize, old: Option<Shown>, new: Shown, out: &mut String) {
    let [percent, rest, stop] = [["P", "R", "C"], ["Q", "S", "D"]][mode];
    if old.is_none_or(|old| (old.0, old.1) != (new.0, new.1)) {
        let _ = writeln!(out, "M73 {percent}{} {rest}{}", new.0, new.1);
    }
    if let Some(minutes) = new.2
        && old.is_none_or(|old| old.2 != new.2)
    {
        let _ = writeln!(out, "M73 {stop}{minutes}");
    }
}

/// Follows the time within a layer.
pub(super) struct Meter<'a> {
    progress: &'a Progress,
    times: &'a LayerTimes,
    clock: Clock,
    shown: [Option<Shown>; 2],
}

impl<'a> Meter<'a> {
    pub fn new(progress: &'a Progress, clock: Clock, times: &'a LayerTimes) -> Self {
        let shown = [0, 1].map(|mode| progress.shown(mode, clock[mode]));
        Self { progress, times, clock, shown }
    }

    #[inline]
    pub fn advance(&mut self, op: usize) {
        self.clock[0] += f64::from(self.times.normal[op]);
        self.clock[1] += self.times.silent.get(op).copied().map_or(0.0, f64::from);
    }

    #[inline]
    pub fn write(&mut self, out: &mut String) {
        for mode in 0..2 {
            let new = self.progress.shown(mode, self.clock[mode]);
            if new != self.shown[mode]
                && let Some(shown) = new
            {
                write(mode, self.shown[mode], shown, out);
                self.shown[mode] = new;
            }
        }
    }
}
