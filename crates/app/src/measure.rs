//! `rslicer --measure [model.stl]`: prints launch time, memory and frame times, for the budgets in `docs/ARCHITECTURE.md`.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rslicer_app::app::App;
use rslicer_app::state::command::Command;

const FRAMES: usize = 240;

pub struct Measure {
    app: App,
    started: Instant,
    stage: Stage,
}

enum Stage {
    Launching(u32),
    Calming(Instant),
    /// Waiting for calm; holds the redraw count and when it was taken.
    Idle(u64, u32, Instant),
    Loading,
    Slicing,
    Orbiting(Vec<Duration>, Instant),
    Done,
}

impl Measure {
    pub fn new(app: App, started: Instant) -> Self {
        Self { app, started, stage: Stage::Launching(0) }
    }

    fn report_memory(&mut self, when: &str) {
        let rss = std::process::Command::new("ps")
            .args(["-o", "rss=", "-p", &std::process::id().to_string()])
            .output()
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok()?.trim().parse::<f64>().ok());
        let gpu = self.app.shell.viewport().gpu_memory() as f64 / 1e6;
        println!(
            "{when}: resident {:.0} MB, own GPU resources {gpu:.0} MB",
            rss.unwrap_or(0.0) * 1024.0 / 1e6
        );
    }
}

impl eframe::App for Measure {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let begun = Instant::now();
        self.app.ui(ui, frame);
        let spent = begun.elapsed();
        let settled = self.app.shell.workspace.is_idle() && self.app.shell.viewport().is_settled();
        match &mut self.stage {
            Stage::Launching(0) => {
                println!("first frame built {:.0} ms after main", self.started.elapsed().as_secs_f64() * 1e3);
                self.stage = Stage::Launching(1);
                ctx.request_repaint();
            }
            // The second frame can only begin once the first is on its way to the screen.
            Stage::Launching(_) => {
                println!(
                    "first frame presented {:.0} ms after main",
                    self.started.elapsed().as_secs_f64() * 1e3
                );
                // Set by the caller to include the time the system takes to start the process.
                let spawned = std::env::var("RSLICER_SPAWNED_AT").ok().and_then(|t| t.parse::<f64>().ok());
                if let (Some(spawned), Ok(now)) = (spawned, SystemTime::now().duration_since(UNIX_EPOCH)) {
                    println!(
                        "and {:.0} ms after the process was asked for",
                        (now.as_secs_f64() - spawned) * 1e3
                    );
                }
                self.stage = Stage::Loading;
                ctx.request_repaint();
            }
            Stage::Loading if settled => {
                println!("viewport ready {:.0} ms after main", self.started.elapsed().as_secs_f64() * 1e3);
                self.stage = Stage::Calming(Instant::now());
                ctx.request_repaint();
            }
            // The last things fade in.
            Stage::Calming(since) => {
                let left = Duration::from_millis(500).saturating_sub(since.elapsed());
                if left.is_zero() {
                    self.stage = Stage::Idle(self.app.shell.viewport().redraws(), 0, Instant::now());
                    ctx.request_repaint_after(Duration::from_secs(3));
                } else {
                    ctx.request_repaint_after(left);
                }
            }
            Stage::Idle(redraws, frames, since) => {
                *frames += 1;
                let (redraws, frames, waited) = (*redraws, *frames, since.elapsed());
                if waited < Duration::from_secs(3) {
                    ctx.request_repaint_after(Duration::from_secs(3) - waited);
                    return;
                }
                println!(
                    "idle for 3 s: {frames} frames, {} scene redraws",
                    self.app.shell.viewport().redraws() - redraws
                );
                self.report_memory("idle");
                if self.app.shell.workspace.document().objects.is_empty() {
                    self.stage = Stage::Done;
                } else {
                    self.app.shell.workspace.run(Command::Slice);
                    self.stage = Stage::Slicing;
                }
                ctx.request_repaint();
            }
            Stage::Slicing if settled => {
                let plate = self.app.shell.workspace.plate();
                let Some(result) = self.app.shell.workspace.result(plate) else {
                    println!("this model cannot be sliced");
                    self.stage = Stage::Done;
                    return ctx.request_repaint();
                };
                let path = result.sliced.toolpath.clone();
                println!("toolpath: {} moves, {:.0} MB", path.len(), path.memory() as f64 / 1e6);
                self.report_memory("sliced");
                self.stage = Stage::Orbiting(Vec::new(), Instant::now());
                ctx.request_repaint();
            }
            Stage::Orbiting(times, last) => {
                times.push(last.elapsed());
                *last = Instant::now();
                self.app.shell.viewport().orbit(4.0);
                if times.len() == FRAMES {
                    times.sort_unstable();
                    let ms = |at: usize| times[at].as_secs_f64() * 1e3;
                    // From one frame on the screen to the next, so in steps of the display's own time: twice as long is one frame
                    // missed, not one that took so long. `cargo run --release -p rslicer-render --example bench` times the work.
                    println!(
                        "orbiting, between frames on the display: median {:.1} ms, 99th percentile {:.1} ms per frame; last one spent {:.1} ms on the CPU",
                        ms(FRAMES / 2),
                        ms(FRAMES * 99 / 100),
                        spent.as_secs_f64() * 1e3
                    );
                    self.report_memory("orbiting");
                    self.stage = Stage::Done;
                }
                ctx.request_repaint();
            }
            // Closing the window would ask what to do with the model.
            Stage::Done => std::process::exit(0),
            Stage::Loading | Stage::Slicing => ctx.request_repaint_after(Duration::from_millis(20)),
        }
    }
}
