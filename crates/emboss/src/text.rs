//! Text to outlines.

use std::ops::Range;

use harfrust::{Buffer, Direction, Feature, GlyphId, ShapeOptions, ShaperFont, Tag, shape};
use rslicer_geometry::glam::DVec2;
use rslicer_geometry::{AreaOps, FillRule, MITER, Rect, Workspace};
use serde::{Deserialize, Serialize};
use unicode_bidi::BidiInfo;
use unicode_script::{Script, UnicodeScript};

use crate::outline::Outline;
use crate::{Drawing, EmbossError, Font, Piece};

/// How to set a text. The defaults are those of a new text.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TextStyle {
    /// The size of the em square in mm.
    pub size: f64,
    /// Space added after each character, in font units.
    pub char_gap: i32,
    /// Space added between the lines, in font units.
    pub line_gap: i32,
    /// Grows the outlines by this many font units at a size of 1 mm, whatever the actual size. Negative values make the
    /// letters thinner.
    pub boldness: f64,
    /// How far the letters lean to the right for each unit of height.
    pub skew: f64,
    pub horizontal: Horizontal,
    pub vertical: Vertical,
    pub shaping: Shaping,
}

/// Which side of the lines is in line, and where the origin is between left and right.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Horizontal {
    Left,
    #[default]
    Center,
    Right,
}

/// Where the origin is between the top and the bottom of the text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Vertical {
    Top,
    #[default]
    Center,
    Bottom,
}

/// How characters become glyphs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shaping {
    /// One glyph for each character, side by side from left to right. This is what the reference does, so texts from its
    /// projects keep their look.
    Plain,
    /// By the rules of the font and the script: joined Arabic, reordered Devanagari, accents in place, right to left where
    /// needed.
    Full { kerning: bool, ligatures: bool },
}

impl Default for Shaping {
    fn default() -> Self {
        Self::Full { kerning: true, ligatures: true }
    }
}

impl Default for TextStyle {
    fn default() -> Self {
        Self {
            size: 10.0,
            char_gap: 0,
            line_gap: 0,
            boldness: 0.0,
            skew: 0.0,
            horizontal: Horizontal::default(),
            vertical: Vertical::default(),
            shaping: Shaping::default(),
        }
    }
}

/// A text as outlines, one piece for each letter or ligature.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextDrawing {
    pub drawing: Drawing,
    /// The characters the font lacks, each once. They are left out of the drawing.
    pub missing: Vec<char>,
}

/// How far outlines may be from the true curves by default, in mm. (Orca: 0.0125 mm times the ascent of the font.)
pub const TEXT_TOLERANCE: f64 = 0.0115;

struct Glyph {
    id: GlyphId,
    at: DVec2,
    /// Glyphs with the same number belong together.
    cluster: u32,
}

/// The longest text. It would cover the largest printer.
pub(crate) const MAX_CHARS: usize = 10_000;

