//! Ids and names of the new presets.

/// Makes a segment of an id: lower case, words joined by `-`.
pub fn slug(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let chars: Vec<char> = text.chars().collect();
    for (i, c) in chars.iter().enumerate() {
        let c = match c {
            'é' | 'è' | 'ê' => 'e',
            'á' | 'à' => 'a',
            'í' => 'i',
            'ó' => 'o',
            'ú' => 'u',
            'ñ' => 'n',
            c => c.to_ascii_lowercase(),
        };
        let next = chars.get(i + 1);
        match c {
            'a'..='z' | '0'..='9' => out.push(c),
            // Only within numbers.
            '.' if next.is_some_and(char::is_ascii_digit) => out.push(c),
            // `PLA+` is not `PLA`, while `A+B` is a list.
            '+' if next.is_none_or(|c| !c.is_alphanumeric()) => {
                if !out.ends_with('-') {
                    out.push('-');
                }
                out.push_str("plus");
            }
            _ if !out.ends_with('-') => out.push('-'),
            _ => {}
        }
    }
    out.trim_matches(['-', '.']).to_owned()
}

/// Single spaces and no underscores, none at the ends.
pub fn tidy(text: &str) -> String {
    text.split(|c: char| c.is_whitespace() || c == '_')
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn strip_word<'a>(text: &'a str, word: &str) -> Option<&'a str> {
    let head = text.get(..word.len())?;
    let rest = &text[word.len()..];
    (head.eq_ignore_ascii_case(word) && rest.starts_with([' ', '-']) && rest.len() > 1)
        .then(|| rest[1..].trim_start())
}

/// Brands whose name differs from that of Orca's vendor folder or `filament_vendor`: there, id, display names to drop
/// from the front of presets.
const BRANDS: &[(&str, &str, &[&str])] = &[
    ("BBL", "bambu", &["Bambu Lab", "Bambu"]),
    ("Bambu Lab", "bambu", &["Bambu Lab", "Bambu"]),
    ("Custom", "generic", &["Generic"]),
    ("OrcaArena", "orca-arena", &["Orca Arena", "Arena"]),
    ("Orca Arena", "orca-arena", &["Orca Arena", "Arena"]),
    ("FELIX Printers", "felix", &["FELIX"]),
    ("Ratrig", "ratrig", &["RatRig"]),
    ("iQ", "innovatiq", &["iQ"]),
    ("Positron3D", "positron3d", &["The"]),
    ("MagicMaker", "magicmaker", &["MM"]),
    ("AnkerMake", "anker", &["AnkerMake"]),
    ("Prusa Polymers", "prusa", &["Prusa"]),
    ("Prusa", "prusa", &["Prusa"]),
    ("COEX 3D", "coex", &["COEX"]),
    ("LH Stinger", "lh", &["LHS"]),
    ("LH", "lh", &["LH"]),
    ("Eolas Prints", "eolas-prints", &["Eolas Prints"]),
    ("Afinia", "afinia", &["Afinia"]),
    ("SecKit", "seckit", &["SecKit"]),
    ("Pragostroj", "pragostroj", &["Pragostroj"]),
];

/// Filaments that a printer maker lists under its own name.
const MAKERS: &[(&str, &str)] = &[
    ("Fiberthree", "fiberthree"),
    ("Grauts", "grauts"),
    ("Material4Print", "material4print"),
    ("Polymaker PETG Polymax", "polymaker"),
    ("VXL90", "xioneer"),
];

/// Who makes a thing: the first segment of its id, and how the brand is written in front of names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Brand {
    pub slug: String,
    prefixes: Vec<String>,
}

impl Brand {
    /// The brand for a vendor folder of Orca, or for what a filament states as its vendor.
    pub fn of(vendor: &str) -> Self {
        let known = BRANDS.iter().find(|(name, ..)| *name == vendor);
        match known {
            Some((_, slug, prefixes)) => {
                Self { slug: (*slug).into(), prefixes: prefixes.iter().map(|p| (*p).into()).collect() }
            }
            None => Self { slug: slug(vendor), prefixes: vec![vendor.into()] },
        }
    }

