//! How projects name a font, which is the way of the widget library of the reference on each system.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::{Face, Variation};

/// Names a font in a project or preset. Get one from [`Face::reference`] and a font from [`crate::Fonts::find`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FontRef {
    /// The name in the format that `kind` tells.
    pub descriptor: String,
    pub kind: DescriptorKind,
    /// The position in a font collection file.
    pub collection: u32,
    pub family: Option<String>,
    pub style: Option<String>,
    /// The rest is what the reference stores to find a similar font on another system: `family` above holds its
    /// `face_name`, these its words for the kind of family (such as "swiss"), the slope and the weight.
    pub family_kind: Option<String>,
    pub slope: Option<String>,
    pub weight: Option<String>,
    /// The instance of a variable font. The reference always uses the default one.
    pub variations: Vec<Variation>,
}

/// The format of a font descriptor.
// Orca: TextConfiguration.hpp::EmbossStyle::Type
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DescriptorKind {
    #[default]
    Undefined,
    /// The path of a font file.
    FileName,
    Windows,
    Linux,
    MacOs,
}

const KINDS: [(DescriptorKind, &str); 5] = [
    (DescriptorKind::Undefined, "undefined"),
    (DescriptorKind::FileName, "file_name"),
    (DescriptorKind::Windows, "wxFontDescriptor_Windows"),
    (DescriptorKind::Linux, "wxFontDescriptor_Linux"),
    (DescriptorKind::MacOs, "wxFontDescriptor_MacOsX"),
];

/// Orca: WxFontUtils.cpp::type_to_weight
const WEIGHTS: [(&str, f32); 10] = [
    ("thin", 100.0),
    ("extraLight", 200.0),
    ("light", 300.0),
    ("normal", 400.0),
    ("medium", 500.0),
    ("semibold", 600.0),
    ("bold", 700.0),
    ("extraBold", 800.0),
    ("heavy", 900.0),
    ("extraHeavy", 1000.0),
];

impl DescriptorKind {
    /// The name in a 3MF file.
    pub fn name(self) -> &'static str {
        KINDS.iter().find(|k| k.0 == self).map_or("undefined", |k| k.1)
    }

    pub fn from_name(name: &str) -> Self {
        KINDS.iter().find(|k| k.1 == name).map_or(Self::Undefined, |k| k.0)
    }
}

/// What a [`FontRef`] tells about the font.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Wanted {
    pub path: Option<String>,
    pub postscript_name: Option<String>,
    pub families: Vec<String>,
    pub weight: f32,
    pub italic: bool,
}

impl FontRef {
    pub(crate) fn new(face: &Face, path: Option<&Path>, index: u32, postscript_name: Option<&str>) -> Self {
        let weight = WEIGHTS
            .iter()
            .min_by(|a, b| (a.1 - face.weight).abs().total_cmp(&(b.1 - face.weight).abs()))
            .map_or("normal", |w| w.0);
        let numeric = face.weight.round() as i32;
        let (kind, descriptor) = match (path, postscript_name) {
            (Some(path), _) if face.added => (DescriptorKind::FileName, path.to_string_lossy().into_owned()),
            (_, Some(name)) if cfg!(target_os = "macos") => (
                DescriptorKind::MacOs,
                format!("1;12;70;{};{numeric};0;0;{name};0", if face.italic { 93 } else { 90 }),
            ),
            _ if cfg!(target_os = "windows") => {
                // Width names are part of the face name on Windows, but fontique merges families by their typographic name.
                let italic = u8::from(face.italic);
                (
                    DescriptorKind::Windows,
                    format!("1;12;-16;0;0;0;{numeric};{italic};0;0;1;0;0;0;0;{}", face.family),
                )
            }
            _ if cfg!(target_os = "linux") => {
                let style = face.style.replace("Regular", "");
                (DescriptorKind::Linux, format!("{} {} 12", face.family, style.trim()).replace("  ", " "))
            }
            (Some(path), _) => (DescriptorKind::FileName, path.to_string_lossy().into_owned()),
            _ => (DescriptorKind::Undefined, String::new()),
        };
        Self {
            descriptor,
            kind,
            collection: index,
            family: Some(face.family.clone()),
            style: Some(face.style.clone()),
            family_kind: None,
            slope: Some(if face.italic { "italic" } else { "normal" }.to_owned()),
            weight: Some(weight.to_owned()),
            variations: face.variations.clone(),
        }
    }

    pub(crate) fn wanted(&self) -> Wanted {
        let slope = self.slope.as_deref().unwrap_or_default();
        let style = self.style.as_deref().unwrap_or_default().to_lowercase();
        let named_weight = self.weight.as_deref().and_then(|w| {
            WEIGHTS
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(w))
                .map(|w| w.1)
                .or_else(|| w.parse().ok())
        });
        let mut wanted = Wanted {
            path: None,
            postscript_name: None,
            families: self.family.iter().cloned().collect(),
            weight: named_weight.unwrap_or(400.0),
            italic: slope == "italic"
                || slope == "slant"
                || style.contains("italic")
                || style.contains("oblique"),
        };
        match self.kind {
            DescriptorKind::Undefined => {}
            DescriptorKind::FileName => wanted.path = Some(self.descriptor.clone()),
            DescriptorKind::MacOs => wanted.read_macos(&self.descriptor),
            DescriptorKind::Windows => wanted.read_windows(&self.descriptor),
            DescriptorKind::Linux => wanted.read_pango(&self.descriptor),
        }
        wanted.families.retain(|f| !f.is_empty());
        wanted.families.dedup();
        wanted
    }
}

