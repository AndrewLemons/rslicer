//! Finds presets by what people type: an id, the name of one of their own, or a name of OrcaSlicer, which only gets an
//! answer that tells the new id.

use anyhow::{Error, Result, anyhow};
use rslicer_orca::interop::Names;
use rslicer_presets::{Conditions, Found, Kind, Libraries, LibraryId, PresetKey, Reference};

use crate::hinted;

/// How many presets a message proposes.
const PROPOSALS: usize = 4;

/// Finds a preset. Without a library, the user's own go first, then those that come with the program.
pub fn find<'a>(libraries: &'a Libraries, text: &str, kind: Option<Kind>) -> Result<(Kind, Found<'a>)> {
    let kinds = || Kind::ALL.into_iter().filter(|one| kind.is_none_or(|kind| kind == *one));
    let mut found: Vec<(Kind, Found)> = match text.parse::<Reference>() {
        Ok(id) => kinds().filter_map(|kind| Some((kind, by_id(libraries, kind, &id)?))).collect(),
        Err(_) => Vec::new(),
    };
    if found.is_empty() {
        let name = text.trim().to_lowercase();
        let of_user = |one: &Found| one.library.id().as_str() == LibraryId::OWN;
        let named = |kind| {
            let is_meant = |one: &Found| of_user(one) && one.entry().name.to_lowercase() == name;
            libraries.all(kind).find(is_meant).map(|one| (kind, one))
        };
        found.extend(kinds().filter_map(named));
    }
    match found.len() {
        1 => Ok(found.remove(0)),
        0 => Err(unknown(libraries, text, kind)),
        _ => {
            let kinds: Vec<_> = found.iter().map(|(kind, _)| kind.name()).collect();
            Err(hinted(anyhow!("`{text}` is a {}", kinds.join(" and a ")), "choose one with --kind"))
        }
    }
}

fn by_id<'a>(libraries: &'a Libraries, kind: Kind, id: &Reference) -> Option<Found<'a>> {
    let homes = libraries.iter().map(|library| library.id());
    let homes = homes.filter(|home| id.library.as_ref().is_none_or(|library| library == *home));
    let found = homes.filter_map(|home| libraries.find(kind, &id.within(home)));
    found.min_by_key(|found| match found.library.id().as_str() {
        LibraryId::OWN => 0,
        LibraryId::OFFICIAL => 1,
        _ => 2,
    })
}

/// The id as people can give it: presets that come with the program need no library.
pub fn short(key: &PresetKey) -> String {
    if key.library.as_str() == LibraryId::OFFICIAL { key.id.to_string() } else { key.to_string() }
}

fn unknown(libraries: &Libraries, text: &str, kind: Option<Kind>) -> Error {
    let kinds = || Kind::ALL.into_iter().filter(|one| kind.is_none_or(|kind| kind == *one));
    if let Some((kind, id, facts)) = kinds().find_map(|kind| of_orca(kind, text)) {
        let error = anyhow!("`{text}` is what OrcaSlicer calls a {kind}");
        return hinted(error, format!("here it is `{id}`{facts}"));
    }
    let what = kind.map_or("preset", Kind::name);
    let mut near: Vec<String> = Vec::new();
    for key in kinds().flat_map(|kind| similar(libraries, kind, text)) {
        let id = format!("`{}`", short(&key));
        if !near.contains(&id) {
            near.push(id);
        }
    }
    near.truncate(PROPOSALS);
    let of_kind = kind.map(|kind| format!(" --kind {kind}")).unwrap_or_default();
    let list = format!("`rslicer preset list{of_kind} --search <WORDS>` finds presets");
    let hint = if near.is_empty() { list } else { format!("did you mean {}? {list}", near.join(" or ")) };
    hinted(anyhow!("there is no {what} `{text}`"), hint)
}

/// The id of a preset that Orca calls this, and what to say besides to get the same.
fn of_orca(kind: Kind, name: &str) -> Option<(Kind, String, String)> {
    // An id has no spaces, and their names have at least one. Reading the table takes a moment.
    if !name.trim().contains(' ') {
        return None;
    }
    let names = Names::get();
    if let Some(known) = names.find(kind, name.trim()) {
        let nozzle = match (kind, &known.facts[..]) {
            (Kind::Printer, [Conditions { nozzle, .. }]) if nozzle.len() == 1 => {
                format!(", with --nozzle {}", nozzle[0])
            }
            _ => String::new(),
        };
        return Some((kind, known.id.to_string(), nozzle));
    }
    let model = names.model(name.trim()).filter(|_| kind == Kind::Printer)?;
    Some((kind, model.to_string(), String::new()))
}

/// Presets that may be meant: those with all of the words, or else those whose id differs in a few letters.
fn similar(libraries: &Libraries, kind: Kind, text: &str) -> Vec<PresetKey> {
    let text = text.to_lowercase();
    let words = text.replace(['/', '-', '_', ':', '@'], " ");
    let mut found: Vec<PresetKey> = if words.trim().is_empty() {
        Vec::new()
    } else {
        libraries.search(kind, &words, None).map(|found| found.key()).collect()
    };
    if !found.is_empty() {
        // The shortest one says the least that was not asked for.
        found.sort_by_key(|key| (key.id.as_str().len(), key.to_string()));
        found.truncate(PROPOSALS);
        return found;
    }
    let id = text.rsplit(':').next().unwrap_or(&text);
    let all = libraries.all(kind).filter(|found| !found.entry().is_abstract);
    let mut near: Vec<_> = all
        .filter_map(|found| {
            let known = found.entry().id.as_str();
            // The maker is often left out.
            let last = known.rsplit('/').next().unwrap_or(known);
            let distance = distance(id, known).min(distance(id, last));
            (distance <= 1 + id.len() / 5).then(|| (distance, found.key()))
        })
        .collect();
    near.sort_by_key(|(distance, key)| (*distance, key.to_string()));
    near.into_iter().map(|(_, key)| key).take(PROPOSALS).collect()
}

/// The number of letters to add, remove or replace.
pub fn distance(a: &str, b: &str) -> usize {
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.bytes().enumerate() {
        let mut diagonal = std::mem::replace(&mut row[0], i + 1);
        for (j, y) in b.bytes().enumerate() {
            let replaced = diagonal + usize::from(x != y);
            diagonal = row[j + 1];
            row[j + 1] = replaced.min(diagonal + 1).min(row[j] + 1);
        }
    }
    row[b.len()]
}
