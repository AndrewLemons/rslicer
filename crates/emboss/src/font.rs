use std::path::{Path, PathBuf};
use std::sync::Arc;

use rslicer_geometry::glam::DVec2;
use serde::{Deserialize, Serialize};
use skrifa::raw::types::NameId;
use skrifa::{DrawMemory, GlyphId, ScalerFont, Tag};

use crate::EmbossError;
use crate::outline::Outline;

/// The bytes of a font file, usually mapped into memory.
pub type FontData = Arc<dyn AsRef<[u8]> + Send + Sync>;

/// A position on one axis of a variable font, such as `wght` 700.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Variation {
    pub axis: String,
    pub value: f32,
}

/// A font ready to draw with. Clones share everything.
#[derive(Clone)]
pub struct Font(Arc<Inner>);

struct Inner {
    face: skrifa::Font,
    scaler: ScalerFont,
    path: Option<PathBuf>,
    index: u32,
    variations: Vec<Variation>,
    metrics: Metrics,
}

/// The largest font file, in bytes. Collections for Chinese, Japanese and Korean have up to 200 MB.
const MAX_FILE: u64 = 512 << 20;

/// Reads a font file. Pipes and devices are refused, as they may never end.
pub(crate) fn read(path: &Path) -> Result<Vec<u8>, EmbossError> {
    let read = || {
        let about = std::fs::metadata(path)?;
        match () {
            () if !about.is_file() => Err(std::io::Error::other("this is not a file")),
            () if about.len() > MAX_FILE => Err(std::io::ErrorKind::FileTooLarge.into()),
            () => std::fs::read(path),
        }
    };
    read().map_err(|source| EmbossError::FontFile { path: path.to_owned(), source })
}

/// Vertical measures of a font, in font units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    pub units_per_em: f64,
    pub ascent: f64,
    /// Below the baseline, so negative.
    pub descent: f64,
    pub line_gap: f64,
}

impl Font {
    /// Reads the font at `index` of a font file or collection. Variable fonts take their default instance on the axes that
    /// `variations` does not name.
    pub fn new(data: FontData, index: u32, variations: &[Variation]) -> Result<Self, EmbossError> {
        Self::load(data, None, index, variations)
    }

    pub fn open(path: &Path, index: u32, variations: &[Variation]) -> Result<Self, EmbossError> {
        Self::load(Arc::new(read(path)?), Some(path.to_owned()), index, variations)
    }

    pub(crate) fn load(
        data: FontData,
        path: Option<PathBuf>,
        index: u32,
        variations: &[Variation],
    ) -> Result<Self, EmbossError> {
        let face = skrifa::Font::new(data, index).ok_or(EmbossError::BadFont)?;
        Self::from_face(face, path, index, variations)
    }

    /// The same font with other settings on the axes of variation.
    pub fn with_variations(&self, variations: &[Variation]) -> Result<Self, EmbossError> {
        Self::from_face(self.0.face.default_instance(), self.0.path.clone(), self.0.index, variations)
    }

    fn from_face(
        mut face: skrifa::Font,
        path: Option<PathBuf>,
        index: u32,
        variations: &[Variation],
    ) -> Result<Self, EmbossError> {
        if !variations.is_empty() {
            let settings = variations.iter().filter_map(|v| Some((tag(&v.axis)?, v.value)));
            face = face.instance_builder().variations(settings).build();
        }
        let global = face.metrics();
        // Orca: Emboss.cpp::load_font_info takes the values of the hhea table (stbtt_GetFontVMetrics).
        let line = global.hhea_line.or(global.typo_line).unwrap_or_default();
        let metrics = Metrics {
            units_per_em: f64::from(face.units_per_em()),
            ascent: line.ascender.to_f64(),
            descent: line.descender.to_f64(),
            line_gap: line.line_gap.to_f64(),
        };
        if metrics.units_per_em <= 0.0 || face.num_glyphs() == 0 {
            return Err(EmbossError::BadFont);
        }
        let scaler = ScalerFont::unhinted(face.clone(), None);
        // Bitmap fonts have nothing to extrude.
        if scaler.outline_source().is_none() {
            return Err(EmbossError::BadFont);
        }
        Ok(Self(Arc::new(Inner { face, scaler, path, index, variations: variations.to_vec(), metrics })))
    }

    pub fn metrics(&self) -> Metrics {
        self.0.metrics
    }

    /// The file it came from, unless it was given as data.
    pub fn path(&self) -> Option<&Path> {
        self.0.path.as_deref()
    }

    /// The position in a font collection.
    pub fn index(&self) -> u32 {
        self.0.index
    }

    pub fn variations(&self) -> &[Variation] {
        &self.0.variations
    }

    pub fn family(&self) -> Option<String> {
        self.name(NameId::TYPOGRAPHIC_FAMILY_NAME).or_else(|| self.name(NameId::FAMILY_NAME))
    }

    /// The name of the style within the family, such as "Bold Italic". For variable fonts that of the default instance.
    pub fn style(&self) -> Option<String> {
        self.name(NameId::TYPOGRAPHIC_SUBFAMILY_NAME).or_else(|| self.name(NameId::SUBFAMILY_NAME))
    }

    pub fn postscript_name(&self) -> Option<String> {
        self.name(NameId::POSTSCRIPT_NAME)
    }

    /// Whether the font can draw `c`.
    pub fn has(&self, c: char) -> bool {
        self.glyph(c).is_some()
    }

    pub(crate) fn name(&self, id: NameId) -> Option<String> {
        let name = self.0.face.names().get(id)?.english_or_first()?.name().to_string();
        (!name.is_empty()).then_some(name)
    }

    pub(crate) fn face(&self) -> &skrifa::Font {
        &self.0.face
    }

    pub(crate) fn glyph(&self, c: char) -> Option<GlyphId> {
        self.0.face.charmap().map_unicode(c).filter(|&glyph| glyph != GlyphId::NOTDEF)
    }

    pub(crate) fn advance(&self, glyph: GlyphId) -> f64 {
        f64::from(self.0.face.glyph_metrics().h_advance(glyph))
    }

    /// Adds a glyph with its origin at `at`, all in font units. Glyphs without a shape, like spaces, add nothing.
    pub(crate) fn draw(&self, glyph: GlyphId, at: DVec2, outline: &mut Outline) {
        let Some(shape) = self.0.scaler.outline(glyph) else { return };
        outline.move_origin(at);
        if let Err(error) = shape.draw(DrawMemory::Scratch, outline) {
            tracing::warn!(glyph = glyph.to_u32(), %error, "cannot draw a glyph");
        }
        outline.finish_contour();
    }
}

impl std::fmt::Debug for Font {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Font")
            .field("family", &self.family())
            .field("style", &self.style())
            .field("path", &self.0.path)
            .field("index", &self.0.index)
            .field("variations", &self.0.variations)
            .finish()
    }
}

pub(crate) fn tag(axis: &str) -> Option<Tag> {
    Tag::new_checked(axis.as_bytes()).ok()
}