/// Sets a text. The baseline of the first line and the start of each line are at the origin before alignment.
///
/// `tolerance` is how far the outlines may be from the true curves, in mm. Divide [`TEXT_TOLERANCE`] by the scale if the
/// placement enlarges the text much.
// Orca: Emboss.cpp::text2vshapes, align_shape, get_align_y_offset
pub fn lay_out(
    font: &Font,
    text: &str,
    style: &TextStyle,
    tolerance: f64,
) -> Result<TextDrawing, EmbossError> {
    if text.len() > MAX_CHARS && text.chars().count() > MAX_CHARS {
        return Err(EmbossError::TextTooLong);
    }
    let metrics = font.metrics();
    let scale = style.size / metrics.units_per_em;
    if !(scale.is_finite() && scale > 0.0) {
        return Ok(TextDrawing::default());
    }
    let line_height = metrics.ascent - metrics.descent + metrics.line_gap + f64::from(style.line_gap);
    let boldness = style.boldness / metrics.units_per_em * rslicer_geometry::UNITS_PER_MM;
    let mut missing = Vec::new();
    let mut outline = Outline::new(tolerance.max(1e-4) / scale);
    let mut workspace = Workspace::default();
    let mut pieces: Vec<Piece> = Vec::new();
    let text = text.replace('\r', "").replace('\t', "    ");
    let mut line_count = 0;
    for (index, line) in text.split('\n').enumerate() {
        line_count += 1;
        let baseline = -line_height * index as f64;
        let glyphs = match style.shaping {
            Shaping::Plain => plain(font, line, style.char_gap, &mut missing),
            Shaping::Full { kerning, ligatures } => {
                shaped(font, line, style.char_gap, kerning, ligatures, &mut missing)
            }
        };
        for cluster in glyphs.chunk_by(|a, b| a.cluster == b.cluster) {
            for glyph in cluster {
                font.draw(glyph.id, glyph.at, &mut outline);
            }
            let place = |p: DVec2| DVec2::new(p.x + p.y * style.skew, p.y + baseline) * scale;
            let mut area = outline.take_area(FillRule::NonZero, &mut workspace, place);
            if boldness.abs() >= 1.0 {
                area = area.offset_with(boldness, MITER);
            }
            if !area.is_empty() {
                pieces.push(Piece { area, line: index as u32 });
            }
        }
    }
    let above = line_height * f64::from(line_count - 1);
    let shift = scale
        * match style.vertical {
            Vertical::Top => -metrics.ascent,
            Vertical::Center => -metrics.ascent / 3.0 + above / 2.0,
            Vertical::Bottom => above,
        };
    align(&mut pieces, style.horizontal, shift);
    // The middle of the small letters.
    let middle = |i: i32| style.size / 3.0 + shift - line_height * f64::from(i) * scale;
    Ok(TextDrawing { drawing: Drawing { pieces, lines: (0..line_count).map(middle).collect() }, missing })
}

fn align(pieces: &mut [Piece], horizontal: Horizontal, up: f64) {
    let bounds = |pieces: &[Piece]| pieces.iter().map(|p| p.area.bounds()).fold(Rect::EMPTY, Rect::union);
    let whole = bounds(pieces);
    let width = |r: Rect| r.size().x as f64;
    for line in pieces.chunk_by_mut(|a, b| a.line == b.line) {
        let slack = width(whole) - width(bounds(line));
        let right = match horizontal {
            Horizontal::Left => 0.0,
            Horizontal::Center => slack / 2.0 - (whole.min.as_f64().x + whole.max.as_f64().x) / 2.0,
            Horizontal::Right => slack - whole.max.as_f64().x,
        };
        let by = rslicer_geometry::Vector::from_f64(DVec2::new(right, up * rslicer_geometry::UNITS_PER_MM));
        line.iter_mut().for_each(|p| p.area.translate(by));
    }
}

fn note_missing(missing: &mut Vec<char>, c: char) {
    let invisible = c.is_control() || c.is_whitespace() || matches!(c, '\u{200b}'..='\u{200f}' | '\u{feff}');
    if !invisible && !missing.contains(&c) {
        missing.push(c);
    }
}

// Orca: Emboss.cpp::letter2shapes
fn plain(font: &Font, line: &str, gap: i32, missing: &mut Vec<char>) -> Vec<Glyph> {
    let mut x = 0.0;
    let mut glyphs = Vec::new();
    for (index, c) in line.chars().enumerate() {
        let Some(id) = font.glyph(c) else {
            note_missing(missing, c);
            continue;
        };
        glyphs.push(Glyph { id, at: DVec2::new(x, 0.0), cluster: index as u32 });
        x += font.advance(id) + f64::from(gap);
    }
    glyphs
}

