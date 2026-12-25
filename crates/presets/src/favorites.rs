//! Presets that the user marked, and those used last.

use std::path::Path;

use crate::libraries::Libraries;
use crate::lists::{ListError, ListFile};
use crate::names::{Kind, PresetKey, Reference, folder};

const HEAD: &str = "\
# Presets that you marked as favorites, and those that you used last, the latest first.

";
const MARKED: &str = "favorites";
const RECENT: &str = "recent";

/// How many presets of a kind are remembered. Only some of them go with a printer.
const MOST_RECENT: usize = 30;

/// `<data>/favorites.toml`. Presets that got another id are still known by the old one. Those of a library that is not
/// there, or switched off, are kept for when it is back.
#[derive(Clone, Debug)]
pub struct Favorites(ListFile);

impl Favorites {
    /// The file need not exist.
    pub fn open(data: &Path) -> Result<Self, ListError> {
        ListFile::open(data, "favorites.toml", HEAD).map(Self)
    }

    /// In the order in which they were marked.
    pub fn marked(&self, kind: Kind) -> impl Iterator<Item = PresetKey> {
        self.0.get(MARKED, folder(kind)).filter_map(key)
    }

    /// The latest first.
    pub fn recent(&self, kind: Kind) -> impl Iterator<Item = PresetKey> {
        self.0.get(RECENT, folder(kind)).filter_map(key)
    }

    pub fn is_marked(&self, libraries: &Libraries, kind: Kind, preset: &PresetKey) -> bool {
        self.marked(kind).any(|one| libraries.is_same(kind, &one, preset))
    }

    pub fn mark(
        &mut self,
        libraries: &Libraries,
        kind: Kind,
        preset: &PresetKey,
        is_favorite: bool,
    ) -> Result<(), ListError> {
        self.0.change(MARKED, folder(kind), |all| {
            let is_it = |text: &String| key(text).is_some_and(|one| libraries.is_same(kind, &one, preset));
            if !is_favorite {
                all.retain(|text| !is_it(text));
            } else if !all.iter().any(is_it) {
                all.push(preset.to_string());
            }
        })
    }

    /// Notes that a preset was chosen.
    pub fn used(&mut self, libraries: &Libraries, kind: Kind, preset: &PresetKey) -> Result<(), ListError> {
        self.0.change(RECENT, folder(kind), |all| {
            all.retain(|text| !key(text).is_some_and(|one| libraries.is_same(kind, &one, preset)));
            all.insert(0, preset.to_string());
            all.truncate(MOST_RECENT);
        })
    }
}

/// Entries without a library mean nothing here.
fn key(text: &str) -> Option<PresetKey> {
    let one: Reference = text.parse().ok()?;
    Some(PresetKey { library: one.library?, id: one.id })
}
