//! Pictures of one layer: both prints on top of each other, or one print coloured by feature.

use std::fmt::Write as _;
use std::fs::File;
use std::io::BufWriter;
use std::path::Path;

use anyhow::{Context, Result};

use crate::gcode::{Extrusion, Point, Print};
use crate::raster::{Bitmap, Bounds};

const BOTH: [u8; 3] = [205, 205, 205];
const REFERENCE: [u8; 3] = [220, 40, 40];
const CANDIDATE: [u8; 3] = [30, 90, 230];
const PALETTE: [[u8; 3]; 12] = [
    [230, 120, 30],
    [250, 200, 60],
    [170, 50, 50],
    [120, 80, 200],
    [220, 80, 90],
    [80, 140, 80],
    [70, 110, 190],
    [70, 200, 200],
    [160, 160, 60],
    [200, 100, 180],
    [100, 100, 100],
    [60, 60, 160],
];

pub struct View<'a> {
    pub reference: &'a Print,
    pub candidate: Option<&'a Print>,
    /// Layer index in each print.
    pub layers: (usize, usize),
    pub feature: Option<&'a str>,
    /// Pixels per millimetre.
    pub scale: f64,
}

impl View<'_> {
    fn moves<'p>(&self, print: &'p Print, layer: usize) -> Vec<&'p Extrusion> {
        let wanted =
            |e: &&Extrusion| self.feature.is_none_or(|f| print.feature(e.feature).eq_ignore_ascii_case(f));
        print.layers.get(layer).map(|l| l.extrusions.iter().filter(wanted).collect()).unwrap_or_default()
    }

    fn sides(&self) -> Result<(Vec<&Extrusion>, Vec<&Extrusion>, Bounds)> {
        let a = self.moves(self.reference, self.layers.0);
        let b = self.candidate.map(|print| self.moves(print, self.layers.1)).unwrap_or_default();
        let bounds = Bounds::of(a.iter().chain(&b).copied()).context("nothing is extruded there")?;
        Ok((a, b, bounds))
    }

    /// Grey where both extrude, red where only the reference does, blue where only the candidate does.
    pub fn write_png(&self, path: &Path) -> Result<()> {
        let (a, b, bounds) = self.sides()?;
        let blank = Bitmap::new(bounds, 1.0 / self.scale);
        let (width, height) = (blank.width, blank.height);
        let mut pixels = vec![255u8; width * height * 3];
        let mut paint = |test: &dyn Fn(usize, usize) -> Option<[u8; 3]>| {
            for y in 0..height {
                for x in 0..width {
                    if let Some(color) = test(x, y) {
                        // Image rows go down, the bed's Y goes up.
                        let at = ((height - 1 - y) * width + x) * 3;
                        pixels[at..at + 3].copy_from_slice(&color);
                    }
                }
            }
        };
        if self.candidate.is_some() {
            let (mut ma, mut mb) = (blank.clone(), blank);
            a.iter().for_each(|e| ma.draw(e));
            b.iter().for_each(|e| mb.draw(e));
            paint(&|x, y| match (ma.get(x, y), mb.get(x, y)) {
                (true, true) => Some(BOTH),
                (true, false) => Some(REFERENCE),
                (false, true) => Some(CANDIDATE),
                (false, false) => None,
            });
        } else {
            for (feature, color) in PALETTE.iter().cycle().enumerate().take(self.reference.features.len()) {
                let mut map = blank.clone();
                a.iter().filter(|e| e.feature as usize == feature).for_each(|e| {
                    // Leave a gap between neighbouring lines so they can be told apart.
                    map.draw(&Extrusion { width: e.width * 0.8, ..**e });
                });
                paint(&|x, y| map.get(x, y).then_some(*color));
            }
        }
        let file = BufWriter::new(File::create(path)?);
        let mut encoder = png::Encoder::new(file, width as u32, height as u32);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header()?.write_image_data(&pixels)?;
        Ok(())
    }

    /// Real paths with their widths; hover a path to see its feature, width, speed and volume.
    pub fn write_svg(&self, path: &Path) -> Result<()> {
        let (a, b, bounds) = self.sides()?;
        let (w, h) = (bounds.max.x - bounds.min.x, bounds.max.y - bounds.min.y);
        let mut svg = String::new();
        writeln!(
            svg,
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w:.3} {h:.3}" width="{:.0}" height="{:.0}" style="background:white">
<style>path{{fill:none;stroke-linecap:round;stroke-linejoin:round}} g{{mix-blend-mode:multiply}} circle{{fill:black}}</style>"#,
            w * self.scale,
            h * self.scale
        )?;
        let color = |c: [u8; 3]| format!("rgb({},{},{})", c[0], c[1], c[2]);
        let single = self.candidate.is_none();
        let sides = [
            ("reference", self.reference, a, REFERENCE),
            ("rslicer", self.candidate.unwrap_or(self.reference), b, CANDIDATE),
        ];
        for (name, print, moves, side_color) in sides {
            writeln!(svg, r#"<g id="{name}" opacity="0.55" stroke="{}">"#, color(side_color))?;
            for run in paths(&moves) {
                let (first, state) = (run[0], run[0].state);
                let at = |p: Point| format!("{:.3} {:.3}", p.x - bounds.min.x, bounds.max.y - p.y);
                let mut d = format!("M{}", at(first.from));
                run.iter().for_each(|e| {
                    let _ = write!(d, "L{}", at(e.to));
                });
                let stroke = if single {
                    format!(r#" stroke="{}""#, color(PALETTE[first.feature as usize % PALETTE.len()]))
                } else {
                    String::new()
                };
                let volume: f64 = run.iter().map(|e| e.volume).sum();
                writeln!(
                    svg,
                    r#"<path d="{d}" stroke-width="{:.3}"{stroke}><title>{name}: {}, width {:.3}, {:.0} mm/s, accel {:.0}, {volume:.3} mm³</title></path>"#,
                    first.width,
                    print.feature(first.feature),
                    first.width,
                    state.speed,
                    state.accel
                )?;
                if first.starts_path {
                    let p = first.from;
                    let (x, y) = (p.x - bounds.min.x, bounds.max.y - p.y);
                    writeln!(svg, r#"<circle cx="{x:.3}" cy="{y:.3}" r="0.05"/>"#)?;
                }
            }
            writeln!(svg, "</g>")?;
        }
        svg.push_str("</svg>\n");
        std::fs::write(path, svg)?;
        Ok(())
    }
}

/// Splits moves into connected runs of one feature, width and speed.
fn paths<'a>(moves: &[&'a Extrusion]) -> Vec<Vec<&'a Extrusion>> {
    let mut runs: Vec<Vec<&Extrusion>> = Vec::new();
    for &e in moves {
        let continues = runs.last().and_then(|r| r.last()).is_some_and(|last| {
            !e.starts_path
                && last.to == e.from
                && last.feature == e.feature
                && last.state.speed == e.state.speed
                && (last.width - e.width).abs() < 0.01
        });
        match runs.last_mut() {
            Some(run) if continues => run.push(e),
            _ => runs.push(vec![e]),
        }
    }
    runs
}
