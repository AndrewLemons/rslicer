//! Shows on the terminal how far slicing is.

use std::io::{IsTerminal, Write};
use std::sync::Mutex;

use rslicer_config::Step;
use rslicer_engine::Observer;

/// Draws a bar on standard error, if that is a terminal.
pub struct Bar {
    /// What is drawn, in percent.
    drawn: Option<Mutex<Option<u32>>>,
}

const WIDTH: usize = 30;

impl Bar {
    pub fn new() -> Self {
        Self { drawn: std::io::stderr().is_terminal().then(Mutex::default) }
    }

    pub fn clear(&self) {
        if let Some(drawn) = &self.drawn
            && let Ok(mut drawn) = drawn.lock()
            && drawn.take().is_some()
        {
            eprint!("\r\x1b[K");
        }
    }
}

impl Observer for Bar {
    fn progress(&self, step: Step, total: f32) {
        // Threads that find it locked have nothing newer to say.
        let Some(Ok(mut drawn)) = self.drawn.as_ref().map(Mutex::try_lock) else { return };
        let percent = (total * 100.0) as u32;
        if drawn.is_some_and(|d| d >= percent) {
            return;
        }
        *drawn = Some(percent);
        let full = WIDTH * percent as usize / 100;
        let (done, left) = ("━".repeat(full), " ".repeat(WIDTH - full));
        let mut out = std::io::stderr().lock();
        let _ = write!(out, "\r\x1b[K{done}{left} {percent:3}%  {}", name(step));
        let _ = out.flush();
    }
}

pub fn name(step: Step) -> &'static str {
    match step {
        Step::Slice => "slices",
        Step::Walls => "walls",
        Step::Shells => "shells",
        Step::Infill => "infill",
        Step::Support => "support",
        Step::Tools => "tools",
        Step::SkirtBrim => "skirt and brim",
        Step::Gcode => "G-code",
    }
}
