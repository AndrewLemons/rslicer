//! The conversion in numbers.

use std::collections::{BTreeMap, HashMap};

use super::model::{Id, NewLibrary, NewPreset};
use crate::kind::Kind;
use crate::profiles::Library;
use crate::profiles::PackError;

/// A line for each fact about the size and shape of the library, compared with Orca's.
pub fn statistics(library: &Library, new: &NewLibrary) -> Result<Vec<String>, PackError> {
    let parents: HashMap<(Kind, &Id), &Id> =
        new.presets.iter().filter_map(|p| Some(((p.kind, &p.id), p.extends.as_ref()?))).collect();
    let mut lines = Vec::new();
    for kind in Kind::ALL {
        let (mut old, mut old_bases, mut old_settings) = (0, 0, 0);
        for preset in library.all(kind) {
            old += usize::from(preset.is_visible());
            old_bases += usize::from(!preset.is_visible());
            old_settings += preset.own()?.iter().count();
        }
        let presets = || new.presets.iter().filter(|preset| preset.kind == kind);
        let bases = presets().filter(|preset| preset.is_abstract).count();
        let own: usize = presets().map(|preset| preset.settings.len()).sum();
        let scoped = presets().flat_map(|preset| &preset.when).map(|when| when.settings.len()).sum::<usize>();
        lines.push(format!(
            "{}: {old} presets and {old_bases} bases with {old_settings} settings -> {} presets and {bases} bases with \
             {} settings, {scoped} of them under conditions",
            kind.name(),
            presets().count() - bases,
            own + scoped,
        ));

        let concrete = || presets().filter(|preset| !preset.is_abstract);
        let mut depths: BTreeMap<usize, usize> = BTreeMap::new();
        for preset in concrete() {
            let chain = std::iter::successors(Some(&preset.id), |id| parents.get(&(kind, *id)).copied());
            *depths.entry(chain.count()).or_default() += 1;
        }
        let depths: Vec<_> =
            depths.iter().map(|(depth, count)| format!("{count} of depth {depth}")).collect();
        lines.push(format!("  {}", depths.join(", ")));
        lines.push(format!("  tables per preset: {}", spread(concrete().map(|preset| preset.when.len()))));
        let size = |preset: &NewPreset| {
            preset.settings.len() + preset.when.iter().map(|when| when.settings.len()).sum::<usize>()
        };
        lines.push(format!("  settings per preset: {}", spread(concrete().map(size))));
    }
    Ok(lines)
}

fn spread(counts: impl Iterator<Item = usize>) -> String {
    let mut counts: Vec<_> = counts.collect();
    counts.sort_unstable();
    let at = |share: usize| counts.get((counts.len().max(1) - 1) * share / 100).copied().unwrap_or(0);
    format!("median {}, 90 % up to {}, 99 % up to {}, at most {}", at(50), at(90), at(99), at(100))
}
