//! Names of presets.

/// The name of a preset without the bundle it is from: `PLA` for `_local/shop/PLA`.
pub fn bare_name(name: &str) -> &str {
    name.rsplit_once('/').map_or(name, |(_, bare)| bare)
}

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

/// The library's filament that can stand in for a generic one of a vendor, such as `Generic PLA @System` for
/// `Voron Generic PLA`.
///
/// Orca: Preset.cpp::PresetCollection::find_preset2
pub(crate) fn material_guess(name: &str) -> Option<String> {
    let before_at = name.split('@').next()?.trim_end();
    let mut words = before_at.match_indices("Generic");
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let start = words.find_map(|(start, word)| {
        // `Vendor_Generic` counts as well.
        let starts = !before_at[..start].ends_with(|c: char| is_word(c) && c != '_');
        let rest = &before_at[start + word.len()..];
        (starts && rest.starts_with(char::is_whitespace)).then_some(start)
    })?;
    let material = before_at[start + "Generic".len()..].trim();
    (!material.is_empty()).then(|| format!("Generic {material} @System"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guesses_generic_materials() {
        let guess = |name| material_guess(name);
        assert_eq!(guess("Voron Generic PLA").as_deref(), Some("Generic PLA @System"));
        assert_eq!(guess("Foo_Generic ABS @Foo 0.4").as_deref(), Some("Generic ABS @System"));
        assert_eq!(guess("Generic PLA High Speed @BBL").as_deref(), Some("Generic PLA High Speed @System"));
        assert_eq!(guess("MyGeneric PLA"), None);
        assert_eq!(guess("Generic"), None);
        assert_eq!(guess("Bambu PLA Basic"), None);
    }
}