fn shaped(
    font: &Font,
    line: &str,
    gap: i32,
    kerning: bool,
    ligatures: bool,
    missing: &mut Vec<char>,
) -> Vec<Glyph> {
    let mut features = Vec::new();
    if !kerning {
        features.push(Feature::new(Tag::new(b"kern"), 0, ..));
    }
    // Letters set apart must not melt into one.
    if !ligatures || gap != 0 {
        features.extend([b"liga", b"clig"].map(|t| Feature::new(Tag::new(t), 0, ..)));
    }
    let shaper = ShaperFont::new(font.face());
    let mut buffer = Buffer::new();
    let mut x = 0.0;
    let mut glyphs: Vec<Glyph> = Vec::new();
    for (range, right_to_left) in runs(line) {
        buffer.clear();
        buffer.push_str(&line[range.clone()]);
        buffer.set_direction(if right_to_left { Direction::RightToLeft } else { Direction::LeftToRight });
        buffer.guess_segment_properties();
        if let Err(error) = shape(&shaper, &mut buffer, ShapeOptions::new().features(&features)) {
            tracing::warn!(%error, "cannot shape a run of text");
            continue;
        }
        for (info, position) in buffer.glyph_infos().iter().zip(buffer.glyph_positions()) {
            let cluster = range.start as u32 + info.cluster;
            if info.glyph_id == 0 {
                // One glyph can stand for several characters, of which only some are missing.
                let rest = &line[cluster as usize..];
                if let Some(c) = rest.chars().next() {
                    note_missing(missing, c);
                }
                continue;
            }
            if glyphs.last().is_some_and(|g| g.cluster != cluster) {
                x += f64::from(gap);
            }
            let at = DVec2::new(x + f64::from(position.x_offset), f64::from(position.y_offset));
            glyphs.push(Glyph { id: GlyphId::new(info.glyph_id), at, cluster });
            x += f64::from(position.x_advance);
        }
    }
    glyphs
}

/// Splits a line into runs of one direction and script, from left to right as they are drawn.
fn runs(line: &str) -> Vec<(Range<usize>, bool)> {
    let bidi = BidiInfo::new(line, None);
    let mut runs = Vec::new();
    for paragraph in &bidi.paragraphs {
        let (levels, visual) = bidi.visual_runs(paragraph, paragraph.range.clone());
        for run in visual {
            let right_to_left = levels[run.start].is_rtl();
            let mut parts = scripts(&line[run.clone()], run.start);
            if right_to_left {
                parts.reverse();
            }
            runs.extend(parts.into_iter().map(|part| (part, right_to_left)));
        }
    }
    runs
}

/// Splits where the script changes. Characters that all scripts share join the text before them.
fn scripts(text: &str, offset: usize) -> Vec<Range<usize>> {
    let mut parts: Vec<Range<usize>> = Vec::new();
    let mut current = None;
    for (at, c) in text.char_indices() {
        let script = Some(c.script()).filter(|s| !matches!(s, Script::Common | Script::Inherited));
        let changes = current.is_some() && script.is_some() && script != current;
        current = script.or(current);
        let end = offset + at + c.len_utf8();
        match parts.last_mut() {
            Some(last) if !changes => last.end = end,
            _ => parts.push(offset + at..end),
        }
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_mixed_text_in_visual_order() {
        let parts = |s: &str| -> Vec<(String, bool)> {
            runs(s).into_iter().map(|(r, rtl)| (s[r].to_owned(), rtl)).collect()
        };
        assert_eq!(parts("ab 12"), [("ab 12".into(), false)]);
        assert_eq!(parts("abжз"), [("ab".into(), false), ("жз".into(), false)]);
        let mixed = parts("ab אב cd");
        assert_eq!(mixed, [("ab ".into(), false), ("אב".into(), true), (" cd".into(), false)]);
        // A line that begins with Hebrew runs from right to left as a whole.
        assert_eq!(parts("אב cd"), [("cd".into(), false), ("אב ".into(), true)]);
        assert!(parts("").is_empty());
    }
}