impl Wanted {
    /// wxWidgets, src/osx/carbon/font.cpp, `wxNativeFontInfo::FromString`.
    fn read_macos(&mut self, descriptor: &str) {
        let fields: Vec<&str> = descriptor.split(';').collect();
        match fields[0] {
            "0" | "1" => {
                let name = if fields[0] == "0" { 6 } else { 7 };
                self.postscript_name = fields.get(name).filter(|n| !n.is_empty()).map(|n| (*n).to_owned());
                self.italic |= fields.get(3).is_some_and(|s| matches!(*s, "93" | "94"));
                if let Some(weight) = fields.get(4).and_then(|w| w.parse::<f32>().ok()) {
                    // Older versions number light, normal and bold from 90 to 92.
                    self.weight = match weight {
                        90.0 => 400.0,
                        91.0 => 300.0,
                        92.0 => 700.0,
                        weight => weight.clamp(1.0, 1000.0),
                    };
                }
            }
            _ => {
                // An Apple property list: <key>NSFontNameAttribute</key><string>Helvetica-Bold</string>
                let after_key = descriptor.split_once("NSFontNameAttribute</key>").map(|s| s.1);
                self.postscript_name = after_key
                    .and_then(|s| s.split_once("<string>")?.1.split_once("</string>"))
                    .map(|(name, _)| {
                        name.replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&").trim().to_owned()
                    });
            }
        }
        // Such a name can also be that of a family.
        self.families.extend(self.postscript_name.clone());
    }

    /// wxWidgets, src/msw/font.cpp, `wxNativeFontInfo::FromString`.
    fn read_windows(&mut self, descriptor: &str) {
        let fields: Vec<&str> = descriptor.split(';').collect();
        // Version 0 lacks the size in points.
        let first = usize::from(fields[0] != "0");
        let number = |i: usize| fields.get(first + i).and_then(|f| f.parse::<f32>().ok());
        if let Some(weight) = number(5).filter(|&w| w > 0.0) {
            self.weight = weight.clamp(1.0, 1000.0);
        }
        self.italic |= number(6).is_some_and(|i| i != 0.0);
        if let Some(face) = fields.get(first + 14) {
            self.families.insert(0, (*face).to_owned());
        }
    }

    /// A Pango font description: family, style words, size.
    fn read_pango(&mut self, descriptor: &str) {
        let mut words: Vec<&str> = descriptor.split_whitespace().collect();
        if words.last().is_some_and(|w| w.trim_end_matches("px").parse::<f32>().is_ok()) {
            words.pop();
        }
        while let [_, .., last] = words[..] {
            let word = last.trim_matches(',').to_lowercase().replace('-', "");
            let weight = match word.as_str() {
                "thin" => 100.0,
                "ultralight" | "extralight" => 200.0,
                "light" => 300.0,
                "semilight" | "demilight" => 350.0,
                "book" => 380.0,
                "regular" | "normal" => 400.0,
                "medium" => 500.0,
                "semibold" | "demibold" => 600.0,
                "bold" => 700.0,
                "ultrabold" | "extrabold" => 800.0,
                "heavy" | "black" => 900.0,
                "ultrablack" | "extrablack" | "ultraheavy" => 1000.0,
                "italic" | "oblique" => {
                    self.italic = true;
                    words.pop();
                    continue;
                }
                "condensed" | "semicondensed" | "extracondensed" | "expanded" | "semiexpanded" | "roman" => {
                    words.pop();
                    continue;
                }
                _ => break,
            };
            self.weight = weight;
            words.pop();
        }
        let family = words.join(" ").trim_end_matches(',').to_owned();
        self.families.insert(0, family);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wanted(kind: DescriptorKind, descriptor: &str) -> Wanted {
        FontRef { kind, descriptor: descriptor.into(), ..FontRef::default() }.wanted()
    }

    #[test]
    fn reads_the_descriptors_of_every_system() {
        let mac = wanted(DescriptorKind::MacOs, "1;12;70;93;700;0;0;Helvetica-BoldOblique;0");
        assert_eq!(mac.postscript_name.as_deref(), Some("Helvetica-BoldOblique"));
        assert_eq!((mac.weight, mac.italic), (700.0, true));
        let plist = "3;90;0;0;0;<plist version=\"1.0\"><dict><key>NSFontNameAttribute</key><string>Arial-Black</string><key>NSFontSizeAttribute</key><real>10</real></dict></plist>";
        assert_eq!(wanted(DescriptorKind::MacOs, plist).postscript_name.as_deref(), Some("Arial-Black"));
        let windows = wanted(DescriptorKind::Windows, "1;9;-12;0;0;0;700;255;0;0;1;0;0;0;0;Segoe UI");
        assert_eq!(windows.families, ["Segoe UI"]);
        assert_eq!((windows.weight, windows.italic), (700.0, true));
        let old = wanted(DescriptorKind::Windows, "0;-12;0;0;0;400;0;0;0;1;0;0;0;0;Arial");
        assert_eq!((old.families[0].as_str(), old.weight, old.italic), ("Arial", 400.0, false));
        let pango = wanted(DescriptorKind::Linux, "DejaVu Sans Mono Bold Oblique 10");
        assert_eq!(pango.families, ["DejaVu Sans Mono"]);
        assert_eq!((pango.weight, pango.italic), (700.0, true));
    }

    #[test]
    fn survives_damaged_descriptors() {
        for kind in KINDS {
            for text in
                ["", ";", "1", "1;;;;;;;;", "3;<key>NSFontNameAttribute</key>", "Bold", "Bold 10", "10"]
            {
                wanted(kind.0, text);
            }
            assert_eq!(DescriptorKind::from_name(kind.1), kind.0);
            assert_eq!(kind.0.name(), kind.1);
        }
    }
}
