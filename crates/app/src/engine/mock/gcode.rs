use std::io::Write;
use std::ops::Range;
use std::sync::Arc;

use rslicer_render::{Kind, Toolpath};

use crate::engine::{Gcode, GcodeError, JobCtx};

/// Writes each line from the toolpath when asked: a header, then one comment per layer and one line per move.
pub struct MockGcode {
    pub header: Vec<String>,
    pub path: Arc<Toolpath>,
}

impl MockGcode {
    fn line(&self, index: usize) -> String {
        if let Some(line) = self.header.get(index) {
            return line.clone();
        }
        let body = index - self.header.len();
        let layers = self.path.layers();
        // Each earlier layer adds one comment line before its moves.
        let mut layer = 0;
        let (mut low, mut high) = (0, layers.len());
        while low < high {
            let middle = (low + high) / 2;
            if layers[middle].first as usize + middle <= body {
                (layer, low) = (middle, middle + 1);
            } else {
                high = middle;
            }
        }
        let first = layers[layer].first as usize + layer;
        if body == first {
            return format!("; layer {} at {:.2} mm", layer + 1, layers[layer].z);
        }
        let at = body - layer - 1;
        let Some((m, _)) = self.path.get(at) else { return String::new() };
        let (x, y, z) = (m.to.x, m.to.y, m.to.z);
        let feed = m.speed * 60.0;
        match m.kind {
            Kind::Extrude => {
                let from = if at == 0 { m.to } else { self.path.position(at - 1).unwrap_or(m.to) };
                let area = (m.width - m.height).max(0.0) * m.height
                    + std::f32::consts::FRAC_PI_4 * m.height * m.height;
                let filament = from.distance(m.to) * area / 2.405;
                format!("G1 X{x:.3} Y{y:.3} E{filament:.5} F{feed:.0}")
            }
            Kind::Travel | Kind::Wipe => format!("G0 X{x:.3} Y{y:.3} Z{z:.2} F{feed:.0}"),
            Kind::Retract => "G1 E-0.8 F1800 ; retract".into(),
            Kind::Unretract => "G1 E0.8 F1800 ; unretract".into(),
            Kind::ToolChange => "; tool change".into(),
            Kind::Pause => "M600 ; pause".into(),
            Kind::ColorChange => "M600 ; colour change".into(),
            Kind::Seam => "; seam".into(),
            Kind::CustomGcode => "; custom".into(),
        }
    }
}

impl Gcode for MockGcode {
    fn line_count(&self) -> usize {
        self.header.len() + self.path.len() + self.path.layers().len()
    }

    fn line_of_move(&self, index: usize) -> usize {
        let layer = self.path.layers().partition_point(|l| l.first as usize <= index);
        self.header.len() + index + layer
    }

    fn lines(&self, range: Range<usize>) -> Vec<String> {
        (range.start..range.end.min(self.line_count())).map(|i| self.line(i)).collect()
    }

    fn write(&self, out: &mut dyn Write, ctx: &JobCtx) -> Result<(), GcodeError> {
        let count = self.line_count();
        for i in 0..count {
            if i % 10_000 == 0 {
                ctx.check()?;
                ctx.progress(i as f32 / count as f32, "Writing");
            }
            writeln!(out, "{}", self.line(i))?;
        }
        Ok(())
    }
}