    pub fn of_filament(vendor: &str, alias: &str) -> Self {
        match MAKERS.iter().find(|(prefix, _)| alias.starts_with(prefix)) {
            Some((prefix, slug)) => {
                let first = prefix.split(' ').next().unwrap_or(prefix);
                Self { slug: (*slug).into(), prefixes: vec![first.into()] }
            }
            None => Self::of(vendor),
        }
    }

    /// A name without the brand in front.
    pub fn strip<'a>(&self, name: &'a str) -> &'a str {
        self.prefixes.iter().find_map(|prefix| strip_word(name, prefix)).unwrap_or(name)
    }
}

/// Removes mentions of a nozzle, such as `0.4 nozzle`, `(0.4 Nozzle)` or `HF0.6 nozzle`, and with them any brackets.
pub fn without_nozzle(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    let is_size = |word: &str| {
        let word = word.trim_start_matches(['(', '@']).trim_start_matches("HF");
        let word = word.strip_suffix("mm").unwrap_or(word);
        !word.is_empty() && word.chars().all(|c| c.is_ascii_digit() || c == '.' || c == '+')
    };
    let mut out: Vec<&str> = Vec::new();
    let mut at = 0;
    while at < words.len() {
        // The words between the size and `nozzle` say what kind it is.
        let end = is_size(words[at]).then(|| {
            let mut next = words[at + 1..].iter().take(3).take_while(|word| !is_size(word));
            next.position(|word| word.trim_matches(['(', ')', ',']).eq_ignore_ascii_case("nozzle"))
        });
        match end.flatten() {
            Some(end) => at += end + 2,
            None => {
                out.push(words[at]);
                at += 1;
            }
        }
    }
    out.join(" ")
}

/// Spellings of qualities that mean the same.
const WORDS: &[(&str, &str)] = &[
    ("opitmal", "Optimal"),
    ("ultradetail", "Ultra Detail"),
    ("superdetail", "Super Detail"),
    ("highdetail", "High Detail"),
    ("fastdetail", "Fast Detail"),
    ("superdraft", "Super Draft"),
    ("superchunky", "Super Chunky"),
    ("superextrachunky", "Super Extra Chunky"),
    ("superfast", "Super Fast"),
    ("bestfast", "Best Fast"),
    ("speedbenchy", "Speed Benchy"),
    ("ultrafast", "Ultra Fast"),
    ("vasemode", "Vase Mode"),
    ("hspeed", "High Speed"),
    ("high-speed", "High Speed"),
    ("hueforge", "HueForge"),
];

/// Words that stay as they are.
const FIXED: &[&str] = &["TPU", "PETG", "PP", "MMU", "PET-CF", "ABS-GF", "DUAL", "W"];

/// What a process is called: its layer height as written, and its quality in one spelling.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Quality {
    pub height: String,
    pub name: String,
}

impl Quality {
    /// Reads the part of a name before the `@`, without the brand.
    pub fn parse(alias: &str) -> Self {
        let alias = without_nozzle(alias);
        let words: Vec<_> = alias.split_whitespace().filter(|word| !["-", "VS30"].contains(word)).collect();
        fn bare(word: &str) -> &str {
            word.trim_matches(['(', ')', ','])
        }
        let is_number = |word: &str| word.parse::<f64>().is_ok();
        // Snapmaker writes no unit; no quality is called by a number.
        let with_unit = |word: &&str| bare(word).strip_suffix("mm").is_some_and(is_number);
        let position =
            words.iter().position(with_unit).or_else(|| words.iter().position(|word| is_number(word)));
        let height = position.map_or("", |i| bare(words[i])).trim_end_matches("mm").to_owned();
        let words: Vec<_> =
            words.iter().enumerate().filter(|(i, _)| Some(*i) != position).map(|(_, w)| *w).collect();
        let name = words.iter().map(|word| spell(word)).collect::<Vec<_>>().join(" ");
        // Most heights are written with two digits.
        let height = match height.parse::<f64>() {
            Ok(h) if ((h * 100.0).round() - h * 100.0).abs() < 1e-6 => format!("{h:.2}"),
            _ => height,
        };
        Self { height, name: if name.is_empty() { "Standard".into() } else { name } }
    }

