use std::path::{Path, PathBuf};
use std::sync::Arc;

use fontique::{
    Blob, Collection, CollectionOptions, FontInfo, FontStyle, FontWeight, FontWidth, SourceCache, SourceKind,
};
use skrifa::raw::types::NameId;

use crate::font::tag;
use crate::font_ref::{FontRef, Wanted};
use crate::{EmbossError, Font, FontData, Variation};

/// The fonts of the system and those the user adds, by family.
///
/// Finding the fonts of the system takes a moment, so make one early and off the UI thread. Font files are only mapped into
/// memory once used.
pub struct Fonts {
    collection: Collection,
    sources: SourceCache,
    /// The files the user added.
    added: Vec<PathBuf>,
}

/// One font of a family. Every named instance of a variable font is a face of its own.
#[derive(Clone, Debug)]
pub struct Face {
    pub family: String,
    /// The name of the style, such as "Bold Italic".
    pub style: String,
    /// From 1 to 1000; 400 is regular and 700 bold.
    pub weight: f32,
    pub italic: bool,
    /// Relative to the normal width.
    pub width: f32,
    pub variations: Vec<Variation>,
    postscript_name: Option<String>,
    info: FontInfo,
    /// Whether the font comes from a file of the user, which other programs find by its path only.
    pub(crate) added: bool,
}

/// A font found for a [`FontRef`].
#[derive(Clone, Debug)]
pub struct Found {
    pub font: Font,
    /// Whether it is the font that was asked for. Otherwise it is the most similar one, and the user should know before the
    /// text changes its look.
    pub exact: bool,
}

impl Fonts {
    /// The fonts installed on this computer.
    pub fn system() -> Self {
        Self::with(true)
    }

    pub fn empty() -> Self {
        Self::with(false)
    }

    fn with(system_fonts: bool) -> Self {
        Self {
            collection: Collection::new(CollectionOptions { shared: false, system_fonts }),
            sources: SourceCache::default(),
            added: Vec::new(),
        }
    }

    /// Makes the fonts of a file available and returns their faces.
    pub fn add_file(&mut self, path: &Path) -> Result<Vec<Face>, EmbossError> {
        // Fontique skips files it cannot read, so look for ourselves to tell the user why.
        let data = crate::font::read(path)?;
        let count = skrifa::raw::FileRef::new(&data).map_err(|_| EmbossError::BadFont)?.fonts().count();
        let mut faces: Vec<Face> = Vec::new();
        for index in 0..count as u32 {
            let source =
                fontique::SourceInfo::new(fontique::SourceId::new(), SourceKind::Path(Arc::from(path)));
            let Some(info) = FontInfo::from_source(source, index) else { continue };
            let font = Font::open(path, index, &[])?;
            faces.extend(faces_of(&font.family().unwrap_or_default(), &info, &font));
        }
        if faces.is_empty() {
            return Err(EmbossError::BadFont);
        }
        faces.iter_mut().for_each(|f| f.added = true);
        self.collection.load_fonts_from_paths([path]);
        self.added.push(path.to_owned());
        Ok(faces)
    }

    /// Makes the fonts in memory available and returns their faces.
    pub fn add_data(&mut self, data: FontData) -> Result<Vec<Face>, EmbossError> {
        let added = self.collection.register_fonts(Blob::new(data), None);
        let mut faces = Vec::new();
        for (family, infos) in added {
            let name = self.collection.family_name(family).unwrap_or_default().to_owned();
            for info in infos {
                faces.extend(self.load(&info).map(|font| faces_of(&name, &info, &font)).unwrap_or_default());
            }
        }
        if faces.is_empty() { Err(EmbossError::BadFont) } else { Ok(faces) }
    }

    /// The names of all families in alphabetical order.
    pub fn families(&mut self) -> Vec<String> {
        // Names that begin with a dot belong to the system's own user interface.
        let mut names: Vec<String> =
            self.collection.family_names().filter(|n| !n.starts_with('.')).map(str::to_owned).collect();
        names.sort_by_cached_key(|n| n.to_lowercase());
        names.dedup();
        names
    }

