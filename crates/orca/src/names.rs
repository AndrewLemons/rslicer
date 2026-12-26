//! Preset names: `<alias> @<what it is for>`.

use crate::kind::Kind;

/// The part of a name that the variants of a preset for different printers have in common.
pub fn alias(name: &str) -> &str {
    name.split_once('@').map_or(name, |(alias, _)| alias.trim_end())
}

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

/// Presets that do not say otherwise once went by their name without the `@`.
///
/// Orca: PresetBundle.cpp::resolve_vendor_preset
pub(crate) fn implicit_old_name(name: &str) -> Option<String> {
    name.split_once('@').map(|(alias, rest)| format!("{alias}{rest}"))
}

/// Whether [`implicit_old_name`] of `name` is `old`.
pub(crate) fn was_named(name: &str, old: &str) -> bool {
    name.len() == old.len() + 1
        && name
            .split_once('@')
            .is_some_and(|(alias, rest)| old.strip_prefix(alias).is_some_and(|tail| tail == rest))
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

/// The id of a preset whose file has none.
///
/// Orca: Preset.cpp::generate_preset_setting_id
pub(crate) fn generate_setting_id(vendor: &str, kind: Kind, name: &str) -> String {
    const NAMESPACE: uuid::Uuid = uuid::uuid!("c1f4d9e2-7a3b-5c8d-9e0f-1a2b3c4d5e6f");
    const DIGITS: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let mut number = uuid::Uuid::new_v5(&NAMESPACE, format!("{vendor}/{kind}/{name}").as_bytes()).as_u128();
    let mut digits = [0; 16];
    for digit in digits.iter_mut().rev() {
        *digit = DIGITS[(number % 62) as usize];
        number /= 62;
    }
    String::from_utf8_lossy(&digits).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_names() {
        assert_eq!(alias("Generic PLA @System"), "Generic PLA");
        assert_eq!(alias("0.20mm Standard"), "0.20mm Standard");
        assert_eq!(implicit_old_name("PLA @X1").as_deref(), Some("PLA X1"));
        assert!(was_named("PLA @X1", "PLA X1"));
        assert!(!was_named("PLA @X1", "PLA X2"));
        assert!(!was_named("PLA", "PL"));
    }

    #[test]
    fn setting_ids_match_the_reference() {
        let id = generate_setting_id("Voron", Kind::Printer, "Voron 2.4 350 0.4 nozzle");
        assert_eq!(id, "b1Bu76BOqWx9hn8u");
    }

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
