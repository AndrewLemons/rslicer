//! What to keep of a text or drawing so that it stays editable, in the types of the project.

use rslicer_geometry::glam::DAffine3;
use rslicer_model as model;
use serde::{Deserialize, Serialize};

use crate::{
    DescriptorKind, Emboss, Font, FontRef, Horizontal, Relief, Shaping, TextStyle, Variation, Vertical,
};

/// Everything the user chose for a text, apart from where it is.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TextSource {
    pub text: String,
    /// The name of the preset it was made with.
    pub preset: String,
    pub font: FontRef,
    pub style: TextStyle,
}

/// A look for texts that the user saved under a name.
// Orca: StyleManager.hpp::Style, EmbossStylesSerializable.cpp
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preset {
    pub name: String,
    pub font: FontRef,
    pub style: TextStyle,
    pub emboss: Emboss,
    /// How far a new text is turned from upright, in radians.
    pub angle: f64,
}

/// What we store of a text beyond the reference, as further attributes of the text element in a 3MF file. The reference
/// ignores attributes it does not know.
///
/// Both are absent for texts that look the same there.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextExtras {
    /// Attribute `shaping`: "full", followed by "kern" and "liga" where these are on, such as `full kern liga`.
    pub shaping: Option<String>,
    /// Attribute `variations`: the instance of a variable font, such as `wght=700,wdth=80`.
    pub variations: Option<String>,
}

impl TextSource {
    pub fn from_model(text: &model::TextStyle, extras: &TextExtras) -> Self {
        let shaping = extras.shaping.as_deref().map_or(Shaping::Plain, |words| {
            let has = |word| words.split_whitespace().any(|w| w == word);
            if has("full") {
                Shaping::Full { kerning: has("kern"), ligatures: has("liga") }
            } else {
                Shaping::Plain
            }
        });
        let variation = |setting: &str| {
            let (axis, value) = setting.split_once('=')?;
            let value: f32 = value.trim().parse().ok().filter(|v: &f32| v.is_finite())?;
            Some(Variation { axis: axis.trim().to_owned(), value })
        };
        Self {
            text: text.text.clone(),
            preset: text.name.clone(),
            font: FontRef {
                descriptor: text.font.clone(),
                kind: DescriptorKind::from_name(&text.font_kind),
                collection: text.collection.unwrap_or(0),
                family: text.face.clone(),
                style: None,
                family_kind: text.family.clone(),
                slope: text.style.clone(),
                weight: text.weight.clone(),
                variations: extras
                    .variations
                    .iter()
                    .flat_map(|v| v.split(','))
                    .filter_map(variation)
                    .collect(),
            },
            style: TextStyle {
                size: text.size,
                char_gap: text.char_gap.unwrap_or(0),
                line_gap: text.line_gap.unwrap_or(0),
                boldness: text.boldness.unwrap_or(0.0),
                skew: text.skew.unwrap_or(0.0),
                horizontal: match text.align[0] {
                    0 => Horizontal::Left,
                    2 => Horizontal::Right,
                    _ => Horizontal::Center,
                },
                vertical: match text.align[1] {
                    0 => Vertical::Top,
                    2 => Vertical::Bottom,
                    _ => Vertical::Center,
                },
                shaping,
            },
        }
    }

    pub fn to_model(&self, how: &Emboss) -> (model::TextStyle, TextExtras) {
        let Self { text, preset, font, style } = self;
        let shaping = match style.shaping {
            Shaping::Plain => None,
            Shaping::Full { kerning, ligatures } => {
                let words = [("full", true), ("kern", kerning), ("liga", ligatures)];
                Some(words.iter().filter(|w| w.1).map(|w| w.0).collect::<Vec<_>>().join(" "))
            }
        };
        let variations: Vec<String> =
            font.variations.iter().map(|v| format!("{}={}", v.axis, v.value)).collect();
        let stored = model::TextStyle {
            text: text.clone(),
            name: preset.clone(),
            font: font.descriptor.clone(),
            font_kind: font.kind.name().to_owned(),
            size: style.size,
            char_gap: Some(style.char_gap).filter(|&g| g != 0),
            line_gap: Some(style.line_gap).filter(|&g| g != 0),
            boldness: Some(style.boldness).filter(|&b| b != 0.0),
            skew: Some(style.skew).filter(|&s| s != 0.0),
            per_glyph: how.per_glyph,
            align: [
                match style.horizontal {
                    Horizontal::Left => 0,
                    Horizontal::Center => 1,
                    Horizontal::Right => 2,
                },
                match style.vertical {
                    Vertical::Top => 0,
                    Vertical::Center => 1,
                    Vertical::Bottom => 2,
                },
            ],
            collection: Some(font.collection).filter(|&c| c > 0),
            family: font.family_kind.clone(),
            face: font.family.clone(),
            style: font.slope.clone(),
            weight: font.weight.clone(),
        };
        (stored, TextExtras { shaping, variations: (!variations.is_empty()).then(|| variations.join(",")) })
    }

    /// The name of the part that holds the text.
    // Orca: GLGizmoEmboss.cpp::volume_name
    pub fn part_name(&self) -> String {
        self.text.replace("\r\n", " ").replace(['\n', '\r'], " ")
    }
}

impl Emboss {
    /// How the solid of a part was made. `distance` is not stored; get it from [`crate::place::distance`].
    pub fn from_model(emboss: &model::Emboss, kind: model::PartKind) -> Self {
        Self {
            depth: emboss.shape.depth,
            relief: Relief::of(kind),
            on_surface: emboss.shape.on_surface,
            per_glyph: emboss.text.as_ref().is_some_and(|t| t.per_glyph),
            distance: 0.0,
        }
    }

    /// What to store with the part. `file` is the drawing, or `None` for a text.
    pub fn to_model(
        &self,
        file: Option<model::SvgFile>,
        text: Option<(&TextStyle, &Font)>,
    ) -> model::EmbossShape {
        // The reference keeps its outlines in integers and stores what one of them is worth in mm. It makes texts and
        // drawings anew from their source and only needs the usual values.
        // Orca: Emboss.cpp::SHAPE_SCALE, NSVGUtils.cpp, SCALING_FACTOR
        let scale = match text {
            Some((style, font)) => style.size / font.metrics().units_per_em * 0.001,
            None => 1e-6,
        };
        model::EmbossShape {
            scale,
            depth: self.depth,
            on_surface: self.on_surface,
            is_healed: true,
            file,
            correction: None,
        }
    }
}

impl Relief {
    /// Solid parts stand out; negative parts, modifiers and the like go into the object.
    pub fn of(kind: model::PartKind) -> Self {
        if kind == model::PartKind::Solid { Self::Raised } else { Self::Sunk }
    }
}

/// The placement of the drawing in a part from a project file.
///
/// The mesh in a file can be moved against the drawing it was made from, by the stored correction. Once the solid is made
/// anew, this placement is the transform of the part, and the correction is `None`.
pub fn placement(part: &DAffine3, shape: &model::EmbossShape) -> DAffine3 {
    match shape.correction {
        Some(correction) if correction.matrix3.determinant().abs() > 1e-12 => *part * correction.inverse(),
        _ => *part,
    }
}