    /// The faces of a family, from light to bold. Fonts without outlines are left out.
    pub fn faces(&mut self, family: &str) -> Vec<Face> {
        let Some(family) = self.collection.family_by_name(family) else { return Vec::new() };
        let mut faces: Vec<Face> = Vec::new();
        for info in family.fonts() {
            if let Some(font) = self.load(info) {
                faces.extend(faces_of(family.name(), info, &font));
            }
        }
        faces.sort_by(|a, b| {
            (a.width.total_cmp(&b.width))
                .then(a.weight.total_cmp(&b.weight))
                .then(a.italic.cmp(&b.italic))
                .then_with(|| a.style.cmp(&b.style))
        });
        for face in &mut faces {
            face.added = matches!(&face.info.source().kind, SourceKind::Path(p) if self.added.iter().any(|a| **a == **p));
        }
        faces.dedup_by(|a, b| a.style == b.style && a.variations == b.variations);
        faces
    }

    pub fn open(&mut self, face: &Face) -> Result<Font, EmbossError> {
        self.load_with(&face.info, &face.variations)
    }

    /// Opens the face of a family that is closest to the wanted style.
    pub fn closest(&mut self, family: &str, weight: f32, italic: bool) -> Option<Font> {
        let style = if italic { FontStyle::Italic } else { FontStyle::Normal };
        let family = self.collection.family_by_name(family)?;
        let info = family.match_font(FontWidth::NORMAL, style, FontWeight::new(weight), false)?;
        let synthesis = info.synthesis(FontWidth::NORMAL, style, FontWeight::new(weight));
        let variations: Vec<Variation> = synthesis
            .variation_settings()
            .iter()
            .map(|&(axis, value)| Variation { axis: axis.to_string(), value })
            .collect();
        self.load_with(info, &variations).ok()
    }

    /// The first family of the system that suits simple labels, for new texts.
    pub fn default_face(&mut self) -> Option<Face> {
        let named = ["Helvetica", "Arial", "Segoe UI", "Noto Sans", "DejaVu Sans", "Liberation Sans"];
        let mut names: Vec<String> = named.map(str::to_owned).to_vec();
        names.extend(self.families());
        names.iter().find_map(|name| {
            let faces = self.faces(name);
            let distance = |f: &Face| (f.weight - 400.0).abs() + if f.italic { 1000.0 } else { 0.0 };
            faces.into_iter().min_by(|a, b| distance(a).total_cmp(&distance(b)))
        })
    }

    /// Opens the font that a project or preset names, or else the most similar one. `None` if even the family is missing.
    /// Paths count only if they lead to a font that is here already: projects of strangers must not open other files.
    // Orca: GLGizmoEmboss.cpp::StyleManager::load_style, WxFontUtils.cpp::create_wxFont
    pub fn find(&mut self, wanted: &FontRef) -> Option<Found> {
        let found = |font| Some(Found { font, exact: true });
        let parsed = wanted.wanted();
        if let Some(path) = &parsed.path
            && let Some(info) = self.by_path(Path::new(path), wanted.collection, &parsed.families)
            && let Ok(font) = self.load_with(&info, &wanted.variations)
        {
            return found(font);
        }
        if let Some(name) = &parsed.postscript_name
            && let Some(face) = self.by_postscript_name(name, &parsed)
        {
            // The reference draws the default instance of variable fonts whatever the name says. Our own files name the
            // instance in the variations.
            if let Ok(font) = self.load_with(&face.info, &wanted.variations) {
                return found(font);
            }
        }
        for family in &parsed.families {
            if let Some(style) = &wanted.style
                && let Some(face) = self.faces(family).into_iter().find(|f| {
                    f.style.eq_ignore_ascii_case(style)
                        && (wanted.variations.is_empty() || f.variations == wanted.variations)
                })
                && let Ok(font) = self.open(&face)
            {
                return found(font);
            }
            if let Some(mut font) = self.closest(family, parsed.weight, parsed.italic) {
                if !wanted.variations.is_empty()
                    && let Ok(varied) = font.with_variations(&wanted.variations)
                {
                    font = varied;
                }
                let close = self.collection.family_by_name(family).is_some_and(|f| {
                    f.fonts()
                        .iter()
                        .any(|i| (i.weight().value() - parsed.weight).abs() < 50.0 || i.has_weight_axis())
                });
                return Some(Found { font, exact: close });
            }
        }
        None
    }