    pub fn slug(&self) -> String {
        let name = slug(&self.name);
        if self.height.is_empty() { name } else { format!("{name}-{}", self.height) }
    }
}

fn spell(word: &str) -> String {
    let lower = word.to_lowercase();
    if let Some((_, name)) = WORDS.iter().find(|(spelling, _)| *spelling == lower) {
        return (*name).into();
    }
    if FIXED.contains(&word) {
        return word.into();
    }
    let (open, rest) = if let Some(rest) = lower.strip_prefix('(') { ("(", rest) } else { ("", &*lower) };
    let mut chars = rest.chars();
    let first = chars.next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
    format!("{open}{first}{}", chars.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makes_slugs() {
        assert_eq!(slug("Ender-3 V2 Neo"), "ender-3-v2-neo");
        assert_eq!(slug("PLA+"), "pla-plus");
        assert_eq!(slug("PLA+ 2.0"), "pla-plus-2.0");
        assert_eq!(slug("EX+APS"), "ex-aps");
        assert_eq!(slug("PA/PET"), "pa-pet");
        assert_eq!(slug("K1 Max_CFS-C"), "k1-max-cfs-c");
        assert_eq!(slug("H+1(HS)"), "h-1-hs");
        assert_eq!(slug("Désactivé"), "desactive");
        assert_eq!(slug("Pro L 3."), "pro-l-3");
    }

    #[test]
    fn drops_brands_and_nozzles() {
        assert_eq!(Brand::of("BBL").strip("Bambu Lab P1S"), "P1S");
        assert_eq!(Brand::of("Creality").strip("CR-PLA"), "CR-PLA");
        assert_eq!(Brand::of("Generic").strip("Generic PLA"), "PLA");
        assert_eq!(Brand::of_filament("iQ Materials", "Fiberthree PACF Pro P1").slug, "fiberthree");
        assert_eq!(without_nozzle("QIDI ABS Rapido 0.8 nozzle"), "QIDI ABS Rapido");
        assert_eq!(without_nozzle("0.56mm Optimal 1.2 nozzle"), "0.56mm Optimal");
        assert_eq!(without_nozzle("Zero 0.4 Hardened Steel nozzle"), "Zero");
        assert_eq!(without_nozzle("U1 (0.4+0.6 nozzle)"), "U1");
        assert_eq!(without_nozzle("0.20mm Standard"), "0.20mm Standard");
    }

    #[test]
    fn reads_qualities() {
        let read = |alias: &str| {
            let quality = Quality::parse(alias);
            (quality.slug(), quality.name)
        };
        assert_eq!(read("0.20mm Standard"), ("standard-0.20".into(), "Standard".into()));
        assert_eq!(read("0.2mm SPEED"), ("speed-0.20".into(), "Speed".into()));
        assert_eq!(read("0.07mm UltraDetail"), ("ultra-detail-0.07".into(), "Ultra Detail".into()));
        assert_eq!(read("0.12 Fine"), ("fine-0.12".into(), "Fine".into()));
        assert_eq!(
            read("Full performance VS30 - 0.10mm"),
            ("full-performance-0.10".into(), "Full Performance".into())
        );
        assert_eq!(read("High Detail (0.12mm)"), ("high-detail-0.12".into(), "High Detail".into()));
        assert_eq!(
            read("0.18mm PET-CF 0.4 Nozzle Standard"),
            ("pet-cf-standard-0.18".into(), "PET-CF Standard".into())
        );
        assert_eq!(
            read("High speed (Stage 2) - 0.10mm"),
            ("high-speed-stage-2-0.10".into(), "High Speed (Stage 2)".into())
        );
        assert_eq!(
            read("Performance 150 - 0.15mm"),
            ("performance-150-0.15".into(), "Performance 150".into())
        );
        assert_eq!(read("Plastic Coarse"), ("plastic-coarse".into(), "Plastic Coarse".into()));
    }
}