    /// The font of a file, if it is one of the system or was added.
    fn by_path(&mut self, path: &Path, index: u32, likely: &[String]) -> Option<FontInfo> {
        let is_it = |info: &FontInfo| {
            info.index() == index && matches!(&info.source().kind, SourceKind::Path(own) if **own == *path)
        };
        let mut families = likely.to_vec();
        families.extend(self.collection.family_names().map(str::to_owned));
        families.iter().find_map(|name| {
            let family = self.collection.family_by_name(name)?;
            family.fonts().iter().find(|info| is_it(info)).cloned()
        })
    }

    fn by_postscript_name(&mut self, name: &str, parsed: &Wanted) -> Option<Face> {
        let squeezed = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
        let wanted = squeezed(name);
        // The name nearly always begins with that of the family. Opening every font to check would take seconds.
        let mut families: Vec<String> = parsed.families.clone();
        let mut similar: Vec<(usize, String)> = self
            .collection
            .family_names()
            .filter_map(|n| {
                let family = squeezed(n);
                (family.len() > 2 && wanted.starts_with(&family)).then(|| (family.len(), n.to_owned()))
            })
            .collect();
        similar.sort_by(|a, b| b.cmp(a));
        families.extend(similar.into_iter().map(|(_, n)| n));
        families.iter().find_map(|family| {
            self.faces(family).into_iter().find(|f| f.postscript_name.as_deref() == Some(name))
        })
    }

    fn load(&mut self, info: &FontInfo) -> Option<Font> {
        self.load_with(info, &[]).ok()
    }

    fn load_with(&mut self, info: &FontInfo, variations: &[Variation]) -> Result<Font, EmbossError> {
        let path: Option<PathBuf> = match &info.source().kind {
            SourceKind::Path(path) => Some(path.to_path_buf()),
            SourceKind::Memory(_) => None,
        };
        let (data, _) = info.load(Some(&mut self.sources)).ok_or(EmbossError::BadFont)?.into_raw_parts();
        Font::load(data, path, info.index(), variations)
    }
}

impl Face {
    /// How to store the choice of this font in a project so that both we and the reference find it again.
    pub fn reference(&self) -> FontRef {
        let path = match &self.info.source().kind {
            SourceKind::Path(path) => Some(&**path),
            SourceKind::Memory(_) => None,
        };
        FontRef::new(self, path, self.info.index(), self.postscript_name.as_deref())
    }
}

/// The font itself, or each of its named instances if it is variable.
fn faces_of(family: &str, info: &FontInfo, font: &Font) -> Vec<Face> {
    let upright = matches!(info.style(), FontStyle::Normal);
    let style = font.style().unwrap_or_else(|| "Regular".to_owned());
    let plain = Face {
        family: family.to_owned(),
        style: style.clone(),
        weight: info.weight().value(),
        italic: !upright,
        width: info.width().ratio(),
        variations: Vec::new(),
        postscript_name: font.postscript_name(),
        info: info.clone(),
        added: false,
    };
    let axes = font.face().axes();
    let is_default = |v: &Variation| {
        tag(&v.axis).and_then(|t| axes.get_by_tag(t)).is_some_and(|a| a.default_value() == v.value)
    };
    let instances = font.face().named_instances();
    let mut faces: Vec<Face> = instances
        .iter()
        .map(|instance| {
            let variations: Vec<Variation> = instance
                .variations()
                .map(|v| Variation { axis: v.tag.to_string(), value: v.value })
                .collect();
            let at = |axis: &str| variations.iter().find(|v| v.axis == axis).map(|v| v.value);
            let name = |id: NameId| font.name(id);
            Face {
                style: name(instance.subfamily_name()).unwrap_or_else(|| style.clone()),
                weight: at("wght").unwrap_or(plain.weight),
                width: at("wdth").map_or(plain.width, |w| w / 100.0),
                italic: !upright
                    || at("ital").is_some_and(|v| v > 0.0)
                    || at("slnt").is_some_and(|v| v != 0.0),
                postscript_name: instance
                    .postscript_name()
                    .and_then(name)
                    .or_else(|| plain.postscript_name.clone().filter(|_| variations.iter().all(is_default))),
                // The default needs no settings, which keeps its file the same as the reference's.
                variations: if variations.iter().all(is_default) { Vec::new() } else { variations },
                ..plain.clone()
            }
        })
        .collect();
    if !faces.iter().any(|f| f.variations.is_empty()) {
        faces.insert(0, plain);
    }
    faces
}
